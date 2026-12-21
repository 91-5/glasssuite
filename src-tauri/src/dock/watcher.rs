//! 开始菜单目录变更监听（OC-20261221-001）。
//!
//! `SHChangeNotifyRegister` 事件触发目录重扫：装/卸 Win32 应用（`.lnk` 落盘到
//! 开始菜单目录）或 UWP/Store 应用包注册（AppsFolder 虚拟目录 shell 级事件）
//! 时，秒级触发一次目录重扫，取代此前「10 分钟 TTL + 手动刷新」的可见性延迟。
//!
//! 设计要点：
//! - 专用线程 + message-only 窗口（`HWND_MESSAGE`）：监听完全独立于 Tauri 主
//!   循环，线程内 COM 初始化（STA），注册三个 watch 根——用户 Programs、公共
//!   Programs（`fRecursive`，中断级文件事件）与 AppsFolder（虚拟目录，shell 级）。
//! - 事件**只当触发器不当数据**：不解析通知载荷（pidl），收到即重置 500ms 去抖
//!   计时器，风暴自然合并；计时器到点调 [`crate::dock::menu::spawn_scan`] 全量
//!   重扫（`SCAN_RUNNING` 原子去重兜底）。
//! - TTL 兜底保留不动（`CATALOG_TTL`）：事件丢失（进程挂起、shell 合并）时
//!   下次展开菜单仍会自动补扫，belt-and-suspenders。
//! - 单例 latch：`WATCHER_STARTED` 保证重复调用无副作用（与 K2 的
//!   `EXTRACT_STARTED` 同款防重入）。

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    SHCNRF_InterruptLevel, SHCNRF_NewDelivery, SHCNRF_RecursiveInterrupt, SHCNRF_ShellLevel,
    SHChangeNotifyEntry, SHChangeNotifyRegister, SHParseDisplayName, SHCNE_CREATE, SHCNE_DELETE,
    SHCNE_MKDIR, SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR,
    SHCNE_UPDATEITEM,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, RegisterClassW,
    SetTimer, TranslateMessage, HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_TIMER,
    WNDCLASSW,
};

/// 通知消息 id（message-only 窗口私有，WM_APP 段）。
const WATCH_MSG: u32 = WM_APP + 1;
/// 去抖计时器 id。
const DEBOUNCE_TIMER_ID: usize = 1;
/// 去抖窗口：事件风暴（安装器批量写 .lnk）合并为一次重扫。
const DEBOUNCE_MS: u32 = 500;

/// watch 根清单（评审可对照 OC-20261221-001 卡面）：shell: 解析名 + 是否递归。
/// 用户/公共 Programs 递归（中断级文件事件）；AppsFolder 是虚拟目录，
/// `fRecursive` 必须为 false（RecursiveInterrupt 对虚拟目录无意义）。
fn watch_roots() -> &'static [(&'static str, bool)] {
    &[
        ("shell:Programs", true),
        ("shell:Common Programs", true),
        ("shell:AppsFolder", false),
    ]
}

/// 注册的事件掩码：目录内容会变化的八类事件（SHCNE_ID 位或后取原始位）。
/// 刻意排除噪声位（UPDATEIMAGE 图标缓存抖动、MEDIAINSERTED、DRIVEADD 等与
/// 目录条目无关的事件，收了只会白触发重扫）。
fn events_mask() -> i32 {
    let mask = SHCNE_CREATE
        | SHCNE_DELETE
        | SHCNE_RENAMEITEM
        | SHCNE_MKDIR
        | SHCNE_RMDIR
        | SHCNE_RENAMEFOLDER
        | SHCNE_UPDATEDIR
        | SHCNE_UPDATEITEM;
    mask.0 as i32
}

/// 单例 latch：应用生命周期内只启动一次监听线程。
static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);

/// 启动目录变更监听线程（幂等，返回 false = 已在跑）。
pub fn spawn_catalog_watcher() -> bool {
    if WATCHER_STARTED.swap(true, Ordering::SeqCst) {
        return false;
    }
    std::thread::Builder::new()
        .name("glasssuite-shell-watch".into())
        .spawn(|| unsafe { run_watcher() })
        .expect("spawn shell watcher");
    true
}

/// 监听线程主体：COM STA → 注册窗口类 → message-only 窗口 → 注册三个根 →
/// 消息循环（常驻，进程退出随之结束；注册的 pidl 保持存活至线程结束）。
unsafe fn run_watcher() {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

    let class_name = w!("GlassSuiteShellWatch");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    RegisterClassW(&wc);
    let hwnd = match CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class_name,
        w!("GlassSuite shell watcher"),
        WINDOW_STYLE(0),
        0,
        0,
        0,
        0,
        Some(HWND_MESSAGE),
        None,
        None,
        None,
    ) {
        Ok(h) => h,
        Err(e) => {
            winplat::log::log(&format!("shell watch: 窗口创建失败: {e}"));
            return;
        }
    };

    // 三个 watch 根解析成 pidl；HSTRING 与 pidl 均保持到线程结束
    // （SHChangeNotifyRegister 注册后系统持有引用，提前释放 = UB）。
    let mut names: Vec<HSTRING> = Vec::new();
    let mut entries: Vec<SHChangeNotifyEntry> = Vec::new();
    for (name, recursive) in watch_roots() {
        let hs = HSTRING::from(*name);
        let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
        if SHParseDisplayName(&hs, None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
            entries.push(SHChangeNotifyEntry {
                pidl,
                fRecursive: (*recursive).into(),
            });
            names.push(hs);
        } else {
            winplat::log::log(&format!("shell watch: 根解析失败 {name}（跳过）"));
        }
    }
    if entries.is_empty() {
        winplat::log::log("shell watch: 无可用根，监听未启动（TTL 兜底继续生效）");
        return;
    }

    let id = SHChangeNotifyRegister(
        hwnd,
        SHCNRF_InterruptLevel | SHCNRF_ShellLevel | SHCNRF_RecursiveInterrupt | SHCNRF_NewDelivery,
        events_mask(),
        WATCH_MSG,
        entries.len() as i32,
        entries.as_ptr(),
    );
    if id == 0 {
        winplat::log::log("shell watch: SHChangeNotifyRegister 失败（TTL 兜底继续生效）");
        return;
    }
    let _ = names; // HSTRING 保活到线程结束（见上）
    winplat::log::log(&format!(
        "shell watch: 注册成功 roots={} events={:#x}（OC-20261221-001）",
        entries.len(),
        events_mask()
    ));

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

/// message-only 窗口过程：事件 → 重置去抖计时器；计时器到点 → 触发重扫。
/// 通知载荷（pidl）刻意不解析——我们全量重扫，载荷无用（详见模块 doc）。
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WATCH_MSG => {
            let t = SetTimer(Some(hwnd), DEBOUNCE_TIMER_ID, DEBOUNCE_MS, None);
            winplat::log::log(&format!(
                "shell watch: 事件到达 ev={:#x} timer={t}（去抖重置）",
                lp.0
            ));
            LRESULT(0)
        }
        WM_TIMER if wp.0 == DEBOUNCE_TIMER_ID => {
            let _ = KillTimer(Some(hwnd), DEBOUNCE_TIMER_ID);
            crate::dock::menu::spawn_scan("shell-event");
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// ---------------------------------------------------------------------------
// 单测（OC-20261221-001）：掩码/根清单为纯函数真断言；根解析为 COM 真行为测试。
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        SHCNE_ASSOCCHANGED, SHCNE_DRIVEADD, SHCNE_MEDIAINSERTED, SHCNE_UPDATEIMAGE,
    };

    #[test]
    fn events_mask_covers_catalog_relevant_changes() {
        let m = events_mask() as u32;
        for bit in [
            SHCNE_CREATE.0,
            SHCNE_DELETE.0,
            SHCNE_RENAMEITEM.0,
            SHCNE_MKDIR.0,
            SHCNE_RMDIR.0,
            SHCNE_RENAMEFOLDER.0,
            SHCNE_UPDATEDIR.0,
            SHCNE_UPDATEITEM.0,
        ] {
            assert!(m & bit == bit, "掩码缺事件位 {bit:#x}");
        }
    }

    #[test]
    fn events_mask_excludes_noise() {
        let m = events_mask() as u32;
        for bit in [
            SHCNE_UPDATEIMAGE.0,
            SHCNE_MEDIAINSERTED.0,
            SHCNE_DRIVEADD.0,
            SHCNE_ASSOCCHANGED.0,
        ] {
            assert_eq!(m & bit, 0, "掩码不该含噪声位 {bit:#x}");
        }
    }

    #[test]
    fn watch_roots_shape_matches_card() {
        let roots = watch_roots();
        assert_eq!(roots.len(), 3);
        assert_eq!(roots[0], ("shell:Programs", true));
        assert_eq!(roots[1], ("shell:Common Programs", true));
        assert_eq!(roots[2], ("shell:AppsFolder", false));
        assert!(roots.iter().all(|(n, _)| n.starts_with("shell:")));
    }

    /// 真行为测试：三个 shell: 名字在本机都能解析出非空 pidl（失败 = 系统
    /// 目录布局异常，监听会缺根，TTL 兜底但精度降级——必须在测试期暴露）。
    #[test]
    fn watch_roots_parse_to_real_pidls() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for (name, _) in watch_roots() {
                let hs = HSTRING::from(*name);
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                let hr = SHParseDisplayName(&hs, None, &mut pidl, 0, None);
                assert!(hr.is_ok(), "{name} 解析失败: {hr:?}");
                assert!(!pidl.is_null(), "{name} pidl 为空");
                CoTaskMemFree(Some(pidl as *const c_void));
            }
        }
    }
}

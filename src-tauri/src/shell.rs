//! 窗口层：建窗、摆位、内容自适应尺寸。
//!
//! 窗口自己不做几何计算：前端只上报内容尺寸，位置/尺寸由这里用 `winplat` 算，
//! 且**先定位再改尺寸**（`set_size` 保持左上角不动，反过来会看到内容先挪再缩）。

use std::sync::atomic::Ordering;
use std::sync::Arc;

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use winplat::Rect;

use crate::state::{Hotzone, SharedState};

/// dock 与任务栏上沿的间距（物理像素）。
const DOCK_MARGIN: i32 = 6;
/// 岛与屏幕上沿的间距（物理像素）。
const ISLAND_MARGIN: i32 = 10;

/// 首帧尺寸（逻辑像素）。前端加载完会通过 `fit_*` 上报真实内容尺寸并收缩窗口。
pub const STARTUP_DOCK: (f64, f64) = (800.0, 76.0);
/// 岛折叠窗固定尺寸（移植自 glasspill：内容在窗内自由布局，位移靠热区判定）。
pub const ISLAND_W: f64 = 420.0;
pub const ISLAND_H: f64 = 210.0;
pub const STARTUP_ISLAND: (f64, f64) = (ISLAND_W, ISLAND_H);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// 贴任务栏上沿、水平居中。
    Dock,
    /// 贴屏幕上沿、水平居中。
    Island,
}

/// 建一个无边框窗口的规格（参数收进结构体，避免长参数列）。
struct WindowSpec<'a> {
    label: &'a str,
    url: &'a str,
    anchor: Anchor,
    startup: (f64, f64),
    always_on_top: bool,
    no_activate: bool,
    // dock / startmenu 走 glassdesk 的「隐藏→就绪→显示」模型，
    // 由 dock_logic / menu::toggle 决定何时显示，故建窗时传 false。
    show: bool,
}

/// 建 island 窗口。dock / startmenu 由 [`create_dock_windows`] 独立建：
/// 它们沿用 glassdesk 的「隐藏 → 就绪 → 显示」模型（dock_logic 自动隐藏逻辑管显示），
/// 且**不能**设 NOACTIVATE——dock 要能拿到焦点，否则「添加程序」的文件对话框
/// 会弹在当前前台应用后面（glassdesk v0.7.1 修复过这个坑）。
pub fn create_windows(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    build_window(
        app,
        WindowSpec {
            label: "island",
            url: "island/index.html",
            anchor: Anchor::Island,
            startup: STARTUP_ISLAND,
            always_on_top: true,
            no_activate: true,
            show: true,
        },
    )?;
    Ok(())
}

/// 建 dock 与开始菜单窗口（均先隐藏，由各自逻辑决定何时显示）。
///
/// - dock：桌面层（D7 语义）——是否置顶由 dock.json 的 `dock_top_layer` 决定，
///   因此这里建为**非置顶**，`lib.rs` setup 再按配置 `set_always_on_top`。
/// - startmenu：置顶面板，失焦收回，由 `menu::toggle` 摆位与显隐。
pub fn create_dock_windows(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    build_window(
        app,
        WindowSpec {
            label: "dock",
            url: "dock/index.html",
            anchor: Anchor::Dock,
            startup: STARTUP_DOCK,
            always_on_top: false,
            no_activate: false,
            show: false,
        },
    )?;
    build_window(
        app,
        WindowSpec {
            label: "startmenu",
            url: "dock/index.html",
            anchor: Anchor::Dock,
            startup: (crate::dock::menu::PANEL_W, crate::dock::menu::PANEL_H),
            always_on_top: true,
            no_activate: false,
            show: false,
        },
    )?;
    Ok(())
}

fn build_window(
    app: &AppHandle,
    spec: WindowSpec,
) -> Result<WebviewWindow, Box<dyn std::error::Error>> {
    let WindowSpec {
        label,
        url,
        anchor,
        startup,
        always_on_top,
        no_activate,
        show,
    } = spec;
    let win = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title("GlassSuite")
        .inner_size(startup.0, startup.1)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .skip_taskbar(true)
        .always_on_top(always_on_top)
        .focused(false)
        .shadow(false)
        // 先不显示：摆好位置再 show，否则会先在系统默认位置闪一下。
        .visible(false)
        .build()?;

    #[cfg(windows)]
    if let Ok(hwnd) = win.hwnd() {
        // tauri 的 windows 版本与本仓 winplat 的版本可能不同，故以裸地址传递。
        let raw = hwnd.0 as isize;
        winplat::log::log(&format!(
            "{label}: exstyle before = {:#x}",
            winplat::style::ex_style(raw)
        ));
        if no_activate {
            apply_styles_noactivate(raw)?;
        } else {
            apply_styles(raw)?;
        }
        winplat::log::log(&format!(
            "{label}: exstyle after  = {:#x}",
            winplat::style::ex_style(raw)
        ));

        place(&win, anchor, startup.0, startup.1)?;
        if show {
            win.show()?;
        }

        // show() 之后 tao 可能重设窗口属性（实测出现过 NOACTIVATE/TOOLWINDOW 位丢失），
        // 因此再套一次并核对；幂等位操作，重复调用无副作用。
        if no_activate {
            let _ = apply_styles_noactivate(raw);
        } else {
            let _ = apply_styles(raw);
        }
        winplat::log::log(&format!(
            "{label}: exstyle final  = {:#x}",
            winplat::style::ex_style(raw)
        ));

        // 系统缩放变化（设置里改 DPI、跨屏不同缩放）后按新缩放重摆，
        // 否则窗口还留在旧物理坐标上，看起来「跑偏了」。
        let handle = app.clone();
        let anchor_copy = anchor;
        let size = startup;
        let own_label = label.to_string();
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::ScaleFactorChanged { .. } = event {
                match scale_changed_action(&own_label) {
                    // startmenu 不能按 Anchor::Dock 摆（会摆到任务栏上方 dock 位）。
                    // 它走 menu::toggle 的自适应几何（含目标屏 scale），这里只清缓存强制重算。
                    ScaleChangedAction::InvalidateMenuAnchor => {
                        crate::dock::menu::invalidate_anchor_cache();
                    }
                    // dock 的**宽度单一真相源是前端 fit_dock**（药丸实际宽度 + padding），
                    // 不是这里的 startup 常量。
                    //
                    // 2026-11-24 修复（OC-20261124-001，sir 报「dock 右半被截断、偶尔发生」）：
                    // 旧实现对 dock 也走 `place(&w, anchor_copy, size.0, size.1)`，
                    // 而 `size` = startup = STARTUP_DOCK = (800, 76)。于是：
                    //   ① 前端 fit_dock 已把窗口撑到内容宽（实测 1076）；
                    //   ② 触发 ScaleFactorChanged（换屏 / 改 DPI）→ place(startup) 把窗口
                    //      **写回 800**；
                    //   ③ 前端 lastFit 去重是「与上次**上报值**比较」，它仍记得自己报过
                    //      1076 → 认为无需变更 → **永远不再上报**；
                    //   ④ 窗口永久卡在 800，内容 1064 被裁掉右侧约 264px（微信等图标
                    //      只显示一半）。
                    // 「偶尔」的成因：只有触发 DPI 事件时才发生（换显示器、跨屏）。
                    //
                    // 现在：dock 只**重定位**不**改尺寸**（尺寸交给前端 fit_dock），
                    // 且重定位后主动通知前端重新测量，避免外部改动后前端不自知。
                    ScaleChangedAction::RepositionOnly => {
                        if let Some(w) = handle.get_webview_window(&own_label) {
                            let _ = reposition_only(&w, anchor_copy);
                            notify_refit(&w);
                        }
                    }
                    ScaleChangedAction::PlaceWithStartupSize => {
                        if let Some(w) = handle.get_webview_window(&own_label) {
                            let _ = place(&w, anchor_copy, size.0, size.1);
                        }
                    }
                }
            }
        });

        return Ok(win);
    }

    place(&win, anchor, startup.0, startup.1)?;
    if show {
        win.show()?;
    }
    Ok(win)
}

/// 工具窗口 + 不抢焦点。两窗都必须有，否则点一下 dock 就把前台窗口抢走了。
#[cfg(windows)]
fn apply_styles(raw_hwnd: isize) -> Result<(), Box<dyn std::error::Error>> {
    winplat::style::hide_from_alt_tab(raw_hwnd)?;
    Ok(())
}

/// 工具窗口 + 不抢焦点（island 专用：岛是常显装饰窗，不需要拿焦点）。
#[cfg(windows)]
fn apply_styles_noactivate(raw_hwnd: isize) -> Result<(), Box<dyn std::error::Error>> {
    winplat::style::hide_from_alt_tab(raw_hwnd)?;
    winplat::style::set_no_activate(raw_hwnd, true)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// OC-20261206-001 K1：目标屏决策 + 显示拓扑变化重摆
//
// 背景（sir 报「主屏断电重接后岛跑到副屏，调不回」）：旧实现目标屏硬编码
// `window.primary_monitor()`，且窗口重摆只由 ScaleFactorChanged 驱动。两屏同为 100%
// 缩放时断电重接不产生 DPI 事件 → 窗口留在旧物理坐标，而显示器原点 / 主屏身份已重排。
//
// 现在：① 目标屏 = 用户记忆的设备名 → Windows 主屏（纯函数，可单测）；② 拓扑签名轮询
// 监听显示器集合 / 主屏位变化，变化即按目标屏重摆全部窗口；③ 控制页「窗口归位」一键重摆。
// ---------------------------------------------------------------------------

/// 一台显示器的纯数据快照（从 tauri `Monitor` 转换）。
///
/// 存在的意义：让「目标屏选择 / 拓扑比较」成为不碰窗口、不碰系统的纯函数——可单测，
/// 且输入里**根本没有**「窗口此刻落在哪块屏」这一项，从结构上杜绝
/// OC-20261116-001 那条 `current_monitor()` 退路。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenInfo {
    /// 设备名（Windows 为 `\\.\DISPLAY1` 形态，同一显示输出口下稳定）；取不到为 None。
    pub name: Option<String>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

/// 拓扑签名的一个条目：(设备名, [x, y, w, h], 是否主屏)。
type ScreenSig = (Option<String>, [i32; 4], bool);

/// 纯函数：目标屏决策（OC-20261206-001 K1）。
///
/// 顺序：① 用户记忆的设备名（当前拓扑里找得到）→ ② Windows 主屏 → ③ 枚举到的第一块。
/// `preferred` 为 None / 空串 / 找不到时**只**认主屏——默认行为与历史一致（跟随主屏）；
/// 记忆屏不在（真拔了）才退回主屏。返回下标，便于调用方配对该屏自己的 scale。
pub fn select_target_index(preferred: Option<&str>, screens: &[ScreenInfo]) -> Option<usize> {
    if let Some(want) = preferred.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(i) = screens.iter().position(|s| s.name.as_deref() == Some(want)) {
            return Some(i);
        }
    }
    screens
        .iter()
        .position(|s| s.primary)
        .or_else(|| (!screens.is_empty()).then_some(0))
}

/// 纯函数：拓扑签名——显示器集合、各自 bounds、主屏身份三者任一变化都算拓扑变化。
pub fn topology_signature(screens: &[ScreenInfo]) -> Vec<ScreenSig> {
    let mut sig: Vec<ScreenSig> = screens
        .iter()
        .map(|s| (s.name.clone(), [s.x, s.y, s.w, s.h], s.primary))
        .collect();
    // 枚举顺序不保证稳定，按设备名排序后再比较，避免把「顺序变化」误判成拓扑变化。
    sig.sort_by(|a, b| a.0.cmp(&b.0));
    sig
}

/// 纯函数：两份拓扑签名是否不同。
pub fn topology_changed(prev: &[ScreenSig], now: &[ScreenSig]) -> bool {
    prev != now
}

/// 枚举当前所有显示器（逻辑坐标换算所需的 scale 一并带出）。
fn list_screens(window: &WebviewWindow) -> Result<Vec<(ScreenInfo, f64)>, String> {
    let conv = |m: &tauri::Monitor| {
        let pos = m.position();
        let size = m.size();
        (
            ScreenInfo {
                name: m.name().cloned(),
                x: pos.x,
                y: pos.y,
                w: size.width as i32,
                h: size.height as i32,
                primary: false,
            },
            m.scale_factor(),
        )
    };
    let monitors = window.available_monitors().map_err(|e| e.to_string())?;
    let mut out: Vec<(ScreenInfo, f64)> = monitors.iter().map(conv).collect();
    // available_monitors 不标主屏；用 primary_monitor 的位置比对打标。
    if let Ok(Some(p)) = window.primary_monitor() {
        let (pp, ps) = (p.position(), p.size());
        for (s, _) in out.iter_mut() {
            s.primary = s.x == pp.x && s.y == pp.y && s.w == ps.width as i32;
        }
    }
    if out.is_empty() {
        // 枚举为空的兜底：至少把主屏算进去，目标屏决策不会因「无屏」失败。
        if let Ok(Some(p)) = window.primary_monitor() {
            let (mut s, scale) = conv(&p);
            s.primary = true;
            out.push((s, scale));
        }
    }
    Ok(out)
}

/// 目标屏 = 选中的显示器 + 它**自己的** scale（逻辑→物理换算只用这个值，不用窗口上下文的）。
struct TargetScreen {
    info: ScreenInfo,
    scale: f64,
}

/// 解析当前目标屏：读 settings.display.target_monitor → 枚举 → 纯函数选择。
fn target_screen(window: &WebviewWindow) -> Result<TargetScreen, String> {
    let preferred = window
        .try_state::<std::sync::Mutex<crate::settings::Settings>>()
        .and_then(|s| s.lock().ok().map(|g| g.display.target_monitor.clone()))
        .flatten();
    let screens = list_screens(window)?;
    let idx = select_target_index(
        preferred.as_deref(),
        &screens.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>(),
    )
    .ok_or_else(|| "找不到任何显示器".to_string())?;
    let (info, scale) = screens
        .into_iter()
        .nth(idx)
        .ok_or_else(|| "找不到任何显示器".to_string())?;
    Ok(TargetScreen { info, scale })
}

/// 算出「新尺寸下窗口该在哪」——**中心锚定**，不是保持旧左上角。
///
/// 这是 v0.8.1 防跳修复 #4 的几何基础：窗口宽度随图标增减变化时，若让 `set_size`
/// 以旧左上角为锚，内容会整体平移半个增量，前端 FLIP 会把这一帧当成图标位移，
/// 于是整排图标一起跳动。正确做法是先用新宽度算出居中位置并同步 `set_position`。
///
fn compute_geometry(
    window: &WebviewWindow,
    anchor: Anchor,
    w_logical: f64,
    h_logical: f64,
) -> Result<(PhysicalPosition<i32>, PhysicalSize<u32>), String> {
    // 目标显示器：**用户记忆的屏，否则主屏**（OC-20261206-001 K1，见 target_screen）。
    //
    // 2026-11-16 修复（dock 整体不可见）：旧实现用 `window.current_monitor()`。
    // 新建窗口的初始位置由 Windows 决定（跟随鼠标所在屏），于是光标停在
    // 150% 的副屏上时，dock 从诞生起就挂在副屏的 DPI 上下文里
    // （GetDpiForWindow=144），尺寸被放大 1.5 倍（800 逻辑 → 1200 物理），
    // 而 dock/mod.rs 的水平居中又按**主屏宽**算 → x 与 y 分属两块屏，
    // 窗口被摆到 (360,1478)——两块显示器之间的无人区，没有任何显示表面，
    // 于是 dock 完全不渲染（PrintWindow 仍能截到内容，因为 DComp 表面是好的）。
    //
    // 现在：目标屏由纯函数决定，且尺寸换算用**目标屏自己的 scale**，
    // 不用窗口当前上下文的（那是上一块屏遗留的 DPI）。
    let target = target_screen(window)?;
    Ok(geometry_on(&target, anchor, w_logical, h_logical))
}

/// 给定目标屏的几何计算（与窗口对象无关；任务栏贴靠仍走 winplat 实况）。
fn geometry_on(
    target: &TargetScreen,
    anchor: Anchor,
    w_logical: f64,
    h_logical: f64,
) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
    let scale = target.scale;
    let pw = (w_logical * scale).round().max(1.0) as i32;
    let ph = (h_logical * scale).round().max(1.0) as i32;

    let screen = Rect::new(
        target.info.x,
        target.info.y,
        target.info.x + target.info.w,
        target.info.y + target.info.h,
    );

    let (x, y) = match anchor {
        Anchor::Dock => {
            // 优先用**本屏**任务栏；找不到再退回主任务栏，最后退回屏底。
            let top = winplat::taskbar::taskbars()
                .into_iter()
                .find(|b| b.monitor == screen)
                .map(|b| b.rect.top)
                .or_else(|| winplat::taskbar::primary_taskbar_rect().map(|b| b.rect.top))
                .unwrap_or(screen.bottom);
            (screen.centered_x(pw), top - DOCK_MARGIN - ph)
        }
        Anchor::Island => (
            screen.centered_x(pw),
            screen.top + (ISLAND_MARGIN as f64 * scale).round() as i32,
        ),
    };
    (
        PhysicalPosition::new(x, y),
        PhysicalSize::new(pw as u32, ph as u32),
    )
}

/// ScaleFactorChanged 时各窗口应采取的动作（OC-20261124-001）。
///
/// 抽成纯函数是为了能单测锁死「dock 绝不能用 startup 尺寸覆盖」这条规则——
/// 它是「dock 右半被截断」那个 bug 的根因，属于必须被测试覆盖的决策层。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ScaleChangedAction {
    /// startmenu：清锚点缓存，由 menu::toggle 按目标屏 scale 重算几何。
    InvalidateMenuAnchor,
    /// dock：只重定位、不改尺寸（宽度真相源在前端 fit_dock）+ 通知前端重测。
    RepositionOnly,
    /// island 等固定尺寸窗口：按启动尺寸重新 place（位置与尺寸都重算）。
    PlaceWithStartupSize,
}

/// 决策：某个窗口在 ScaleFactorChanged 时该怎么做。
pub fn scale_changed_action(label: &str) -> ScaleChangedAction {
    match label {
        "startmenu" => ScaleChangedAction::InvalidateMenuAnchor,
        // dock 必须走 RepositionOnly：用 STARTUP_DOCK(800) 覆盖前端上报的内容宽
        // 会把窗口压回初始宽，右侧图标被裁，且前端因去重不再上报 → 永久卡死。
        "dock" => ScaleChangedAction::RepositionOnly,
        _ => ScaleChangedAction::PlaceWithStartupSize,
    }
}

/// 只重定位、不改尺寸（OC-20261124-001）。
///
/// dock 的宽度由前端 `fit_dock` 上报（药丸实际宽 + padding），是**单一真相源**；
/// Rust 侧若在 DPI 事件里用启动常量（STARTUP_DOCK=800）改尺寸，会把窗口压回
/// 初始宽 → 右侧图标被裁（见 build_window 里的 ScaleFactorChanged 分支注释）。
///
/// 这里复用 `compute_geometry` 的定位算法，但尺寸取**窗口当前实际尺寸**，
/// 因此只移动位置、不改变大小。
fn reposition_only(window: &WebviewWindow, anchor: Anchor) -> Result<(), String> {
    let current = window.outer_size().map_err(|e| e.to_string())?;
    let target = target_screen(window)?;
    // 当前尺寸是物理像素 → 用**目标屏**的 scale 换算回逻辑像素交给几何计算（它会再乘一次 scale）。
    let w_logical = current.width as f64 / target.scale;
    let h_logical = current.height as f64 / target.scale;
    let (position, _size) = geometry_on(&target, anchor, w_logical, h_logical);
    window.set_position(position).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// OC-20261206-001 K1：拓扑变化重摆 / 窗口归位
// ---------------------------------------------------------------------------

/// 拓扑轮询间隔。`EnumDisplayMonitors` 是廉价查询；2s 内能把断电重接后的错位收回来。
const TOPOLOGY_POLL: std::time::Duration = std::time::Duration::from_secs(2);

/// 纯函数：拓扑变化 / 手动归位时某窗口该采取的动作。
///
/// 与 ScaleFactorChanged 共用同一张决策表：dock 仍只 `RepositionOnly`（宽度真相源在前端
/// `fit_dock`，绝不能用 STARTUP_DOCK 覆盖——OC-20261124-001）；startmenu 清锚点缓存。
pub fn rehome_action(label: &str) -> ScaleChangedAction {
    scale_changed_action(label)
}

/// 把 island / dock / startmenu 按目标屏重摆（位置全部重算，尺寸按决策表处理）。
///
/// 三个入口共用：拓扑变化轮询、控制页「窗口归位」、目标屏变更。
pub fn rehome_all(app: &AppHandle) -> Result<(), String> {
    let expanded = app
        .try_state::<Arc<SharedState>>()
        .map(|s| s.island_expanded.load(Ordering::Relaxed))
        .unwrap_or(false);
    let mut first_err: Option<String> = None;
    for label in ["island", "dock", "startmenu"] {
        let Some(win) = app.get_webview_window(label) else {
            continue;
        };
        let r = match rehome_action(label) {
            // startmenu：清锚点缓存；正开着就按新几何立刻重摆。
            ScaleChangedAction::InvalidateMenuAnchor => {
                crate::dock::menu::invalidate_anchor_cache();
                crate::dock::menu::reposition_if_visible(app)
            }
            ScaleChangedAction::RepositionOnly => {
                reposition_only(&win, Anchor::Dock).map(|_| notify_refit(&win))
            }
            // island 固定尺寸窗：展开态按面板尺寸，否则按启动尺寸，位置与尺寸都重算。
            ScaleChangedAction::PlaceWithStartupSize => {
                let (w, h) = if expanded {
                    (crate::window::panel::PANEL_W, crate::window::panel::PANEL_H)
                } else {
                    STARTUP_ISLAND
                };
                place(&win, Anchor::Island, w, h)
            }
        };
        if let Err(e) = r {
            winplat::log::log(&format!("rehome {label}: {e}"));
            first_err.get_or_insert(e);
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// 显示拓扑监视线程：每 TOPOLOGY_POLL 比对一次拓扑签名，变化即重摆全部窗口。
///
/// 选轮询而不是子类化 HWND 收 WM_DISPLAYCHANGE：不引入 unsafe 窗口过程，且断电→重接是
/// **两次**变化（先少一块、再回来），轮询天然两次都接住；系统返回稳定态后下一拍即归位。
pub fn spawn_display_watch(app: &AppHandle) {
    let app = app.clone();
    std::thread::Builder::new()
        .name("glasssuite-display-watch".into())
        .spawn(move || {
            let mut last: Option<Vec<ScreenSig>> = None;
            loop {
                std::thread::sleep(TOPOLOGY_POLL);
                let Some(win) = app.get_webview_window("island") else {
                    continue;
                };
                let Ok(screens) = list_screens(&win) else {
                    continue;
                };
                let sig =
                    topology_signature(&screens.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>());
                let changed = last.as_ref().is_some_and(|p| topology_changed(p, &sig));
                last = Some(sig);
                if !changed {
                    continue;
                }
                winplat::log::log("display: 拓扑变化，按目标屏重摆全部窗口");
                let a = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Err(e) = rehome_all(&a) {
                        winplat::log::log(&format!("display: 重摆失败: {e}"));
                    }
                });
            }
        })
        .ok();
}

/// 控制页「窗口归位」：一键把所有窗口按目标屏重摆（解决「调不回来」）。
#[tauri::command]
pub fn window_rehome(app: AppHandle) -> Result<(), String> {
    winplat::log::log("rehome: 用户触发窗口归位");
    rehome_all(&app)
}

/// OC-20261206-002：启动首拍自动归位。
///
/// `spawn_display_watch` 只在拓扑签名**变化**时重摆，而启动首拍 `last=None` 不算变化，
/// 所以 001 的重摆在应用启动 / 部署后重启时不会发生。这里在窗口建好后显式重摆一次，
/// 按已保存的目标屏（默认跟随主屏 → 与现状一致）。日志带「启动」字样，真机验收从
/// 日志即可区分启动归位与用户点「归位」。
pub fn rehome_on_boot(app: &AppHandle) -> Result<(), String> {
    winplat::log::log("rehome: 启动首拍归位开始");
    rehome_all(app).map(|()| winplat::log::log("rehome: 首拍归位完成"))
}

/// 一台显示器的控制页展示信息（camelCase，与前端 `DisplayMonitor` 对应）。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayMonitorInfo {
    pub name: Option<String>,
    pub primary: bool,
    pub width: i32,
    pub height: i32,
    /// 是否为当前记忆的目标屏。
    pub target: bool,
}

/// 控制页目标屏状态：显示器列表 + 当前目标（None = 跟随 Windows 主屏）。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayTargetState {
    pub monitors: Vec<DisplayMonitorInfo>,
    pub target: Option<String>,
}

/// 控制页读取显示器列表与当前目标屏（用调用方窗口枚举，不依赖 island 存在）。
#[tauri::command]
pub fn display_monitors(
    window: WebviewWindow,
    store: tauri::State<'_, std::sync::Mutex<crate::settings::Settings>>,
) -> Result<DisplayTargetState, String> {
    let target = store.lock().unwrap().display.target_monitor.clone();
    let screens = list_screens(&window)?;
    let idx = select_target_index(
        target.as_deref(),
        &screens.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>(),
    );
    let monitors = screens
        .into_iter()
        .enumerate()
        .map(|(i, (s, _))| DisplayMonitorInfo {
            name: s.name.clone(),
            primary: s.primary,
            width: s.w,
            height: s.h,
            // 「当前生效的目标屏」：记忆屏在则它，否则主屏——与 select_target_index 同口径。
            target: idx == Some(i),
        })
        .collect();
    Ok(DisplayTargetState { monitors, target })
}

/// 通知前端重新测量并上报 dock 尺寸（OC-20261124-001）。
///
/// 场景：窗口尺寸被外部（OS / 其它路径）改动后，前端并不知道，继续沿用旧的
/// `lastFit` 去重基线 → 永远不再上报 → 窗口卡在错误宽度。
/// 这里发一个事件，前端收到后清掉去重基线并强制重新测量。
fn notify_refit(window: &WebviewWindow) {
    let _ = window.emit("dock-refit", ());
}

/// 计算并应用窗口位置与尺寸（逻辑 → 物理在此一次性换算）。
pub fn place(
    window: &WebviewWindow,
    anchor: Anchor,
    w_logical: f64,
    h_logical: f64,
) -> Result<(), String> {
    let (position, size) = compute_geometry(window, anchor, w_logical, h_logical)?;
    // 先定位再改尺寸：set_size 保持左上角，顺序反过来会看到内容先挪再缩。
    window.set_position(position).map_err(|e| e.to_string())?;
    window.set_size(size).map_err(|e| e.to_string())?;
    // 岛是固定窗 + 热区上报模型：窗口一挪/一缩放，前端必须重报热区（否则穿透区错位）。
    if matches!(anchor, Anchor::Island) {
        let scale = window.scale_factor().unwrap_or(1.0);
        let _ = window.emit(
            "island-placed",
            (position.x as f64 / scale, position.y as f64 / scale, scale),
        );
    }
    Ok(())
}

// 2026-11-16 移除（OC-20261116-002，死代码清理）：
//
// 原 `place_at()` 与 `place_above_dock()` 两个函数已删除。
// 理由（AgnesCode 对 OC-20261116-001 的 merge_condition 2 裁定）：
// ① 全仓零调用点——grep `place_at` / `place_above_dock` 只命中定义本身，
//    是货真价实的死函数；
// ② 二者内部都用 `window.scale_factor()` 做逻辑→物理换算，而窗口的「当前屏」
//    上下文会随窗口被摆到哪块屏而变——这正是 OC-20261116-001 事故的同源风险
//    （dock 摆到副屏 → 继承 144 DPI → 尺寸放大 1.5 倍 → 落进无人区）。
//    留着不补防护 = 埋雷；补防护 = 给没人用的代码写维护成本。
//
// 保留而非补防护的理由：将来若真需要「按绝对坐标摆放辅助窗口」，
// 应重新按 `compute_geometry` 的口径实现（目标屏固定 + 用目标屏自己的 scale），
// 而不是复活这两个用窗口上下文的旧函数。

/// 按需创建辅助窗口（第三个及以后的窗口，control 页）。重复调用返回既有窗口，不新建。
///
/// 复用 `dock/index.html` 的 hash 路由，避免为开始菜单 / 游离图标再起一套前端构建。
/// 窗口一律**先隐藏**创建，由调用方摆好位置再 show。
pub fn ensure_window(
    app: &AppHandle,
    label: &str,
    url: &str,
    w: f64,
    h: f64,
) -> Result<WebviewWindow, String> {
    if let Some(win) = app.get_webview_window(label) {
        return Ok(win);
    }
    let win = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title("GlassSuite")
        .inner_size(w, h)
        .decorations(false)
        .transparent(true)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .shadow(false)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    #[cfg(windows)]
    if let Ok(hwnd) = win.hwnd() {
        apply_styles(hwnd.0 as isize).map_err(|e| e.to_string())?;
    }
    Ok(win)
}

/// 记录内容尺寸、缩放与热区（island 专用：dock 窗口由 glassdesk 移植逻辑 wholly 接管，
/// 不再走 fit_* 上报模型）。
fn remember(window: &WebviewWindow, state: &SharedState, w: f64, h: f64) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let hz = Hotzone {
        x: 0.0,
        y: 0.0,
        w,
        h,
    };
    *state.island_hotzone.lock().unwrap() = hz;
    *state.island_scale.lock().unwrap() = scale;
    *state.island_collapsed_size.lock().unwrap() = (w, h);
}

/// 前端上报岛内容尺寸（逻辑像素）。
///
/// 岛现在是**固定窗**（420×210）：内容在窗内自由布局，宽度不再驱动窗口尺寸，
/// 热区由前端 `set_hotzone` / `set_ball_hotzone` 上报。这里保留成命令只为兼容旧调用，
/// 实际只做一次固定尺寸对账（幂等），并把折叠尺寸记录给收起逻辑。
#[tauri::command]
pub fn fit_island(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<SharedState>>,
    w: f64,
    h: f64,
) -> Result<(), String> {
    winplat::log::log(&format!("fit_island ignored w={w} h={h} (fixed window)"));
    remember(&window, state.inner().as_ref(), w, h);
    if state.island_expanded.load(Ordering::Relaxed) {
        return Ok(());
    }
    place(&window, Anchor::Island, ISLAND_W, ISLAND_H)
}

// ---------------------------------------------------------------------------
// OC-20261124-001：ScaleFactorChanged 的按窗口决策
//
// 背景（sir 报「dock 右半被截断、偶尔发生」）：
//   dock 宽度由前端 fit_dock 上报（药丸实际宽 + padding），是单一真相源；
//   但旧实现在 DPI 事件里对 dock 调 `place(startup)`，而 startup = STARTUP_DOCK
//   = (800, 76) → 把窗口写回初始宽 → 右侧内容（实测 1064px）被裁掉约 264px。
//   前端 lastFit 去重是「与上次**上报值**比较」，它仍记得报过 1076 → 永远不再上报
//   → 窗口永久卡在 800 → 「偶尔发生」（只在换屏/跨屏触发 DPI 事件时）。
//
// 这里的单测把「dock 绝不能用启动尺寸覆盖」这条规则锁死，防止将来重构改回去。
// ---------------------------------------------------------------------------

#[cfg(test)]
mod scale_changed_tests {
    use super::*;

    #[test]
    fn dock_must_not_use_startup_size() {
        // dock 走 RepositionOnly：只挪位置，不改尺寸。
        assert_eq!(
            scale_changed_action("dock"),
            ScaleChangedAction::RepositionOnly
        );
        // 回归防线：dock 绝不能落到 PlaceWithStartupSize 分支。
        assert_ne!(
            scale_changed_action("dock"),
            ScaleChangedAction::PlaceWithStartupSize
        );
    }

    #[test]
    fn startmenu_invalidates_anchor_cache() {
        assert_eq!(
            scale_changed_action("startmenu"),
            ScaleChangedAction::InvalidateMenuAnchor
        );
    }

    #[test]
    fn island_and_unknown_use_startup_size() {
        // island 是固定尺寸窗口，重算位置与尺寸都正确。
        assert_eq!(
            scale_changed_action("island"),
            ScaleChangedAction::PlaceWithStartupSize
        );
        // 未知窗口保持旧行为（按启动尺寸 place），避免行为漂移。
        assert_eq!(
            scale_changed_action("some-future-window"),
            ScaleChangedAction::PlaceWithStartupSize
        );
    }
}

// ---------------------------------------------------------------------------
// OC-20261206-001 K1：目标屏决策 / 拓扑变化重摆 单测
// ---------------------------------------------------------------------------

#[cfg(test)]
mod display_topology_tests {
    use super::*;

    fn screen(name: &str, x: i32, primary: bool) -> ScreenInfo {
        ScreenInfo {
            name: Some(name.to_string()),
            x,
            y: 0,
            w: 1920,
            h: 1080,
            primary,
        }
    }

    fn two_screens() -> Vec<ScreenInfo> {
        vec![
            screen(r"\\.\DISPLAY2", 1920, false),
            screen(r"\\.\DISPLAY1", 0, true),
        ]
    }

    #[test]
    fn default_follows_windows_primary() {
        // 默认（未记忆）：目标屏 = Windows 主屏，与历史行为一致。
        let s = two_screens();
        assert_eq!(select_target_index(None, &s), Some(1));
        assert_eq!(select_target_index(Some(""), &s), Some(1), "空串 = 未设置");
        assert_eq!(select_target_index(Some("   "), &s), Some(1));
    }

    #[test]
    fn remembered_screen_wins_over_primary() {
        // 断电重接后 Windows 改判主屏：仍回到用户记忆的那块屏。
        let s = two_screens();
        assert_eq!(select_target_index(Some(r"\\.\DISPLAY2"), &s), Some(0));
        // 反过来：记忆的是主屏也无妨。
        assert_eq!(select_target_index(Some(r"\\.\DISPLAY1"), &s), Some(1));
    }

    #[test]
    fn missing_remembered_screen_falls_back_to_primary() {
        // 记忆屏被拔掉：退回 Windows 主屏，绝不随便落到另一块非主屏。
        let s = two_screens();
        assert_eq!(select_target_index(Some(r"\\.\DISPLAY9"), &s), Some(1));
        assert_eq!(
            select_target_index(None, &[]),
            None,
            "无屏时不炸，返回 None"
        );
        // 极端：没有任何屏标主屏 → 取第一块而不是失败。
        let no_primary = vec![ScreenInfo {
            primary: false,
            ..screen("A", 0, false)
        }];
        assert_eq!(select_target_index(None, &no_primary), Some(0));
    }

    #[test]
    fn selection_never_depends_on_window_screen() {
        // 回归线（OC-20261116-001）：「不得用 current_monitor」——目标屏决策的输入里
        // 根本没有「窗口此刻在哪块屏」，所以无论窗口落在哪，结果只由 preferred + 拓扑决定。
        let s = two_screens();
        assert_eq!(select_target_index(None, &s), select_target_index(None, &s));
        // 且绝不选非主屏（除非用户显式记忆了它）。
        let picked = select_target_index(None, &s).map(|i| &s[i]).unwrap();
        assert!(picked.primary);
    }

    #[test]
    fn topology_change_is_detected() {
        let a = topology_signature(&two_screens());
        // 顺序打乱不算变化（枚举顺序不保证稳定）。
        let mut reordered = two_screens();
        reordered.reverse();
        assert!(!topology_changed(&a, &topology_signature(&reordered)));
        // 主屏身份互换（断电重接后 Windows 改判主屏）→ 变化。
        let mut swapped = two_screens();
        swapped[0].primary = true;
        swapped[1].primary = false;
        assert!(topology_changed(&a, &topology_signature(&swapped)));
        // bounds 变化（重接后被摆到别的虚拟位置 / 分辨率变化）→ 变化。
        let mut moved = two_screens();
        moved[0].x = -1920;
        assert!(topology_changed(&a, &topology_signature(&moved)));
        // 少了一块屏 → 变化。
        let one = vec![screen(r"\\.\DISPLAY1", 0, true)];
        assert!(topology_changed(&a, &topology_signature(&one)));
    }

    #[test]
    fn rehome_never_resizes_dock_with_startup_size() {
        // 回归线（OC-20261124-001）：拓扑变化 / 归位路径上 dock 仍只重定位。
        assert_eq!(rehome_action("dock"), ScaleChangedAction::RepositionOnly);
        assert_ne!(
            rehome_action("dock"),
            ScaleChangedAction::PlaceWithStartupSize
        );
        assert_eq!(
            rehome_action("startmenu"),
            ScaleChangedAction::InvalidateMenuAnchor
        );
        assert_eq!(
            rehome_action("island"),
            ScaleChangedAction::PlaceWithStartupSize
        );
    }

    /// 回归线（OC-20261116-001 / 本卡 K1）：shell.rs 的几何路径不得再出现
    /// `current_monitor(` 调用——窗口落在哪块屏就继承哪块屏的 DPI，是整窗不可见事故的根因。
    #[test]
    fn shell_source_has_no_current_monitor_call() {
        let src = include_str!("shell.rs");
        // 拼接针头，避免测试自身的字面量命中自己。
        let needle = concat!("current_monitor", "(");
        let offenders: Vec<&str> = src
            .lines()
            .filter(|l| l.contains(needle))
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect();
        assert!(
            offenders.is_empty(),
            "shell.rs 不得用窗口所在屏做几何（禁用 current monitor 查询）：{offenders:?}"
        );
    }
}

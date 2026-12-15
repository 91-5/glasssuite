//! 应用内更新（OC-20261208-001）：检查更新 / 下载安装 / 重启 + 后台自动定期检查。
//!
//! **方案 A（卡 D5）**：前端只调本模块的自定义命令（`update_check` / `update_install` /
//! `update_relaunch` / `update_status`），`tauri-plugin-updater` 的全部调用收口在 Rust——
//! `capabilities/default.json` 不需要给任何窗口开 `updater:*` 权限，控制页 webview 接触
//! 不到下载 / 安装原语，也不依赖 `@tauri-apps/plugin-updater` npm 包。
//!
//! **自动检查（卡 D2）必须住在 Rust**：控制页窗口是按需创建的（热键 / 单实例唤起），
//! 放前端就等于「控制页不开永远不检查」。后台线程：启动后 30s 首检，之后每 30min
//! 一次（OC-20261214-002：6h → 30min，发布后控制页能很快知道）；控制页打开时若距
//! 上次检查已超过 10min 再补检一次。命中新版本只记日志 + 发 `update-available`
//! 事件，**绝不自动下载/安装**——安装必须用户在控制页点按钮确认。
//!
//! 隐私姿态（sir 2026-12-08 授权）：检查请求只发往 `tauri.conf.json` 配的单一 endpoint
//! （GitHub releases latest.json），不携带 settings / API key / 用户数据。签名校验
//! （`requireSignedVersion=true` + pubkey）由插件在安装前强制执行，私钥只在 CI secrets。
//!
//! Windows 安装流（读本地 crate 2.14.1 源码核验）：`download_and_install` 校验签名 →
//! 落临时文件 → `on_before_exit` 钩子（本模块用它还原原生桌面，见下）→ ShellExecuteW
//! 启动 NSIS 安装器（默认装完自动重启 app）→ `std::process::exit(0)`。因此
//! `update_install` 命令在 Windows 上通常**不会返回**：安装器起来进程就退出了。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, Updater, UpdaterBuilder, UpdaterExt};

use crate::control;

/// 启动后首次自动检查的延迟（卡 D2：避开启动资源争抢）。
pub const FIRST_CHECK_DELAY: Duration = Duration::from_secs(30);
/// 自动检查间隔（OC-20261214-002：6h → 30min；发布新版本后控制页能很快知道）。
pub const CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// 打开控制页时的补检阈值：距上次检查 ≥ 10min 才补检（10min 内重复打开不打扰）。
pub const OPEN_CHECK_STALE_MS: i64 = 10 * 60 * 1000;
/// 检查请求超时：后台线程不能被一个挂死的连接钉住。
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
/// 进度事件最小间隔：下载回调按 chunk 触发，不节流会每秒发上百条 IPC。
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(120);

/// 补检防抖：同一时刻只允许一个静默检查在飞。
/// 控制页打开会调 `update_status`，短时间反复打开 / 前后台循环都可能撞上，
/// 没有这把锁就会并发发起多次同一个检查请求。
static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 命令名（与 `packages/ipc-types/src/index.ts` 的 COMMANDS 逐字一致）。
pub const CMD_UPDATE_CHECK: &str = "update_check";
pub const CMD_UPDATE_INSTALL: &str = "update_install";
pub const CMD_UPDATE_RELAUNCH: &str = "update_relaunch";
pub const CMD_UPDATE_STATUS: &str = "update_status";
/// 事件名（同上，EVENTS）。
pub const EVT_UPDATE_AVAILABLE: &str = "update-available";
pub const EVT_UPDATE_PROGRESS: &str = "update-progress";

/// 进程内更新状态：手动检查与后台自动检查共用同一份。
#[derive(Default)]
pub struct UpdateState {
    /// 最近一次检查命中的新版本（`update_install` 的取件处）。检查失败（如离线）时
    /// 保留旧值——用户仍可安装先前发现过的版本。
    pending: Option<Update>,
    /// 上次检查结果（卡 D2 可选项：供控制页展示「上次检查/下次检查」）。
    last_check: Option<LastCheck>,
    /// 下次自动检查时间（Unix 毫秒）。
    next_check_at_unix_ms: Option<u64>,
    /// 安装进行中（后端真相，前端按钮禁用只是兜底）。
    installing: bool,
}

/// 谁触发的那次检查。
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckSource {
    Auto,
    Manual,
}

/// 上次检查的三态结果。
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckOutcome {
    UpToDate,
    Available,
    Error,
}

/// 一次检查的记录（进 `update_status` 下发给控制页）。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LastCheck {
    pub at_unix_ms: u64,
    pub outcome: CheckOutcome,
    pub source: CheckSource,
    /// 命中新版本时的版本号。
    pub version: Option<String>,
    /// 失败时的错误摘要（只含 endpoint / 网络/签名错误文本，无用户数据）。
    pub error: Option<String>,
}

/// 发现的新版本信息（`update_check` 返回值 + `update-available` 事件 payload）。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    /// 发布时间（来自 release manifest 的字符串形式）。
    pub date: Option<String>,
    /// 更新说明（manifest 的 `notes` / body）。
    pub notes: Option<String>,
}

/// `update_status` 返回的完整状态（控制页打开时补齐用）。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub current_version: String,
    pub pending: Option<UpdateInfo>,
    pub last_check: Option<LastCheck>,
    pub next_check_at_unix_ms: Option<u64>,
    pub installing: bool,
}

/// 下载 / 安装进度事件 payload（`update-progress`）。
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub downloaded: u64,
    /// 总字节数；服务器未给 Content-Length 时为 null（前端显示已下载 MB）。
    pub total: Option<u64>,
    /// true = 下载完成、安装器即将启动（Windows 上进程随后退出，这是最后一帧）。
    pub finished: bool,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 锁住共享更新状态。必须经 `State::inner()` 拿到原生 `&'r Mutex`——直接对 `State`
/// 临时值调 `lock()` 时 guard 借的是临时值，语句结束即被丢（E0716）。
fn lock_state(app: &AppHandle) -> MutexGuard<'_, UpdateState> {
    app.state::<Mutex<UpdateState>>().inner().lock().unwrap()
}

/// 把插件返回的 `Update` 压成契约里的小结构（不外发下载 URL / 签名）。
fn to_info(u: &Update) -> UpdateInfo {
    UpdateInfo {
        version: u.version.clone(),
        current_version: u.current_version.clone(),
        date: u.date.map(|d| d.to_string()),
        notes: u.body.clone(),
    }
}

/// OC-20261215-001：Windows 系统代理补探（仅复合格式场景出手）。
///
/// 背景：hyper-util 0.1.21（插件 `system-proxy` 默认 feature 的底层）读 WinInet
/// `ProxyServer` 时整串塞进 proxy URL、不拆分 `http=…;https=…` 复合格式，
/// `Uri::parse` 必败 → 系统代理被静默丢弃 → updater 直连；本机直连 GitHub
/// 不稳定时 updater 独死（浏览器 / git 走系统代理不受影响）。
/// （hyper-util 0.1.22 补了拆分，但把 `https=` 条目建成 TLS-to-proxy，对明文
/// 本地代理仍死——实测 `curl -x https://127.0.0.1:12334` 握手失败。）
///
/// 出手三条件（缺一不干预）：
/// 1. env 无 `HTTPS_PROXY` / `https_proxy`（env 路径 hyper-util 本来就处理正确）；
/// 2. registry `ProxyEnable = 1`；
/// 3. `ProxyServer` 含 `=`（复合格式；纯 `host:port` 格式 hyper-util 处理正确，
///    不干预，保留其 ProxyOverride 处理）。
///
/// 命中后取 `https=`（回退 `http=`）条目的 `host:port`，以**明文 `http://`** 返回——
/// WinInet 语义里 `https=` 指「为 HTTPS 流量服务的代理」，代理端口普遍只收明文
/// CONNECT。已知取舍：复合格式场景不模拟 ProxyOverride（该场景现状是代理被整串
/// 丢弃，无既有行为可回归）；socks-only 不支持（reqwest 未开 socks feature）。
///
/// **行为变化登记（OC-20261215-002 / 评审 AD7）**：补探命中 = 显式代理整体接管
/// reqwest 的系统检测，该场景下 `ProxyOverride` / `NO_PROXY` 旁路不再生效——
/// 对被接管场景（复合格式）而言现状是直连全断，接管是从不可用到可用的升级，
/// 不是既有旁路行为的回退。
#[cfg(windows)]
fn system_proxy_url() -> Option<String> {
    // env 检查含 ALL_PROXY/all_proxy（评审 AD1）：hyper-util 对 https 的 env
    // 优先级是 HTTPS_PROXY → ALL_PROXY，任一存在说明 env 路径已有代理，registry
    // 补探不得覆盖它。
    const ENV_PROXY_VARS: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
    if any_env_set(&ENV_PROXY_VARS, |k| std::env::var_os(k)) {
        return None;
    }
    let settings = windows_registry::CURRENT_USER
        .open("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
        .ok()?;
    if settings.get_u32("ProxyEnable").unwrap_or(0) == 0 {
        return None;
    }
    let server = settings.get_string("ProxyServer").ok()?;
    parse_compound_proxy(&server)
}

/// 复合格式 `ProxyServer` 解析（纯函数便于单测）：含 `=` 才视为复合格式，
/// `https=` 条目优先、`http=` 回退（scheme 匹配大小写不敏感，评审 AD2）；其余
/// 协议（socks/ftp 等）忽略。条目 authority 须是 `host[:port]` 形状（评审 AD3）：
/// 含 `://`、`/` 或空白字符视为畸形，跳过该条目；userinfo（`user:pass@host:port`）
/// 合法保留（reqwest 支持，且现状此类配置同样是直连，不劣化）。
/// 返回 `http://host:port`；None = 不干预（交给 hyper-util 系统检测）。
fn parse_compound_proxy(server: &str) -> Option<String> {
    if !server.contains('=') {
        return None;
    }
    let mut http_entry: Option<&str> = None;
    let mut https_entry: Option<&str> = None;
    for part in server.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let Some((scheme, authority)) = part.split_once('=') else {
            continue; // 裸条目（无 '='）：hyper-util 对纯格式的处理已正确
        };
        let authority = authority.trim();
        if !valid_authority(authority) {
            continue;
        }
        if scheme.trim().eq_ignore_ascii_case("https") {
            https_entry = Some(authority);
        } else if scheme.trim().eq_ignore_ascii_case("http") {
            http_entry = Some(authority);
        }
    }
    let authority = https_entry.or(http_entry)?;
    Some(format!("http://{authority}"))
}

/// authority 形状校验（评审 AD3）：`host[:port]`，可带 userinfo（`user:pass@`）。
/// 拒绝：空、含 `://`（scheme 前缀混入，如 `http=http://host:port`）、含 `/`、
/// 含空白字符。
fn valid_authority(authority: &str) -> bool {
    !authority.is_empty()
        && !authority.contains("://")
        && !authority.contains('/')
        && !authority.chars().any(char::is_whitespace)
}

/// env 代理变量任一存在即 true（评审 AD1）。抽出快照参数便于单测——
/// 生产调用传 `std::env::var_os`。
fn any_env_set<S: AsRef<str>>(
    vars: &[S],
    get: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> bool {
    vars.iter().any(|v| get(v.as_ref()).is_some())
}

/// 日志掩码（评审 AD4）：代理 URL 可能带 userinfo 凭据，进日志前把
/// `user:pass@` 折成 `***@`；解析失败返回占位符，绝不打原文。
fn mask_proxy_for_log(proxy: &str) -> String {
    match proxy.parse::<tauri::Url>() {
        Ok(url) => {
            if url.username().is_empty() && url.password().is_none() {
                proxy.to_string()
            } else {
                let host_port = match url.port() {
                    Some(p) => format!("{}:{p}", url.host_str().unwrap_or("")),
                    None => url.host_str().unwrap_or("").to_string(),
                };
                format!("{}://***@{host_port}", url.scheme())
            }
        }
        Err(_) => "[unparseable-proxy-url]".to_string(),
    }
}

/// 把系统代理（若命中复合格式场景）接到 UpdaterBuilder 上；显式代理会整体
/// 接管 reqwest 的系统检测（first-match），检查与下载共用同一配置。
#[cfg(windows)]
fn apply_system_proxy(builder: UpdaterBuilder) -> UpdaterBuilder {
    match system_proxy_url() {
        Some(proxy) => match proxy.parse::<tauri::Url>() {
            Ok(url) => {
                // 命中补探路径打点（评审 AD5），代理串经掩码（评审 AD4）
                winplat::log::log(&format!(
                    "updater: 系统代理补探命中（复合格式），显式代理接管: {}",
                    mask_proxy_for_log(&proxy)
                ));
                builder.proxy(url)
            }
            Err(_) => {
                winplat::log::log(&format!(
                    "updater: 系统代理 URL 解析失败（保守回退系统检测）: {}",
                    mask_proxy_for_log(&proxy)
                ));
                builder
            }
        },
        None => builder,
    }
}

/// 非 Windows：不做系统代理补探。
#[cfg(not(windows))]
fn apply_system_proxy(builder: UpdaterBuilder) -> UpdaterBuilder {
    builder
}

/// 统一构建 Updater：所有检查 / 安装都从这里走（endpoint、pubkey、
/// `requireSignedVersion` 全部继承 `tauri.conf.json`，本模块零覆盖）。
///
/// `on_before_exit`（OC-20261208-001）：插件在 Windows 上启动安装器后会直接
/// `std::process::exit(0)`，绕过控制页 CloseRequested 的还原逻辑；不挂这个钩子，
/// 守卫意图要等 10s 心跳超时才 fail-safe。与正常退出同一纪律：退出前还原原生桌面。
///
/// `timeout` 只给检查用（None = 不限；下载安装包不能设总超时）。
fn build_updater(app: &AppHandle, timeout: Option<Duration>) -> Result<Updater, String> {
    let builder = app.updater_builder().on_before_exit(|| {
        winplat::log::log("updater: 安装器已启动，退出前还原原生桌面");
        control::restore_native_desktop();
    });
    let builder = match timeout {
        Some(t) => builder.timeout(t),
        None => builder,
    };
    // OC-20261215-001：复合格式系统代理补探（检查与下载共用；未命中零改动）。
    let builder = apply_system_proxy(builder);
    builder.build().map_err(|e| e.to_string())
}

/// 网络类错误给个可读前缀（离线 / GitHub 不可达是常态，裸 reqwest 错误对用户是乱码）。
fn friendly_error(e: &str) -> String {
    let lower = e.to_lowercase();
    if lower.contains("error sending request")
        || lower.contains("timed out")
        || lower.contains("dns")
        || lower.contains("connection")
        || lower.contains("connect")
    {
        format!("无法访问更新服务器（离线或 GitHub 不可达）：{e}")
    } else {
        e.to_string()
    }
}

/// 把一次检查结果落进共享状态并对外发布：
/// - 命中新版本 → 存 pending + `emit(update-available)`；
/// - 错误 → 只记录，**不发事件**（卡 D2：后台失败静默，不弹窗不打扰）。
///   返回命中的 `UpdateInfo`（None = 已是最新或失败）。
fn record_result(
    app: &AppHandle,
    source: CheckSource,
    result: &Result<Option<Update>, String>,
) -> Option<UpdateInfo> {
    let mut guard = lock_state(app);
    let (outcome, info, version, error) = match result {
        Ok(Some(u)) => {
            let info = to_info(u);
            guard.pending = Some(u.clone());
            (
                CheckOutcome::Available,
                Some(info),
                Some(u.version.clone()),
                None,
            )
        }
        Ok(None) => {
            guard.pending = None;
            (CheckOutcome::UpToDate, None, None, None)
        }
        Err(e) => (CheckOutcome::Error, None, None, Some(e.clone())),
    };
    guard.last_check = Some(LastCheck {
        at_unix_ms: now_unix_ms(),
        outcome,
        source,
        version,
        error,
    });
    drop(guard);

    // 手动 / 自动检查命中都广播：控制页开着就显示「发现新版本 vX → 更新」，
    // 没开也无所谓（下次打开时 update_status 会补齐 pending）。
    if let Some(ref i) = info {
        let _ = app.emit(EVT_UPDATE_AVAILABLE, i.clone());
    }
    info
}

/// 记录「下次自动检查」时间（首检前 = now + 30s；之后 = now + 30min）。
fn set_next_check(app: &AppHandle, delay: Duration) {
    lock_state(app).next_check_at_unix_ms = Some(now_unix_ms() + delay.as_millis() as u64);
}

/// 静默检查（后台自动循环与「打开控制页补检」共用同一条路径）。
///
/// 纪律不变：不弹窗、不重试轰炸；命中新版本只记日志 + `update-available` 事件
/// （存 pending / 发事件都走 `record_result`，不重复添加事件）。
fn run_silent_check(app: &AppHandle) {
    winplat::log::log("updater: 自动检查开始（静默）");
    let result = match build_updater(app, Some(CHECK_TIMEOUT)) {
        Ok(u) => tauri::async_runtime::block_on(u.check()).map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    match &result {
        Ok(Some(u)) => winplat::log::log(&format!(
            "updater: 自动检查：发现新版本 {}（当前 {}）",
            u.version, u.current_version
        )),
        Ok(None) => winplat::log::log("updater: 自动检查：已是最新"),
        Err(e) => winplat::log::log(&format!("updater: 自动检查失败（静默，不重试）: {e}")),
    }
    record_result(app, CheckSource::Auto, &result);
}

/// 抢占检查名额：已有检查在飞时返回 false（防抖）。
fn try_begin_check() -> bool {
    !CHECK_IN_FLIGHT.swap(true, Ordering::SeqCst)
}

/// 释放检查名额（检查结束 —— 含失败 —— 都要释放）。
fn end_check() {
    CHECK_IN_FLIGHT.store(false, Ordering::SeqCst);
}

/// 发起一次静默检查（后台线程）。返回是否真的发起了。
///
/// 防抖：名额被占（控制页刚打开时补检在飞）就跳过本轮，等下一轮循环。
fn spawn_silent_check(app: &AppHandle) -> bool {
    if !try_begin_check() {
        winplat::log::log("updater: 自动检查跳过（已有检查在进行）");
        return false;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("updater-open-check".into())
        .spawn(move || {
            run_silent_check(&app);
            end_check();
        });
    if spawned.is_err() {
        end_check();
        winplat::log::log("updater: 补检线程启动失败（不影响主功能）");
        return false;
    }
    true
}

/// 「打开控制页」这一刻要不要补一次静默检查（纯函数，便于单测）。
///
/// - `None`（从没查过）→ 要查；
/// - `Some(last)` 且 `now − last ≥ stale_ms` → 要查（**含**等于边界的情况）；
/// - 否则（10min 内刚查过）→ 不查，避免反复打开控制页就打网络。
pub fn should_check_on_open(
    last_check_at_unix_ms: Option<i64>,
    now_unix_ms: i64,
    stale_ms: i64,
) -> bool {
    match last_check_at_unix_ms {
        None => true,
        Some(last) => now_unix_ms.saturating_sub(last) >= stale_ms,
    }
}

/// 手动检查（控制页「检查更新」按钮）。返回 `null` = 已是最新。
/// 命中则存进 pending 并发 `update-available`；失败把可读错误抛给前端。
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<Option<UpdateInfo>, String> {
    if lock_state(&app).installing {
        return Err("更新正在安装中".into());
    }
    winplat::log::log("updater: 手动检查开始");
    let result = match build_updater(&app, Some(CHECK_TIMEOUT)) {
        Ok(updater) => updater.check().await.map_err(|e| e.to_string()),
        Err(e) => Err(e),
    };
    match &result {
        Ok(Some(u)) => winplat::log::log(&format!(
            "updater: 手动检查：发现新版本 {}（当前 {}）",
            u.version, u.current_version
        )),
        Ok(None) => winplat::log::log("updater: 手动检查：已是最新"),
        Err(e) => winplat::log::log(&format!("updater: 手动检查失败: {e}")),
    }
    let info = record_result(&app, CheckSource::Manual, &result);
    result.map(|_| info).map_err(|e| friendly_error(&e))
}

/// 下载并安装 pending 里的新版本（**必须**用户点按钮触发，后台自动检查绝不调它）。
///
/// 进度经 `update-progress` 事件回显（120ms 节流）。Windows 上安装器启动后进程直接
/// `exit(0)`，本命令通常不会返回；能返回的场景（安装器启动失败 / 平台差异）都走
/// Err / Ok 正常链路。
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<(), String> {
    // 先验 pending 再置 installing：顺序反了会在「没有待安装更新」早退时把标志卡死。
    let pending = {
        let mut guard = lock_state(&app);
        if guard.installing {
            return Err("更新正在安装中".into());
        }
        let pending = guard.pending.clone();
        if pending.is_some() {
            guard.installing = true;
        }
        pending
    };
    let Some(pending) = pending else {
        return Err("没有待安装的更新，请先检查更新".into());
    };
    // 收口：成功清 pending，失败保留（用户可重试）；两条路径都还原 installing。
    let finish = |ok: bool| {
        let mut guard = lock_state(&app);
        guard.installing = false;
        if ok {
            guard.pending = None;
        }
    };

    let mut update = pending;
    // 检查阶段设的 15s 超时若带进下载会掐死几 MB 的安装包；下载不设总超时。
    update.timeout = None;
    winplat::log::log(&format!(
        "updater: 开始下载安装 v{}（当前 v{}）",
        update.version, update.current_version
    ));

    // 两个回调（每 chunk / 下载完成）都要读累计字节数，用共享累加器而不是各捕获一份拷贝。
    let acc = Arc::new(Mutex::new((0u64, None::<u64>)));
    let acc_chunks = Arc::clone(&acc);
    let acc_finish = Arc::clone(&acc);
    let app_for_chunks = app.clone();
    let app_for_finish = app.clone();
    let mut last_emit: Option<Instant> = None;
    let result = update
        .download_and_install(
            move |chunk, content_length| {
                let mut acc = acc_chunks.lock().unwrap();
                acc.0 = acc.0.saturating_add(chunk as u64);
                acc.1 = content_length;
                if last_emit.is_none_or(|t| t.elapsed() >= PROGRESS_MIN_INTERVAL) {
                    last_emit = Some(Instant::now());
                    let _ = app_for_chunks.emit(
                        EVT_UPDATE_PROGRESS,
                        UpdateProgress {
                            downloaded: acc.0,
                            total: acc.1,
                            finished: false,
                        },
                    );
                }
            },
            move || {
                let acc = acc_finish.lock().unwrap();
                let _ = app_for_finish.emit(
                    EVT_UPDATE_PROGRESS,
                    UpdateProgress {
                        downloaded: acc.0,
                        total: acc.1,
                        finished: true,
                    },
                );
            },
        )
        .await;

    match &result {
        Ok(()) => {
            winplat::log::log("updater: 下载校验安装完成，等待重启生效");
            finish(true);
            Ok(())
        }
        Err(e) => {
            let msg = friendly_error(&e.to_string());
            winplat::log::log(&format!("updater: 下载/安装失败: {e}"));
            finish(false);
            Err(msg)
        }
    }
}

/// 安装完成后重启（控制页「立即重启」按钮）。
///
/// 不清守卫意图：新实例几秒内起来并重写心跳，清了反而闪一下原生桌面。
/// Windows 正常路径其实轮不到它——安装器装完默认自动重启 app；留着兜底
/// 非 Windows 与「装完没重启」的场景。
#[tauri::command]
pub fn update_relaunch(app: AppHandle) {
    winplat::log::log("updater: 用户确认重启加载新版本");
    app.restart();
}

/// 状态查询（控制页打开时补齐：待安装版本 / 上次检查 / 下次自动检查时间）。
///
/// OC-20261214-002：控制页一打开就顺手补检一次 —— 距上次检查已 ≥ 10min（或从没查过）
/// 才发起，10min 内重复打开不打扰。补检在后台线程里静默跑，命中后照旧存 pending +
/// `update-available` 事件（前端无需改动即可亮出更新按钮）。
#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateStatus {
    let status = {
        let guard = lock_state(&app);
        UpdateStatus {
            current_version: app.package_info().version.to_string(),
            pending: guard.pending.as_ref().map(to_info),
            last_check: guard.last_check.clone(),
            next_check_at_unix_ms: guard.next_check_at_unix_ms,
            installing: guard.installing,
        }
    };
    // 正在安装时不补检：安装器已经把版本拉到本地，再查一遍只会添乱。
    if !status.installing {
        let last_at = status.last_check.as_ref().map(|l| l.at_unix_ms as i64);
        if should_check_on_open(last_at, now_unix_ms() as i64, OPEN_CHECK_STALE_MS) {
            spawn_silent_check(&app);
        }
    }
    status
}

/// 启动后台自动检查线程（卡 D2）。必须在 `UpdateState` 已 manage、窗口就绪后调用。
///
/// 节奏：启动后 30s 首检 → 之后每 30min（OC-20261214-002）。失败静默记日志（无弹窗、
/// 无重试轰炸）；命中新版本只记日志 + `update-available` 事件，不下载不安装。
pub fn spawn_auto_check(app: AppHandle) {
    set_next_check(&app, FIRST_CHECK_DELAY);
    let spawned = std::thread::Builder::new()
        .name("updater-auto-check".into())
        .spawn(move || {
            let mut first = true;
            loop {
                let delay = if first {
                    FIRST_CHECK_DELAY
                } else {
                    CHECK_INTERVAL
                };
                first = false;
                std::thread::sleep(delay);
                set_next_check(&app, CHECK_INTERVAL);
                if try_begin_check() {
                    run_silent_check(&app);
                    end_check();
                } else {
                    winplat::log::log("updater: 自动检查跳过（已有检查在进行）");
                }
            }
        });
    if spawned.is_err() {
        winplat::log::log("updater: 自动检查线程启动失败（不影响主功能）");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OC-20261121-008 同款教训：前端 interface 读 camelCase，Rust 侧一旦漏
    /// rename_all 输出 snake_case，控制页全部读到 undefined。锁死键名。
    #[test]
    fn update_types_serialize_camel_case_keys() {
        let info = UpdateInfo {
            version: "0.1.8".into(),
            current_version: "0.1.7".into(),
            date: Some("2026-12-08 12:00:00.0 +08:00".into()),
            notes: Some("更新按钮".into()),
        };
        let v = serde_json::to_value(&info).unwrap();
        for key in ["version", "currentVersion", "date", "notes"] {
            assert!(v.as_object().unwrap().contains_key(key), "缺 {key}: {v:?}");
        }
        assert!(!v.as_object().unwrap().contains_key("current_version"));

        let progress = UpdateProgress {
            downloaded: 100,
            total: Some(200),
            finished: false,
        };
        let v = serde_json::to_value(&progress).unwrap();
        for key in ["downloaded", "total", "finished"] {
            assert!(v.as_object().unwrap().contains_key(key), "缺 {key}: {v:?}");
        }

        let last = LastCheck {
            at_unix_ms: 1_762_000_000_000,
            outcome: CheckOutcome::UpToDate,
            source: CheckSource::Auto,
            version: None,
            error: None,
        };
        let v = serde_json::to_value(&last).unwrap();
        assert_eq!(v["outcome"], serde_json::json!("upToDate"));
        assert_eq!(v["source"], serde_json::json!("auto"));
        assert!(v.as_object().unwrap().contains_key("atUnixMs"));
    }

    /// IPC 契约锁：命令 / 事件名必须与 `packages/ipc-types/src/index.ts` 逐字一致
    /// （COMMANDS / EVENTS 表）。改名必须两侧同一次提交。
    #[test]
    fn ipc_names_locked_to_contract() {
        assert_eq!(CMD_UPDATE_CHECK, "update_check");
        assert_eq!(CMD_UPDATE_INSTALL, "update_install");
        assert_eq!(CMD_UPDATE_RELAUNCH, "update_relaunch");
        assert_eq!(CMD_UPDATE_STATUS, "update_status");
        assert_eq!(EVT_UPDATE_AVAILABLE, "update-available");
        assert_eq!(EVT_UPDATE_PROGRESS, "update-progress");
    }

    /// 卡 D2 的节奏常量：30s 首检 + 30min 间隔（改节奏须同步交付说明与文档）。
    #[test]
    fn auto_check_schedule_matches_card() {
        assert_eq!(FIRST_CHECK_DELAY, Duration::from_secs(30));
        assert_eq!(CHECK_INTERVAL, Duration::from_secs(30 * 60));
    }

    /// OC-20261214-002：打开控制页时的补检判据（四态）。
    /// None → 查；刚查过（<10min）→ 不查；超过 10min → 查；恰好等于边界 → 查（≥ 判据）。
    #[test]
    fn should_check_on_open_four_states() {
        let stale = OPEN_CHECK_STALE_MS;
        let now = 1_700_000_000_000i64;
        // 1) 从没查过 → 要查
        assert!(should_check_on_open(None, now, stale));
        // 2) 刚查过（1min 前）→ 不查
        assert!(!should_check_on_open(Some(now - 60_000), now, stale));
        // 3) 超时（11min 前）→ 要查
        assert!(should_check_on_open(Some(now - stale - 60_000), now, stale));
        // 4) 恰好等于边界（10min 前）→ 要查（≥ 判据）
        assert!(should_check_on_open(Some(now - stale), now, stale));
    }

    /// 阈值常量本身锁死：10min（改了要同步卡面）。
    #[test]
    fn open_check_stale_is_ten_minutes() {
        assert_eq!(OPEN_CHECK_STALE_MS, 10 * 60 * 1000);
    }

    /// 网络类错误给可读前缀；其他错误原样透传（不吞内容）。
    #[test]
    fn friendly_error_prefixes_network_failures() {
        assert!(
            friendly_error("error sending request for url (…)").starts_with("无法访问更新服务器")
        );
        assert!(friendly_error("operation timed out").starts_with("无法访问更新服务器"));
        assert_eq!(friendly_error("invalid signature"), "invalid signature");
    }

    // ===== OC-20261215-001：复合格式系统代理解析 =====

    /// 复合格式两协议同端口：取 https= 条目（本机真实形态）。
    #[test]
    fn compound_proxy_same_port_takes_https_entry() {
        assert_eq!(
            parse_compound_proxy("http=127.0.0.1:12334;https=127.0.0.1:12334"),
            Some("http://127.0.0.1:12334".into())
        );
    }

    /// 异端口：https= 条目优先（updater 只发 HTTPS 请求）。
    #[test]
    fn compound_proxy_https_entry_wins() {
        assert_eq!(
            parse_compound_proxy("http=10.0.0.1:8080;https=10.0.0.2:8443"),
            Some("http://10.0.0.2:8443".into())
        );
    }

    /// 仅 http= 条目 → 回退使用；仅 https= 条目 → 直接使用。
    #[test]
    fn compound_proxy_single_entry_fallbacks() {
        assert_eq!(
            parse_compound_proxy("http=10.0.0.1:8080"),
            Some("http://10.0.0.1:8080".into())
        );
        assert_eq!(
            parse_compound_proxy("https=p.local:8899"),
            Some("http://p.local:8899".into())
        );
    }

    /// 纯 host:port 格式不干预（hyper-util 处理正确，含 ProxyOverride）。
    #[test]
    fn plain_format_not_intercepted() {
        assert_eq!(parse_compound_proxy("127.0.0.1:12334"), None);
    }

    /// 不支持协议（socks/ftp）、空 authority、空串、全畸形 → None。
    #[test]
    fn unsupported_or_malformed_entries_ignored() {
        assert_eq!(parse_compound_proxy("ftp=127.0.0.1:21"), None);
        assert_eq!(parse_compound_proxy("socks=127.0.0.1:1080"), None);
        assert_eq!(parse_compound_proxy("http=;https="), None);
        assert_eq!(parse_compound_proxy(""), None);
        assert_eq!(parse_compound_proxy("=;=;"), None);
    }

    /// 空白容忍 + 混入裸条目不影响 https 条目提取。
    #[test]
    fn compound_proxy_tolerates_whitespace_and_noise() {
        assert_eq!(
            parse_compound_proxy(" http=10.0.0.1:8080 ;  https=10.0.0.2:8443 ; ; "),
            Some("http://10.0.0.2:8443".into())
        );
        assert_eq!(
            parse_compound_proxy("garbage;https=10.0.0.2:8443"),
            Some("http://10.0.0.2:8443".into())
        );
    }

    /// 解析结果必须是合法 URL（喂给 UpdaterBuilder::proxy 前的形状保证）。
    #[test]
    fn compound_proxy_result_is_valid_url() {
        let url = parse_compound_proxy("http=127.0.0.1:12334;https=127.0.0.1:12334").unwrap();
        let parsed = tauri::Url::parse(&url).unwrap();
        assert_eq!(parsed.host_str(), Some("127.0.0.1"));
        assert_eq!(parsed.port(), Some(12334));
    }

    /// 真机等价性冒烟：测试内独立读 registry 计算期望值，与 system_proxy_url()
    /// 输出比对。CI 干净 runner（ProxyEnable=0 或无键）与本机（复合格式）两态皆断言。
    #[cfg(windows)]
    #[test]
    fn system_proxy_url_matches_registry_truth() {
        let settings = windows_registry::CURRENT_USER
            .open("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
            .ok();
        let enabled = settings
            .as_ref()
            .map(|s| s.get_u32("ProxyEnable").unwrap_or(0))
            .unwrap_or(0);
        let server = settings.and_then(|s| s.get_string("ProxyServer").ok());
        let env_set = std::env::var_os("HTTPS_PROXY").is_some()
            || std::env::var_os("https_proxy").is_some()
            || std::env::var_os("ALL_PROXY").is_some()
            || std::env::var_os("all_proxy").is_some();
        let expected = if env_set {
            None
        } else {
            match (enabled == 1, server.as_deref()) {
                (true, Some(s)) => parse_compound_proxy(s),
                _ => None,
            }
        };
        assert_eq!(system_proxy_url(), expected);
    }

    // ===== OC-20261215-002：advisory 加固 =====

    /// AD2：scheme 大小写不敏感。
    #[test]
    fn compound_proxy_scheme_case_insensitive() {
        assert_eq!(
            parse_compound_proxy("HTTP=10.0.0.1:8080;HTTPS=10.0.0.2:8443"),
            Some("http://10.0.0.2:8443".into())
        );
        assert_eq!(
            parse_compound_proxy("Https=p.local:8899"),
            Some("http://p.local:8899".into())
        );
    }

    /// AD3：畸形 authority（scheme 前缀混入 / 含路径）跳过；有效条目仍可用。
    #[test]
    fn compound_proxy_rejects_malformed_authorities() {
        assert_eq!(parse_compound_proxy("https=http://127.0.0.1:8080"), None);
        assert_eq!(parse_compound_proxy("https=host/path:1"), None);
        assert_eq!(
            parse_compound_proxy("https=http://x:1;https=10.0.0.2:8443"),
            Some("http://10.0.0.2:8443".into())
        );
    }

    /// AD3：userinfo（user:pass@host:port）合法保留。
    #[test]
    fn compound_proxy_keeps_userinfo_authority() {
        assert_eq!(
            parse_compound_proxy("https=user:pass@10.0.0.2:8443"),
            Some("http://user:pass@10.0.0.2:8443".into())
        );
    }

    /// AD4：掩码——带凭据的折成 ***@，不带的原样。
    #[test]
    fn mask_proxy_for_log_masks_userinfo() {
        assert_eq!(
            mask_proxy_for_log("http://user:secret@127.0.0.1:12334"),
            "http://***@127.0.0.1:12334"
        );
        assert_eq!(
            mask_proxy_for_log("http://127.0.0.1:12334"),
            "http://127.0.0.1:12334"
        );
    }

    /// AD4：不可解析的代理串绝不进日志原文。
    #[test]
    fn mask_proxy_for_log_never_leaks_unparseable() {
        assert_eq!(mask_proxy_for_log("not a url"), "[unparseable-proxy-url]");
        assert_eq!(mask_proxy_for_log(""), "[unparseable-proxy-url]");
    }

    /// AD1：env 四变量任一存在即不干预（快照注入，不碰真实进程 env）。
    #[test]
    fn env_check_covers_all_four_proxy_vars() {
        let vars = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
        let none: std::collections::HashMap<&str, &str> = Default::default();
        let get = |k: &str| none.get(k).map(|s| std::ffi::OsString::from(*s));
        assert!(!any_env_set(&vars, get), "全空 → false");

        for set_var in vars {
            let mut m = std::collections::HashMap::new();
            m.insert(set_var, "http://proxy:1");
            let get = |k: &str| m.get(k).map(|s| std::ffi::OsString::from(*s));
            assert!(any_env_set(&vars, get), "{set_var} 单独存在 → true");
        }
    }
}

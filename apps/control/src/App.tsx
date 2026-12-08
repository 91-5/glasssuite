import { useCallback, useEffect, useState } from "react";
import {
  controlGetState,
  controlHotkeyStatus,
  controlLiveStatus,
  controlSetDock,
  controlSetIcons,
  controlSetIsland,
  controlSetTaskbar,
  displayMonitors,
  EVENTS,
  settingsSetTargetMonitor,
  subscribe,
  updateCheck,
  updateInstall,
  updateRelaunch,
  updateStatus,
  windowRehome,
  type ControlLiveStatus,
  type ControlSettings,
  type DisplayTargetState,
  type UpdateInfo,
  type UpdateProgress,
} from "@glasssuite/ipc-types";

// OC-20261118-002：四开关接真实 IPC（写 settings.json + 生效）。
// 语义：island/dock 是「开」，icons/taskbar 是「隐藏」（on=隐藏）。
// OC-20261118-003：加热键状态 + 实况回显。OC-20261121-004：裁撤冗余的全部恢复按钮。
type Key = "island" | "dock" | "icons" | "taskbar";

const ROWS: { key: Key; title: string; subtitle: string }[] = [
  { key: "island", title: "灵动岛", subtitle: "顶部信息面板" },
  { key: "dock", title: "桌面 Dock", subtitle: "底部图标栏" },
  { key: "icons", title: "桌面原生图标", subtitle: "隐藏后桌面只留岛与 Dock" },
  { key: "taskbar", title: "系统任务栏", subtitle: "隐藏后底部任务栏消失" },
];

function Switch({ on, busy, onClick }: { on: boolean; busy: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      disabled={busy}
      onClick={onClick}
      className={`switch ${on ? "on" : "off"} ${busy ? "busy" : ""}`}
    >
      <span className="knob" />
    </button>
  );
}

function SwitchState(s: ControlSettings): Record<Key, boolean> {
  return {
    island: s.islandEnabled,
    dock: s.dockEnabled,
    icons: s.desktopIconsHidden,
    taskbar: s.taskbarHidden,
  };
}

/** 意图 vs 实况是否背离（守卫没跑 / 权限不足时会出现）。 */
function driftMessage(intent: ControlSettings, live: ControlLiveStatus | null): string | null {
  if (!live) return null;
  const bits: string[] = [];
  if (intent.taskbarHidden === live.taskbarVisible) {
    bits.push(live.taskbarVisible ? "任务栏仍可见" : "任务栏已隐藏");
  }
  if (intent.desktopIconsHidden !== live.iconsHidden) {
    bits.push(live.iconsHidden ? "图标已隐藏" : "图标仍可见");
  }
  if (intent.islandEnabled !== live.islandVisible) {
    bits.push(live.islandVisible ? "岛已显示" : "岛未显示");
  }
  if (intent.dockEnabled !== live.dockVisible) {
    bits.push(live.dockVisible ? "Dock 已显示" : "Dock 未显示");
  }
  return bits.length ? `守卫未运行/权限不足，实际：${bits.join("、")}` : null;
}

export default function App() {
  const [state, setState] = useState<ControlSettings | null>(null);
  const [live, setLive] = useState<ControlLiveStatus | null>(null);
  const [hotkeyOk, setHotkeyOk] = useState<boolean | null>(null);
  const [busy, setBusy] = useState<Key | null>(null);
  const [error, setError] = useState<string | null>(null);
  // OC-20261206-001 K1：目标屏 + 窗口归位。
  const [display, setDisplay] = useState<DisplayTargetState | null>(null);
  const [displayBusy, setDisplayBusy] = useState(false);
  // OC-20261208-001：检查更新 / 更新 / 重启。
  // `updateInfo` 非空 = 已发现新版本（手动检查或后台自动检查的 update-available 事件），
  // 按钮从「检查更新」切成「更新」；安装必须用户点它确认，后台线程绝不自动安装。
  const [currentVersion, setCurrentVersion] = useState<string | null>(null);
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [updateBusy, setUpdateBusy] = useState<"check" | "install" | null>(null);
  const [progress, setProgress] = useState<UpdateProgress | null>(null);
  const [installed, setInstalled] = useState(false);
  const [updateMsg, setUpdateMsg] = useState<string | null>(null);

  // 首次加载：读真实状态 + 实况 + 热键注册状态 + 显示器/目标屏。
  useEffect(() => {
    controlGetState()
      .then(setState)
      .catch((e) => setError(`读取状态失败：${String(e)}`));
    controlLiveStatus().then(setLive).catch(() => {});
    controlHotkeyStatus().then(setHotkeyOk).catch(() => {});
    displayMonitors().then(setDisplay).catch(() => {});
  }, []);

  // OC-20261208-001：打开控制页时补齐更新状态（后台自动检查在控制页没开时也会跑，
  // 命中结果靠 update_status 取回）；订阅 update-available / update-progress 事件。
  useEffect(() => {
    updateStatus()
      .then((s) => {
        setCurrentVersion(s.currentVersion);
        setUpdateInfo(s.pending);
        if (s.installing) setUpdateBusy("install");
      })
      .catch(() => {});
    const offAvailable = subscribe<UpdateInfo>(EVENTS.updateAvailable, (info) => {
      setCurrentVersion(info.currentVersion);
      setUpdateInfo(info);
    });
    const offProgress = subscribe<UpdateProgress>(EVENTS.updateProgress, setProgress);
    return () => {
      offAvailable();
      offProgress();
    };
  }, []);

  /** 检查更新：无新版本 → footer「已是最新」；有 → 按钮变「更新」；失败 → 可读错误。 */
  const checkUpdate = useCallback(async () => {
    if (updateBusy) return;
    setUpdateBusy("check");
    setError(null);
    setUpdateMsg(null);
    setInstalled(false);
    try {
      const info = await updateCheck();
      setUpdateInfo(info);
      if (info) {
        setCurrentVersion(info.currentVersion);
      }
      setUpdateMsg(info ? `发现新版本 v${info.version}，点击「更新」安装` : "已是最新版本");
    } catch (e) {
      setError(`检查更新失败：${String(e)}`);
    } finally {
      setUpdateBusy(null);
    }
  }, [updateBusy]);

  /** 用户确认后下载并安装（进度经 update-progress 事件回显）。 */
  const installUpdate = useCallback(async () => {
    if (updateBusy) return;
    setUpdateBusy("install");
    setError(null);
    setUpdateMsg(null);
    setProgress(null);
    try {
      await updateInstall();
      // Windows：插件启动安装器后直接 exit(0)，通常走不到这里；走到这里说明安装器已
      // 启动但进程仍在（安装器装完会自动重启；没重启就给「立即重启」）。
      setInstalled(true);
      setUpdateMsg("已安装，重启后生效");
    } catch (e) {
      setError(`更新失败：${String(e)}`);
    } finally {
      setUpdateBusy(null);
    }
  }, [updateBusy]);

  /** 立即重启（成功时进程退出，Promise 不会 resolve）。 */
  const relaunch = useCallback(async () => {
    try {
      await updateRelaunch();
    } catch (e) {
      setError(`重启失败：${String(e)}`);
    }
  }, []);

  /** 目标屏：空串 = 跟随 Windows 主屏（默认）。后端写盘并立即重摆。 */
  const pickTarget = useCallback(async (name: string) => {
    if (displayBusy) return;
    setDisplayBusy(true);
    setError(null);
    try {
      await settingsSetTargetMonitor(name || null);
      setDisplay(await displayMonitors());
    } catch (e) {
      setError(`设置目标屏失败：${String(e)}`);
    } finally {
      setDisplayBusy(false);
    }
  }, [displayBusy]);

  /** 窗口归位：一键把岛 / Dock / 开始菜单按目标屏重摆。 */
  const rehome = useCallback(async () => {
    if (displayBusy) return;
    setDisplayBusy(true);
    setError(null);
    try {
      await windowRehome();
    } catch (e) {
      setError(`窗口归位失败：${String(e)}`);
    } finally {
      setDisplayBusy(false);
    }
  }, [displayBusy]);

  // 切换后 2s 用实况校验（卡 §2.3）：守卫是否真的执行了意图。
  useEffect(() => {
    if (busy !== null) return;
    const t = window.setTimeout(() => {
      controlLiveStatus().then(setLive).catch(() => {});
    }, 2000);
    return () => window.clearTimeout(t);
  }, [state, busy]);

  const apply = useCallback(async (key: Key, value: boolean) => {
    if (!state || busy) return;
    setBusy(key);
    setError(null);
    // 乐观更新，失败回滚 + 显示错误。
    const prev = state;
    setState({ ...state, ...({ [key]: value } as Partial<ControlSettings>) });
    try {
      let next: ControlSettings;
      switch (key) {
        case "island": next = await controlSetIsland(value); break;
        case "dock": next = await controlSetDock(value); break;
        case "icons": next = await controlSetIcons(value); break;
        case "taskbar": next = await controlSetTaskbar(value); break;
      }
      setState(next); // 以后端回执为准
    } catch (e) {
      setState(prev);
      setError(`切换失败：${String(e)}`);
    } finally {
      setBusy(null);
    }
  }, [state, busy]);

  const values = state ? SwitchState(state) : null;
  const drift = state ? driftMessage(state, live) : null;
  const hotkeyWarn = hotkeyOk === false;

  // OC-20261208-001：更新行文案。有新版本 → 标题带版本号；否则显示当前版本。
  const updateTitle = updateInfo ? `软件更新 · 发现新版本 v${updateInfo.version}` : "软件更新";
  const updateSub = updateInfo
    ? `当前 v${currentVersion ?? updateInfo.currentVersion} → 可更新到 v${updateInfo.version}`
    : currentVersion
      ? `当前版本 v${currentVersion}。启动后自动检查新版本（只检查，安装需手动确认）`
      : "检查是否有新版本";
  const updatePct =
    progress && progress.total ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100)) : null;

  return (
    <div className="app">
      <header className="head">
        <div className="brand">
          <span className="dot" />
          GlassSuite 控制中心
        </div>
        <div className="status">运行中</div>
      </header>

      {hotkeyWarn && (
        <div className="warn" role="alert">
          逃生舱不可用（逃生热键注册失败），请勿同时隐藏任务栏和桌面图标
        </div>
      )}
      {drift && <div className="warn" role="alert">{drift}</div>}

      <main className="rows">
        {ROWS.map((r) => (
          <div className="row" key={r.key}>
            <div className="meta">
              <div className="title">{r.title}</div>
              <div className="sub">{r.subtitle}</div>
            </div>
            <Switch
              on={values ? values[r.key] : false}
              busy={busy === r.key}
              onClick={() => apply(r.key, values ? !values[r.key] : false)}
            />
          </div>
        ))}
      </main>

      {/* OC-20261206-001 K1：目标屏 + 窗口归位。记忆屏用设备名标识，断电重接后 Windows
          改判主屏也能回到用户认定的那块；记忆屏不在时后端自动退回 Windows 主屏。 */}
      <section className="rows display-rows" aria-label="显示器">
        <div className="row">
          <div className="meta">
            <div className="title">目标屏</div>
            <div className="sub">岛 / 开始菜单固定在这块屏；Dock 仍跟随任务栏所在屏</div>
          </div>
          <select
            className="select"
            aria-label="目标屏"
            disabled={!display || displayBusy}
            value={display?.target ?? ""}
            onChange={(e) => pickTarget(e.target.value)}
          >
            <option value="">跟随 Windows 主屏</option>
            {(display?.monitors ?? []).map((m, i) => (
              <option key={m.name ?? `m${i}`} value={m.name ?? ""}>
                {`显示器 ${i + 1} · ${m.name ?? "未知"} · ${m.width}×${m.height}${m.primary ? "（主屏）" : ""}`}
              </option>
            ))}
          </select>
        </div>
        <div className="row">
          <div className="meta">
            <div className="title">窗口归位</div>
            <div className="sub">显示器断电重接 / 换主屏后，一键把所有窗口摆回目标屏</div>
          </div>
          <button type="button" className="btn" disabled={displayBusy} onClick={rehome}>
            归位
          </button>
        </div>
      </section>

      {/* OC-20261208-001：检查更新 / 更新 / 立即重启。安装必须用户点按钮确认。 */}
      <section className="rows update-rows" aria-label="软件更新">
        <div className="row">
          <div className="meta">
            <div className="title">{updateTitle}</div>
            <div className="sub" title={updateInfo?.notes ?? undefined}>{updateSub}</div>
          </div>
          {installed ? (
            <button type="button" className="btn" aria-label="立即重启" onClick={relaunch}>
              立即重启
            </button>
          ) : updateInfo ? (
            <button
              type="button"
              className="btn"
              aria-label="更新"
              disabled={updateBusy !== null}
              onClick={installUpdate}
            >
              {updateBusy === "install" ? "更新中…" : "更新"}
            </button>
          ) : (
            <button
              type="button"
              className="btn"
              aria-label="检查更新"
              disabled={updateBusy !== null}
              onClick={checkUpdate}
            >
              {updateBusy === "check" ? "检查中…" : "检查更新"}
            </button>
          )}
        </div>
        {updateBusy === "install" && (
          <div className="progress-row">
            <div
              className="progress"
              role="progressbar"
              aria-label="更新下载进度"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={updatePct ?? undefined}
            >
              <div className="bar" style={{ width: updatePct === null ? "100%" : `${updatePct}%` }} />
            </div>
            <span className="progress-text">
              {progress?.finished
                ? "下载完成，正在启动安装器…"
                : updatePct === null
                  ? `${(progress ? progress.downloaded / 1048576 : 0).toFixed(1)} MB`
                  : `${updatePct}%`}
            </span>
          </div>
        )}
      </section>

      <footer className="foot">
        <div className={`hint ${error || drift ? "err" : ""}`}>
          {error ?? updateMsg ?? (state ? "点击开关即时生效" : "正在读取状态…")}
        </div>
      </footer>
    </div>
  );
}

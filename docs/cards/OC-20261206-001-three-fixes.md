# OC-20261206-001 GlassSuite 三修复：显示拓扑归位 / 开始菜单目录实时刷新 / 独立消息通知岛

- 卡：`.tasks/OC-20261206-001.md`（基线 HEAD `55383b6`）
- 执行者：AutoClaw（单一执行者承接整卡——`lib.rs` / `shell.rs` / `ipc-types/index.ts` 三文件无并发写）
- 分支：`oc-20261206-001-three-fixes`，commit `0f8ea9c`（parent = 基线 `55383b6`，单一 commit；**未合 main、未 push**，待浮香 verdict + `verdict_gate.ps1`）
- 状态：IN_REVIEW → 送浮香独立评审（评审单 `review/agnes/GlassSuite-REVIEW-REQUEST-AGNES-20261206-021.md`）

---

## 1. K1 · 显示拓扑变化后窗口归位

### 做了什么
1. **目标屏决策抽成纯函数** `shell.rs::select_target_index(preferred, screens)`：用户记忆的设备名（在当前拓扑里找得到）→ Windows 主屏 → 枚举到的第一块。输入里**没有「窗口此刻落在哪块屏」**，`compute_geometry` / `reposition_only` 里的 `primary_monitor()` / `current_monitor()` 退路全部删除，改为 `target_screen(window)` → `geometry_on(target, …)`；逻辑→物理换算用**目标屏自己的** scale。
2. **稳定标识记忆目标屏**：新增 `settings.display.targetMonitor`（设备名 `\\.\DISPLAY1` 形态，`DisplaySettings`，serde camelCase，缺键 = None）。`None` = 跟随 Windows 主屏，**默认行为与现状一致**。记忆屏不在（真拔了）才退回主屏。岛前端整份保存 Settings 没有 `display` 段，`settings_update` 新增 `preserve_display` 用内存态回填（与 `preserve_control` 同一教训）。
3. **拓扑变化检测**：`shell.rs::spawn_display_watch` 每 2s 比对 `topology_signature`（设备名 / bounds / 主屏位，排序后比较），变化即 `run_on_main_thread(rehome_all)`。选轮询不选 `WM_DISPLAYCHANGE` 子类化：不引入 unsafe 窗口过程；断电→重接是两次变化，轮询两次都接住。
4. **归位入口 = 控制页按钮**（二选一，选控制页：不新增全局热键，热键候选链已很挤）。控制页新增两行：「目标屏」下拉（跟随 Windows 主屏 / 各显示器）、「窗口归位」按钮（`window_rehome` 命令）。目标屏变更（`settings_set_target_monitor`）写盘后立即 `rehome_all`。
5. `rehome_all` 对 island / dock / startmenu 复用 `scale_changed_action` 决策表（`rehome_action` 别名）：dock **只 `RepositionOnly` + `dock-refit`**，绝不被 `STARTUP_DOCK` 覆盖；startmenu 清锚点缓存，正开着则 `menu::reposition_if_visible` 立刻重摆；island 展开态按 `PANEL_W/H`、否则 `STARTUP_ISLAND` 重 place。

### 单测（新增 7 条，`shell::display_topology_tests` + settings ×2）
- `default_follows_windows_primary` / `remembered_screen_wins_over_primary` / `missing_remembered_screen_falls_back_to_primary` / `selection_never_depends_on_window_screen`
- `topology_change_is_detected`（顺序打乱不算变化；主屏互换 / bounds 变 / 少一块 → 变化）
- `rehome_never_resizes_dock_with_startup_size`（锁死 OC-20261124-001 回归线）
- `shell_source_has_no_current_monitor_call`（`include_str!` 源码守卫：shell.rs 非注释行不得出现 `current_monitor(`——锁死 OC-20261116-001 回归线）
- `island_save_preserves_current_display_section` / `display_section_round_trips_and_absent_key_means_default`

### 取舍与边界（请评审重点看）
- **设备名是否「稳定」**：`\\.\DISPLAYn` 是 Windows 对同一显示输出口的标识，同一屏同一口重接通常不变；换口/换 GPU 可能变——变了即走「找不到 → 退回主屏」，不致错位到副屏。未用 EDID（要读注册表 `ENUM\DISPLAY`，超出卡面 owned 范围）。
- **dock 仍跟随任务栏所在屏**：dock 位置真相源是 `dock/mod.rs` 的定位循环（用 `primary_taskbar_rect()`，120ms 一轮），拓扑变化后它自己就会回到 Windows 主屏任务栏上方，`rehome_all` 对 dock 的 `RepositionOnly` 只是把这一拍提前。**若用户把目标屏设为非 Windows 主屏，岛 / 开始菜单去目标屏，dock 仍在 Windows 主屏任务栏上**（dock 绑任务栏，不绑屏）。这是既有架构约束，未改 `dock/mod.rs`（不在卡面 owned files）。控制页副标题已明示。
- **拓扑变化瞬间岛若在展开态**：按面板尺寸重 place，前端收到 `island-placed` 重报热区；穿透状态不变。既有 `ScaleFactorChanged` 分支对展开态 island 仍按启动尺寸 place（历史行为，本卡未动，见 advisory）。

---

## 2. K2 · 开始菜单目录可刷新

### 做了什么
1. **`menu.rs` 扫描器可重入**：一次性 latch `EXTRACT_STARTED` 替换为 `SCAN_RUNNING` + `LAST_SCAN_OK`；原线程体提成 `catalog_scan(reason)`，`spawn_scan(reason)` 统一拉起（带 `ScanGuard`，线程含 panic 退出都释放运行标志，不会一次失败永不重扫）。**枚举 + 图标提取复用同一套** `com_enum_items()` + `IShellItemImageFactory`，不另起一套。重扫时新列表先从内存 `ICONS` 回填图标，避免先出一屏占位块。
2. **`refresh_catalog()` → `menu_refresh` 命令**（`dock/api.rs`，lib.rs 注册，返回 `bool`：false = 已有扫描在跑）。`MenuSnapshot` 新增 `scanning` 字段。
3. **前端刷新入口**：`Menu.tsx` 搜索框右侧新增「⟳」按钮（title「刷新应用列表（新装的软件点这里）」），点击 → `menu_refresh` → 自增 `pollSeq` 重启 400ms 轮询，轮询条件改为 `!ready || !icons_done || scanning`，扫完拿到新快照自动停。
4. **自动增量重扫**：`ensure_catalog()` 在展开时若 `should_auto_rescan(last_ok, now)`（从未扫过，或距上次成功 ≥ `CATALOG_TTL` = 10 分钟常量）则后台重扫一次；10 分钟内展开**不**枚举。单测 `auto_rescan_only_after_ttl` 锁死阈值边界。

### 验收口径对应
新装软件 → 打开开始菜单点 ⟳（或距上次扫描 >10 分钟直接展开）→ 列表出现 → ⊕ pin → 点击启动（后两条走既有 `menu_add` / `menu_launch`，未改）。

---

## 3. K3 · 独立消息通知岛

### 做了什么
1. **删展开面板通知流**：`Pill.tsx` 移除 `<NotificationStream>`、`notifications` prop 与 import；`App.tsx` 移除 `useNotificationStream()`；`useNotifications.ts` 删除 `useNotificationStream` / `latestPerDayApp` / `STREAM_CAP`；`NotificationStream.tsx` **删除**；`island.css` 删除 `.notif-stream/.notif-stream-head/.notif-empty/.notif-row/.notif-app/.notif-title/.notif-time`。
2. **新增独立消息通知岛** `notification/NotificationIsland.tsx`：收到 `EVENTS.notification` 即在**原岛正下方**弹出，`VISIBLE_MS = 5000` 后消失。多条连续通知**后来覆盖前者**（事件替换条目，计时器随条目重置，最后一条完整显示 5s）。与 AI 洞察条（同在药丸下方 65px）同时出现时下移到 112px 错开。
3. **实现路径 A（同窗浮层）**：绝对定位锚在药丸下方，island 窗口 420×210 容纳得下，`ISLAND_H` 未改；`pointer-events: none`、不进热区，窗口保持点击穿透。零新窗口、零新几何、零全屏让位改动。只在收起/悬停态显示——展开态面板铺满整窗，没有「原岛下方」可言。
4. **隐私红线未放宽**：只显示 app + 截断标题 + 时间；`NotificationItem` / `EVENTS.notification` 契约未改；不落盘、不进日志；`notifications.enabled` 默认 false 未改。
5. 未动的遗留：`SummaryBar.tsx` / `.island-notification*` 样式（基线即无引用，不在卡面 owned files，未删）。

---

## 4. 改动面（git diff --stat vs 55383b6）

| 文件 | K | 变化 |
|---|---|---|
| `src-tauri/src/shell.rs` | K1 | 目标屏纯函数 + 拓扑轮询 + rehome_all/window_rehome/display_monitors + 7 单测 |
| `src-tauri/src/settings.rs` | K1 | `DisplaySettings` + `preserve_display` + `settings_set_target_monitor` + 2 单测 |
| `src-tauri/src/lib.rs` | K1/K2 | 注册 4 命令；setup 启动 `spawn_display_watch` |
| `src-tauri/src/dock/menu.rs` | K1/K2 | 扫描器可重入、`refresh_catalog`、`reposition_if_visible`、`scanning`、1 单测 |
| `src-tauri/src/dock/api.rs` | K2 | `menu_refresh` |
| `src-tauri/src/control/mod.rs` | K1 | **超出卡面 owned files 的一行**：控制窗 580→720，容纳新增两行 |
| `packages/ipc-types/src/index.ts` | K1/K2 | 4 命令名 + `display` 设置字段 + 类型/函数 |
| `apps/control/src/App.tsx` + `style.css` | K1 | 目标屏下拉 + 窗口归位按钮 |
| `apps/dock/src/Menu.tsx` | K2 | ⟳ 刷新按钮 + 轮询含 `scanning` |
| `apps/island/src/App.tsx` / `Pill.tsx` / `island.css` | K3 | 删通知流；接 `NotificationIsland`；`.msg-island*` 样式 |
| `apps/island/src/notification/useNotifications.ts` | K3 | `VISIBLE_MS=5000`，删流 hook |
| `apps/island/src/notification/NotificationStream.tsx` → `NotificationIsland.tsx` | K3 | 删除 / 新建 |

---

## 5. Acceptance（改后整组实跑）

| 命令 | 结果 |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test --workspace` | 142 + 3 + 25 全过（基线 132+3+25，净增 10 条，只增不减） |
| `cargo build --release` | exit 0（Finished release in 3m41s） |
| `pnpm -r build` | exit 0（control / dock / island 三包 built） |
| `pnpm check` | exit 0 |
| `git grep 'OC-20261206' -- '*.md' '*.json' ':!node_modules'` | **exit 1（零命中）——口径问题，非回归**：该命令只搜已跟踪的 md/json，而含卡号的 `.tasks/`、`artifacts.json` 在 `.gitignore` 内、`docs/cards/` 未跟踪；基线 HEAD 上对往期卡号（`OC-20261124`）同一条命令也是 exit 1。补充实测：`git grep --untracked 'OC-20261206' -- '*.md' '*.json'` 命中本交付单；`git grep -c 'OC-20261206'`（不限扩展名）命中 14 个已跟踪源码文件。卡号存在、未被误改。 |

## 6. 真机验收（待 sir 配合，advisory-tier）

1. K1：主屏断电→重接（或 Windows 显示设置切主屏）→ 2s 内岛回目标屏顶部居中；控制页点「归位」一键重摆；记录 dock / startmenu 是否同步、有无残留副屏。
2. K2：新装软件 → 开始菜单点 ⟳（或 >10 分钟后展开）→ 出现在 ⊕ 列表 → pin → 启动。
3. K3：展开面板无通知列表区；制造一条系统通知（需先开 `notifications.enabled`）→ 原岛下方弹出消息通知岛 → ~5s 消失；日志无应用名 / 标题。

## 7. Advisory（作者自记）

- `ScaleFactorChanged` 分支对展开态 island 仍按启动尺寸 place（历史行为）；本卡只在拓扑变化 / 归位路径按展开态选尺寸，DPI 路径可下一卡对齐。
- dock 不随「目标屏」走（绑任务栏），若 sir 希望 dock 也可钉到非主屏，需改 `dock/mod.rs` 定位循环（独立卡）。
- `\\.\DISPLAYn` 非跨换口稳定；换口后退回主屏，不致错位。

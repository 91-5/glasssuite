# OC-20261206-002 应用启动时窗口自动归位（补 OC-20261206-001 启动首拍缺口）

- 卡：`.tasks/OC-20261206-002.md`；交接单：`D:\15812\projects\_handoffs\OC-20261206-002.glasssuite-impl-handoff.md`
- 执行者：AutoClaw（单一承接整卡）
- 分支：`oc-20261206-002-startup-rehome`，单一 commit，parent = 基线 `caf362b`；**未 push、未合并、未发版**
- 状态：IN_REVIEW → 送浮香独立评审（作者不自审、未写 verdict）

## 1. 改动

| 文件 | 内容 |
|---|---|
| `src-tauri/src/lib.rs` | setup 内 `spawn_display_watch(&handle)` 之后、`apply_on_boot` 之前，新增一次性 `shell::rehome_on_boot(&handle)`；失败只记日志 `rehome: 启动归位失败: …`，不影响启动 |
| `src-tauri/src/shell.rs` | 新增薄封装 `pub fn rehome_on_boot(app) -> Result<(), String>`：日志 `rehome: 启动首拍归位开始` → `rehome_all(app)` → 成功日志 `rehome: 首拍归位完成`。`rehome_all` / `window_rehome` 本体未改 |

未触碰 `settings.rs` / `dock/menu.rs` / `apps/**` / `packages/ipc-types/**`。

## 2. 实现取舍

- **为何不直接调 `window_rehome(handle.clone())`**：它固定打「用户触发窗口归位」日志，启动路径复用会让真机日志把启动归位误读成用户点击；卡面硬约束 4 要求日志证据，故加一个只带启动语义日志的薄封装，几何逻辑零改动（卡面允许 shell.rs 为启动日志而改）。
- **时序**：`settings::load` 在建窗之前已 `app.manage(Mutex::new(settings))`，`rehome_all` → `target_screen` 经 `try_state` 读到 `display.target_monitor`；调用点在 `create_windows` / `create_dock_windows` 之后，`get_webview_window` 不会返回 None。
- **幂等 / 默认行为**：目标屏为「跟随主屏」时 `select_target_index` 选 Windows 主屏，island 重 place 到主屏顶部居中（与建窗时 `compute_geometry` 同一算法，结果一致）；dock 仍只 `RepositionOnly` + `dock-refit`（尺寸真相源不变，OC-20261124-001）；startmenu 隐藏中仅清锚点缓存。
- **未重新引入 `current_monitor()`**：`shell_source_has_no_current_monitor_call` 源码扫描单测仍通过。
- `spawn_display_watch` 未改：其 `last=None` 首拍不算拓扑变化是正确语义（它是变化监听器），启动归位由本卡显式补上。

## 3. Acceptance（改后整组实跑，2026-12-07）

| 命令 | 退出码 / 结果 |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test --workspace` | exit 0 — 142 + 3 + 25 passed（与基线持平，本卡无新增纯函数，不增不减） |
| `cargo build --release` | exit 0（Finished release in 39.86s） |
| `pnpm -r build` | exit 0（control / dock / island built） |
| `pnpm check` | exit 0 |

`git diff --stat caf362b..HEAD`：仅 `src-tauri/src/lib.rs`、`src-tauri/src/shell.rs`、本交付单。

## 4. 越界申报

无。改动严格限于卡面 owned files（`lib.rs` 必须 + `shell.rs` 启动日志薄封装）+ 交付单。

## 5. 真机验收（待部署 v0.1.7 后由 sir 配合，advisory-tier）

1. 前置：控制页「目标屏」下拉确认为钉死的具体显示器（老 exe v0.1.6 无此入口，部署后首次需目视确认）。
2. 让岛跑偏（或断电重接）→ 重启应用 → island 自动回到目标屏顶部居中，无需点「归位」。
3. 日志：`glasssuite.log` 应依次出现 `rehome: 启动首拍归位开始`、`rehome: 首拍归位完成`（失败则为 `rehome: 启动归位失败: …`，且不影响启动）。
4. dock 仍在原屏、尺寸正常；目标屏为「跟随主屏」时 island 仍在 Windows 主屏。

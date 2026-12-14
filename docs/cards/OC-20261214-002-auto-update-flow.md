# OC-20261214-002 更新体验：发布新版本后控制页自动亮出更新按钮

- 卡：`.tasks/OC-20261214-002.md`
- 执行者：AutoClaw
- 分支：`oc-20261214-002-auto-update-flow`，parent = 基线 `58c59c5`；**未 push、未合并、未发版**
- 状态：IN_REVIEW（作者不自审、未写 verdict）

## 1. 改动

| 文件 | 内容 |
|---|---|
| `src-tauri/src/updater.rs` | ① `CHECK_INTERVAL` 6h → 30min；② 新增纯函数 `should_check_on_open(last, now, stale)` + 阈值常量 `OPEN_CHECK_STALE_MS`（10min）；③ 把自动循环体抽成 `run_silent_check(&app)`；④ 新增防抖 `spawn_silent_check(&app)`（`static CHECK_IN_FLIGHT: AtomicBool`）；⑤ `update_status` 命令在「距上次检查 ≥ 10min（或从没查过）」时后台 spawn 一次静默检查；⑥ 新增 2 个单测 + 改 1 个节奏断言 |

前端零改动：`update_status` 早已注册、已是「打开时补齐 pending + 订阅 `update-available` 亮按钮」的事件驱动模型（`apps/control/src/App.tsx` L111-150）。本卡只补「后端什么时候知道有新版本」这一环。

### 关键代码位

```rust
pub const CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);   // 6h → 30min
pub const OPEN_CHECK_STALE_MS: i64 = 10 * 60 * 1000;                  // 打开控制页的补检阈值

/// None → 查；Some(last) 且 now − last ≥ stale_ms → 查（含等于边界）；否则不查
pub fn should_check_on_open(last_check_at_unix_ms: Option<i64>, now_unix_ms: i64, stale_ms: i64) -> bool

static CHECK_IN_FLIGHT: AtomicBool = AtomicBool::new(false);         // 补检防抖
```

`update_status` 的补检分支：

```rust
if !status.installing {
    let last_at = status.last_check.as_ref().map(|l| l.at_unix_ms as i64);
    if should_check_on_open(last_at, now_unix_ms() as i64, OPEN_CHECK_STALE_MS) {
        spawn_silent_check(&app);
    }
}
```

## 2. 实现取舍

- **`run_silent_check` 是唯一静默检查路径**：后台 30min 循环与「打开控制页补检」共用同一函数，日志文案统一是 `updater: 自动检查开始（静默）`（卡面验收口径要看这一行）。命中后仍走 `record_result` —— 存 pending + `emit(update-available)`，**没有重复添加事件**。
- **防抖用模块级 `AtomicBool`**：`update_status` 可能被反复调用（控制页反复打开/唤起）。`spawn` 前 `swap(true)` 失败即跳过本轮；检查结束（含失败路径）统一 `store(false)` 释放。后台 30min 循环也走同一把锁 —— 补检在飞时本轮自动检查跳过（日志 `updater: 自动检查跳过（已有检查在进行）`），避免同一时刻两个检查请求。
- **安装中不补检**：`status.installing` 为真时跳过补检 —— 版本已经拉到本地，再查一遍只会添乱。这是本卡对卡面的一处小加固，已在此声明。
- **纯函数而非内联判断**：`should_check_on_open` 独立可测，四态（None / 刚查过 / 超时 / 恰好等于边界）都进单测；`update_status` 里只做一次调用 + 阈值比较。
- **失败静默纪律不变**：检查失败只记日志（`updater: 自动检查失败（静默，不重试）`），不弹窗、不重试轰炸。

## 3. Acceptance（实跑，2026-12-14）

| 命令 | 退出码 / 结果 |
|---|---|
| `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0（Finished dev profile in 23.49s） |
| `cargo test --workspace` | exit 0 — **148 + 3 + 25 = 176 passed / 0 failed**（基线 146 + 3 + 25 = 174，本卡 +2，只增不减） |
| `cargo build --release` | exit 0（Finished release in 1m 04s） |

新增单测：

| 测试 | 断言 |
|---|---|
| `should_check_on_open_four_states` | None → true；1min 前查过 → false；超阈值 11min → true；**恰好等于阈值 10min → true**（≥ 判据） |
| `open_check_stale_is_ten_minutes` | `OPEN_CHECK_STALE_MS == 10 * 60 * 1000` |
| `auto_check_schedule_matches_card`（改） | `CHECK_INTERVAL == Duration::from_secs(30 * 60)`；`FIRST_CHECK_DELAY` 仍 30s |

`git diff --stat`（vs 58c59c5）：仅 `src-tauri/src/updater.rs` + 本交付单。

## 4. 越界申报

无。改动严格限于卡面 owned file（`src-tauri/src/updater.rs`），前端 / ipc-types / lib.rs / capabilities 均未动。

## 5. 真机验收（待部署 v0.1.9 后由 sir 配合，advisory-tier）

1. 打开控制页（距上次检查 > 10min）→ `glasssuite.log` 出现一条 `updater: 自动检查开始（静默）`。
2. 10min 内重复打开控制页 → **不再**发起（日志无新的「自动检查开始（静默）」）。
3. v0.1.9 正式发布后验证 E2E：打开控制页，更新按钮自己亮起来，无需手动点「检查更新」。
4. 命中后仍只亮按钮、不自动下载 —— 下载/安装必须 sir 点确认。

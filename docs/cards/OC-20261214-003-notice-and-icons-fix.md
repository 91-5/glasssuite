# OC-20261214-003 两处修复：刷新横幅永久残留 + 守卫桌面图标开关反转

- 卡：`.tasks/OC-20261214-003.md`
- 执行者：AutoClaw
- 分支：`oc-20261214-003-notice-and-icons-fix`，parent = 基线 `58c59c5`；**未 push、未合并、未发版**
- 状态：IN_REVIEW（作者不自审、未写 verdict）
- 仓外文件 provenance：`D:\15812\tools\tb_guard.ps1` **sha256 前 8 位 = `57BF1842`**（完整 `57BF184261554BB169B5BBD45FC21DA041AA9CBD2A009F2968EFA956A9F62660`）。该文件在仓外，不在 `artifacts.json` freshness 清单内，以本 sha256 为准。

---

## Fix A · 开始菜单刷新「正在更新列表」横幅永久残留

### 改动

| 文件 | 内容 |
|---|---|
| `apps/dock/src/Menu.tsx` | 两条刷新提示改走 `showRefreshNotice()`（到点 1.8s 自动清，且只清自己那一条）；400ms 轮询 tick 检测到 `ready && icons_done && !scanning` 时当场清掉刷新横幅 |

- 判定文案集中在模块级常量 `REFRESH_NOTICES = ["正在重新扫描应用列表…", "正在扫描中，请稍候…"]` + `isRefreshNotice()`，两条清除路径共用同一判据。
- 错误提示（`flash("刷新失败：…")`、启动失败、电源操作失败等）走原来的 `flash()` 通道，行为未变、未回归。

### 根因复述

`refresh()` 里 `setNotice("正在重新扫描应用列表…")` / `setNotice("正在扫描中，请稍候…")` **没有任何清除路径**：`flash()` 的 1.8s 自动清除只用于错误分支，400ms 轮询 tick 只更新 `snap`/`refreshing`、不碰 `notice`。后端扫描无挂死证据（menu.log 里 12-12 两次手动扫描与 12-14 全部 expand 扫描均在 1.5s 内完成，`SCAN_RUNNING` 从未挂死），**未加投机性 watchdog**。

---

## Fix B · 守卫「桌面原生图标」开关反转

### 改动（仓外：`D:\15812\tools\tb_guard.ps1`）

1. **`Get-DesktopIconsView` 修正**：DefView 找不到时下沉到 `Progman` 的子窗口里再找（`EnumChildWindows`）。
2. **新增探针 `Get-DesktopIconsActualState`**：`EnumChildWindows(DefView)` → 找 `SysListView32` → `IsWindowVisible`。返回 `$true` = 显示中 / `$false` = 隐藏中 / `$null` = 探针不可用。
3. **主循环图标分支改为「意图 vs 真实状态」校准**：不一致才动作；探针 `$null` → 退回注册表判据并记 `icons probe unavailable`（fail-safe 不劣化）。
4. **`Sync-IconsState([bool]$want)`**：动作后 400ms 复读探针验证，未生效重试（最多 3 次尝试 = 1 + 2 次重试）；仍失败 → 记 `GUARD-B: icons toggle FAILED want=X actual=Y` 并**熔断停手**（`$iconsActionsDisabled`，此后不再对图标发任何动作 —— 探针失真时盲打 toggle 会来回打飞图标）。
5. **注册表降级为辅助记录**：仍随动作同步写 `HideIcons`（保持资源管理器语义一致），但不再作实际状态判据；意图与真实状态一致时把辅助记录同步过来。
6. **新增 `-Probe` 取证开关**：只打印一次真实状态就退出（`PROBE icons=shown|hidden|unavailable`），不执行任何动作 —— 卡面「证据先行」红线的落地手段。

### 根因修正（与卡面初始假设的三处出入，均为本机实测）

| 卡面假设 | 实测结论 | 处理 |
|---|---|---|
| DefView 用 `EnumWindows` 能找到 | **DefView 不是顶层窗口，是 `Progman` 的子窗口** —— 顶层枚举恒为 0，旧版 `Update-DesktopIcons` 从未走到 `WM_COMMAND 0x7402` 那条路，实际生效的只有「写注册表 + SHChangeNotify」 | `Get-DesktopIconsView` 改为顶层 + Progman 子窗口两路都找 |
| 隐藏态下 DefView 下「不存在 SysListView32 子窗口」 | SysListView32 **一直存在**（`LVM_GETITEMCOUNT` 恒为 46），变的是它的**可见性** | 判据用 `IsWindowVisible`，不是「有没有子窗口」，也不是 item 数 |
| 动作是「注册表 + 0x7402 切换」，注册表与视图脱钩导致反转 | 单写注册表 `HideIcons` **不会改变视图**（实测写完 1.2s 后可见性不变）—— 真正让图标显隐的是 0x7402 切换动作 | 动作固定为 toggle，注册表只作辅助记录；Explorer 自己在 toggle 后会同步注册表，我们的辅助写多数时候是空操作 |

反转的完整机理：旧判据拿注册表当「实际状态」、动作用的是 toggle 语义 —— 注册表与真实视图一旦脱钩（用户手动右键切视图、或旧版只写注册表不生效），此后每次「想藏」实际是「弹出来」、每次「想弹」实际是「藏起来」。新判据以探针（真实可见性）为准，注册表与视图脱钩不再影响判定。

### 探针证据（卡面红线：两种状态各一次输出）

```
# 图标隐藏态（registry HideIcons = 1，意图 desktop_icons_hidden = true）
PROBE[before] hidden (DefView=66210, SysListView32 visible=False)
action: SendMessage(DefView, WM_COMMAND 0x7402)
PROBE[after-toggle] shown (DefView=66210, SysListView32 visible=True)

# 图标显示态（registry HideIcons = 0）
PROBE[before] shown (DefView=66210, SysListView32 visible=True)
action: SendMessage(DefView, WM_COMMAND 0x7402)
PROBE[after-toggle] hidden (DefView=66210, SysListView32 visible=False)
```

（取证期间守护实例已停，两次 toggle 后状态已还原为初始的「隐藏」，registry 回到 1。）

新脚本自带探针的输出（同判据）：

```
PS> powershell -File D:\15812\tools\tb_guard.ps1 -Probe
PROBE icons=hidden
```

### 端到端验证（改完脚本 → 重启计划任务 → 改意图文件驱动）

```
2026-12-14 11:56:29.227 GUARD-B: start pid=40816 (mtime-alive, probe-based icons)
[11:56:30.073] 意图改为 desktop_icons_hidden=False
[11:56:30.593] probe=PROBE icons=shown      ← ≤0.5s 生效
2026-12-14 11:56:31.617 GUARD-B: icons hidden -> False
[11:56:33.993] app 把意图写回 true → probe=PROBE icons=hidden   ← ≤1.5s 生效
2026-12-14 11:56:35.551 GUARD-B: icons hidden -> True
```

- 隐藏 ≤2s 生效 ✓、显示 ≤2s 生效 ✓（两次都远低于 2s）。
- 日志出现 `icons hidden -> False` / `icons hidden -> True`，**无 FAILED**。
- 任务栏分支未受影响：`Shell_TrayWnd|visible=False`、`Shell_SecondaryTrayWnd|visible=False`，与意图 `taskbar_hidden = true` 一致。

## Acceptance

| 命令/步骤 | 退出码 / 结果 |
|---|---|
| `pnpm check` | exit 0 |
| `pnpm -r build` | exit 0（control / dock / island 三包 built） |
| `(Select-String -Path D:\15812\tools\tb_guard.ps1 -Pattern 'EnumChildWindows' \| Measure-Object).Count` | 3（TBH 声明 1 + `Get-DesktopIconsView` 1 + 探针 1） |
| 守卫重启 | 杀旧实例（`Stop-Process` pid 14572）→ `Start-ScheduledTask TaskbarHideGuard` → 日志新增 `GUARD-B: start pid=40816 (mtime-alive, probe-based icons)`（新实例在跑，防重入没把新实例挡掉） |
| 端到端翻转 | 隐藏 ≤2s / 显示 ≤2s 各一次 ✓；日志 `icons hidden -> True/False`，无 FAILED |
| 任务栏开关回归 | 任务栏仍按意图隐藏 ✓（`Set-Taskbar` 分支零改动） |
| 脚本体检 | BOM（EF BB BF）保留、行尾 LF、PowerShell 语法解析 `parse: OK` |
| `git diff --stat`（vs 58c59c5） | 仓内仅 `apps/dock/src/Menu.tsx` + 本交付单；仓外 `D:\15812\tools\tb_guard.ps1`（sha256 `57BF1842…`） |

## 越界申报

- 无。Fix A 改动限于 `apps/dock/src/Menu.tsx`；Fix B 改动限于本卡 owned 的仓外系统脚本 `D:\15812\tools\tb_guard.ps1`。
- 计划任务 `TaskbarHideGuard` 已按卡面要求重启（新脚本生效），当前实例 pid 40816。
- 说明：取证与 e2e 期间曾短暂停掉守卫实例（避免旧逻辑与探针实验互相干扰），实验结束后已恢复并重启；任务栏/图标的最终状态与 app 的意图文件一致。

## 真机验收（advisory-tier，待 sir 在控制页点一次确认）

1. 控制页「桌面原生图标」开关点一下 → 桌面图标应按预期显/隐（不是反向）；再点回来恢复。
2. 控制页「系统任务栏」开关点一下 → 任务栏显/隐正常（Fix B 未波及任务栏分支）。
3. 如仍有偏差，把 `tb_guard.log` 的最近 20 行发我 —— 新日志会明确写出每次意图切换与每次动作的结果（探针态、是否 FAILED）。

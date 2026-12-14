# OC-20261214-001 灵动岛「高级黑」+ Dock「透亮气泡感」玻璃

- 卡：`.tasks/OC-20261214-001.md`
- 执行者：AutoClaw
- 分支：`oc-20261214-001-island-dock-restyle`，parent = 基线 `58c59c5`；**未 push、未合并、未发版**
- 状态：IN_REVIEW（作者不自审、未写 verdict）

## 1. 改动（CSS-only，无 .tsx/.ts/.rs 触碰）

| 文件 | 内容 |
|---|---|
| `apps/island/src/styles/glass.css` | 新增高级黑色板变量；4 处玻璃面（`.collapse-ball` / `.insight-island` / `.notif-island` / `.pill`）改不透明底 + 去 backdrop-filter；`.panel-widgets` / `.notif-detail` 换次级面色 |
| `apps/island/src/island.css` | 4 处玻璃面（`.island-gear` / `.island-settings` / `.island-privacy-note` / `.msg-island`）改不透明底 + 去 backdrop-filter；齿轮 hover 底色换 `#1a1a21` |
| `apps/dock/src/dock.css` | `.dock-icons` 改「透亮气泡感」：底色由单层 `rgba(255,255,255,0.34)` 换成 180° 渐变薄白纱（0.22 / 0.10 / 0.16），圆角 16→18px，阴影改 `0 10px 28px rgba(0,0,0,0.16)` + 上下 inset 高光；`.dock.night-dim .dock-icons` 同步降一档 |

色板（新增 CSS 变量，`glass.css` 的 `:root`）：

```css
--gs-black-base:   #0a0a0c;   /* 岛主体 */
--gs-black-panel:  #101015;   /* 面板 / 浮层 */
--gs-black-sub:    #14141a;   /* 浮层内部的次级面 */
--gs-black-border: 1px solid rgba(255, 255, 255, 0.08);
```

### 全部改动选择器清单（卡面 Deliverable 3）

**`apps/island/src/styles/glass.css`**
- `:root`（新增 `--gs-black-base` / `--gs-black-panel` / `--gs-black-sub` / `--gs-black-border`）
- `.collapse-ball` — 底色 / 边框 / 去 backdrop-filter
- `.insight-island` — 底色 / 边框 / 去 backdrop-filter
- `.notif-island` — 底色 / 边框 / 去 backdrop-filter
- `.pill` — 底色 / 边框 / 去 backdrop-filter
- `.notif-detail` — 底色（次级面）
- `.panel-widgets` — 底色（次级面）

**`apps/island/src/island.css`**
- `.island-gear` — 底色 / 边框 / 去 backdrop-filter
- `.island-gear:hover` — 底色
- `.island-settings` — 底色 / 边框 / 去 backdrop-filter
- `.island-privacy-note` — 底色 / 边框 / 去 backdrop-filter
- `.msg-island` — 底色 / 边框 / 去 backdrop-filter

**`apps/dock/src/dock.css`**
- `.dock-icons` — 底色（渐变）/ 圆角 / 边框（不变）/ 阴影
- `.dock.night-dim .dock-icons` — 底色（渐变，夜间降一档）

## 2. 实现取舍

- **色板用 CSS 变量而不是散落的字面色值**：岛侧一共 11 处面要统一，变量是「一套色板」的唯一可维护形式；`island.css` 里也用同一组变量（带 fallback，`var(--gs-black-panel, #101015)`），即使 island.css 被单独加载也不会掉色。
- **边框统一 1px rgba(255,255,255,0.08)**：卡面给定值。原来各处是 0.1 / 0.12 不等，统一后高级黑的层次靠明度差（#0a0a0c → #101015 → #14141a）而不是靠透明度。
- **Dock 底色降到 0.10~0.22 区间**：卡面给的区间是「让 DWM 那层真模糊透出来」的意思 —— 原来单层 0.34 的白纱太厚，糊成一块灰板。这里用 180° 渐变（顶 0.22 / 中 0.10 / 底 0.16）配上下 inset 高光，顶亮、中透、底沿再收一道亮边，读起来是「一颗气泡」而不是「一块玻璃板」。平均不透明度仍落在卡面区间内。
- **窗口层 DWM 模糊没动**（`src-tauri/src/dock/desktop.rs` 不在本卡 owned 内），CSS 只画底色/边框/阴影。
- **零新增 `@keyframes`**：既有 `insight-in` / `notif-slide-in` / `ball-*` / `clock-pulse` 原样保留；`glass.css` 文件头红线未破。

## 3. Acceptance（实跑，2026-12-14）

| 命令 | 退出码 / 结果 |
|---|---|
| `pnpm check`（repo 根） | exit 0（ipc-types / shared-ui / control / dock / island 全过） |
| `pnpm -r build` | exit 0（control / dock / island 三包 built） |
| `(Select-String -Path apps\island\src\styles\glass.css,apps\island\src\island.css -Pattern 'backdrop-filter' \| Measure-Object).Count` | **0** |
| `git diff --stat`（vs 58c59c5） | 仅 `apps/dock/src/dock.css`、`apps/island/src/island.css`、`apps/island/src/styles/glass.css` |
| `git diff -U0 -- apps/island/src/styles/glass.css apps/island/src/island.css \| Select-String '^\+.*@keyframes'` | 无命中（不新增 keyframes） |

行尾：三个 CSS 全部保持 LF（`git ls-files --eol` → `w/lf`），与仓库 `* text=auto eol=lf` 一致。

## 4. 越界申报

无。改动严格限于卡面 owned files（3 个 CSS），无 .tsx/.ts/.rs 改动。

## 5. 真机验收（待部署后由 sir 目测，advisory-tier）

1. 岛：纯「高级黑」，不再有玻璃透底（药丸 / 收起球 / 通知岛 / 消息岛 / 设置面板 / 齿轮 / 隐私提示条全黑）。
2. Dock：透亮、有气泡感，底边与顶边有亮边；深色壁纸下不应糊成灰板。
3. 视觉微调以 sir 意见为准（最多一轮往返）。可调旋钮：`.dock-icons` 渐变三档透明度、上下 inset 高光强度、圆角 18px、阴影浓度。

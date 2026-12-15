# OC-20261214-004 灵动岛：免打扰（消息通知）开关移入展开面板

- 卡：`.tasks/OC-20261214-004.md`
- 执行者：AutoClaw
- 分支：`oc-20261214-004-mute-into-panel`，parent = 基线 `58c59c5`；**未 push、未合并、未发版**
- 状态：IN_REVIEW（作者不自审、未写 verdict）
- 依赖：卡面要求「001 合并后开工」。本卡基于 `main`（58c59c5）实现，**改动行与 001 不重叠**（001 动的是玻璃面底色/边框/backdrop-filter，本卡动的是 `.mute-btn` 删除 + 新增 `.panel-mute-row*`），因此可与 001 无冲突合并；但**合并顺序仍建议先 001 后 004**，让展开面板的配色整体落在 001 定下的高级黑基调上。

## 1. 改动

| 文件 | 内容 |
|---|---|
| `apps/island/src/components/island/CollapseBall.tsx` | 移除 `.mute-btn` 按钮 DOM、`muted` / `onToggleMute` props 与对应接口字段；组件只保留「收起/展开」一件事 |
| `apps/island/src/components/island/Pill.tsx` | 新增 `muted` / `onToggleMute` 两个 props；展开层 `.layer-expanded` 内新增「免打扰」行（`.panel-mute-row`），显示当前态并复用同一 `onToggleMute` 路径 |
| `apps/island/src/App.tsx` | `muted` / `onToggleMute` 从 CollapseBall 改传 Pill；小球热区高度 70 → 44（球下方已无铃铛）；免打扰状态改为 localStorage 持久 + 启动时回灌 `set_muted` |
| `apps/island/src/island.css` | 新增 `.panel-mute-row` / `.panel-mute-label` / `.panel-mute-btn`（含 `:hover` / `.on`）样式，配色贴 001 的高级黑体系 |
| `apps/island/src/styles/glass.css` | 删除已迁走的 `.mute-btn*` 旧样式（死代码），留一行指路注释 |

## 2. 实现取舍

- **只搬位置，不改语义**：门控链路 `insight && !muted`（AI 洞察条渲染）、后端 `set_muted`（AI 侧既不外联也不 emit）、`NotificationIsland` 的 `belowInsight` 判定，全部零改动。
- **持久化补齐（对卡面的一处必要补正，声明在此）**：卡面把 `set_muted` 描述成「持久化在后端 `src-tauri/src/window/mod.rs` L75」，实测那条只是 `SharedState` 里的一个 `AtomicBool`（`state.muted`）—— **进程退出即失忆**，仓库里也没有任何 `get_muted` 之类的读回命令。所以「重启 app 后状态保持」这条验收在原实现下不可能通过。本卡在不碰 Rust（不改 owned 范围外文件）的前提下补齐：前端用 `localStorage["glasssuite.mute.v1"]` 记住用户选择，启动时读出并回灌 `set_muted`，后端因此也是真静音（不是「界面上看着静音、后台仍在联网」）。localStorage 不可用（隐私模式）时降级为仅内存态，不阻塞启动。
- **新行放在展开层的头部（`.exp-head` 与进度条之间）**：展开态一打开就能看到，不用滚到图表区；样式与面板既有行一致（次级面 `#14141a` + `1px rgba(255,255,255,0.08)` 描边，与 001 的高级黑体系同源）。
- **小球热区 70 → 44**：旧高度是为「球 + 下方铃铛」留的；铃铛搬走后不收窄，鼠标划过球下方会留下不可见热区（可能吃掉桌面点击）。现按「容器 top 10 + padding 4 → 球 14..50」收成 `y: 10, h: 44`。
- **旧 `.mute-btn` CSS 直接删**：按钮 DOM 没了，留着就是死代码；`.panel-mute-btn` 是全新选择器，不复用旧类名，避免语义混淆。

## 3. Acceptance（实跑，2026-12-14）

| 命令/步骤 | 退出码 / 结果 |
|---|---|
| `pnpm check` | exit 0（ipc-types / shared-ui / control / dock / island 全过） |
| `pnpm -r build` | exit 0（control / dock / island 三包 built）；单独 `pnpm --filter @glasssuite/island build` 亦 exit 0 |
| `(Select-String -Path apps\island\src\components\island\CollapseBall.tsx -Pattern 'mute-btn' \| Measure-Object).Count` | **0** |
| `git diff --stat`（vs 58c59c5） | 仅 5 个 owned 文件（`apps/island/src/App.tsx`、`components/island/CollapseBall.tsx`、`components/island/Pill.tsx`、`island.css`、`styles/glass.css`）+ 本交付单 |

行尾：5 个文件全部 `w/lf`，与仓库 `* text=auto eol=lf` 一致。

## 4. 越界申报

- 无越界：本卡只动卡面 owned files（含 `island.css` / `glass.css`，且只碰免打扰相关选择器）。
- 唯一超出卡面字面描述的是 §2 的持久化补齐（localStorage + 启动回灌），**全部落在 owned 的 `App.tsx` 内**，Rust 侧零改动；理由与影响已在 §2 写明。

## 5. 真机验收（待部署后由 sir 配合，advisory-tier）

1. 收起球区域：不再出现 🔔/🔇 按钮（只有球本身）。
2. 展开面板：出现「免打扰」行，显示 `🔔 免打扰关` / `🔇 免打扰中`。
3. 点一下 → InsightBar（AI 洞察条）随动隐/显；后端日志能看到 AI 请求被静音（静音期间不外联）。
4. 重启 app → 免打扰状态保持（本次改动的关键验收点；原先重启即失忆）。

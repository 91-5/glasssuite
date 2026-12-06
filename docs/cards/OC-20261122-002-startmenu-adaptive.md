# OC-20261122-002 开始菜单 DPI 自适应（换显示器后比例/位置/遮挡修复）

## Context
sir 换显示器：旧 1920×1080@96DPI → 新 2560×1600@144DPI(150% 缩放)，单屏。
报告四症状：开始菜单①整体变小 ②图标文字只显示一半 ③位置偏 ④被 dock 遮挡。
实查确认：开始菜单窗口被异常缩到 240×320（设计逻辑尺寸 360×480），底边 1061 压在 dock 顶边 986 上重叠 75px。三窗口（island/dock/startmenu）实际 DPI 均为 144，但唯独 startmenu 没有 DPI 自适应逻辑——dock/island 走 shell.rs::compute_geometry 按目标屏换算，startmenu 另写一套且锚点缓存不含 scale。

## Deliverables（结果非过程）
1. 开始菜单展开时按目标屏几何重算尺寸+位置，恢复到设计尺寸 360×480，不再被异常缩小。
2. 面板底边夹在 dock 上沿之上（留 PANEL_GAP=6px），杜绝被 dock 遮挡。
3. 换显示器/改缩放后锚点缓存自动失效，下次展开按新几何重摆。
4. 前端图标网格随面板宽度自适应列数，窄面板不再裁切图标/文字。

## Owned files（独占）
- src-tauri/src/dock/menu.rs
- src-tauri/src/shell.rs
- apps/dock/src/dock.css

## Acceptance（带退出码命令）
- `cargo fmt --all -- --check` → exit 0
- `cargo clippy --workspace --tests -- -D warnings` → exit 0
- `cargo test --workspace` → exit 0（125 lib 测试，含新增 panel_size_scales_with_monitor_dpi）
- `pnpm check` → exit 0
- `pnpm build` → exit 0
- 真机（部署 sha 069F6535 后）：menu.log 出现 `panel show ... (positioned=true)`；面板 rect 底边 < dock 顶边；图标完整显示（sir 目验确认）

## 真机验收证据（已通过）
- 部署前面板 240×320 底边压 dock；部署后面板 360×480 @ (315,502)-(675,982)，底边 982 < dock 顶 986（不再遮挡）。
- menu.log：[14:40:59] panel show in 114ms (positioned=true) + panel focus GAINED。
- 图标完整显示：sir 目验确认。

## 关键设计说明
应用跑在 DPI 虚拟化模式，Tauri `scale_factor()` 报告 1.0；`set_size(PhysicalSize(360,480))` 直接设物理像素，把旧版被异常缩到 240×320 的面板恢复到设计尺寸。未采用 GetDpiForWindow/96 放大到 540×720 的方案——实测证明那是错误方向（会以实测为准，避免 OC-007 式"逻辑对但改错层"翻车）。

## 状态
GATED → 待合并。浮香 #018 PASS(blockers=0)；commit `f8c95cd`（3 文件 +71/-15）。

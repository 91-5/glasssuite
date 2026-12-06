/**
 * 独立消息通知岛（OC-20261206-001 K3）。
 *
 * sir 约定：有消息通知时，在**原本的岛正下方**生成一个消息通知岛弹出，显示 5 秒后消失。
 * 旧实现把通知塞进展开面板里的静态列表（平时看不到），本组件取而代之。
 *
 * 实现路径 A（同窗浮层）：绝对定位锚在药丸下方，island 窗口（420×210）内即可容纳——
 * 零新窗口、零新几何路径；`pointer-events: none` 且不进热区，窗口保持点击穿透。
 *
 * 隐私红线不放宽：只显示 应用名 + 截断标题 + 时间。后端契约 `NotificationItem` 本就没有
 * 正文；前端不落盘、不进日志。显示时长由 `useNotifications` 的 VISIBLE_MS（5000）决定，
 * 多条连续通知「后来覆盖前者」。
 *
 * 与 AI 洞察条（InsightBar，同在药丸下方 65px）叠放时下移错开（`belowInsight`）。
 */
import type { NotificationItem } from "@glasssuite/ipc-types";

function timeOf(ts: number): string {
  const d = new Date(ts);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

export function NotificationIsland({
  item,
  belowInsight,
}: {
  item: NotificationItem;
  belowInsight: boolean;
}) {
  return (
    <div
      className={`msg-island${belowInsight ? " msg-island--stacked" : ""}`}
      role="status"
      aria-live="polite"
    >
      <span className="msg-island-dot" aria-hidden="true" />
      <span className="msg-island-app">{item.app}</span>
      <span className="msg-island-title">{item.title}</span>
      <span className="msg-island-time">{timeOf(item.arrivedAt)}</span>
    </div>
  );
}

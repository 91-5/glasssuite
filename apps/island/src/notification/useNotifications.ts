/** 通知摘要条：只保留最近一条，显示 5s 后自动消失（OC-20261206-001 K3）。 */
import { useEffect, useState } from "react";
import { EVENTS, subscribe, type NotificationItem } from "@glasssuite/ipc-types";

/** 消息通知岛显示时长（sir 约定：弹出 5 秒后消失）。 */
const VISIBLE_MS = 5_000;

/**
 * 收起态消息通知岛的数据源：收到 `notification` 事件即显示，VISIBLE_MS 后自动清空。
 *
 * 多条连续通知的策略：**后来覆盖前者**——每次事件替换当前条目，计时器随条目重置
 * （effect 依赖 item，新条目到来时先清旧计时器再起新的），所以最后一条总能完整显示 5 秒。
 */
export function useNotifications(): NotificationItem | null {
  const [item, setItem] = useState<NotificationItem | null>(null);

  useEffect(() => subscribe<NotificationItem>(EVENTS.notification, setItem), []);

  useEffect(() => {
    if (!item) return;
    const id = window.setTimeout(() => setItem(null), VISIBLE_MS);
    return () => window.clearTimeout(id);
  }, [item]);

  return item;
}

/**
 * 首启一次性隐私提示：用户显式打开通知读取后，第一次启动告知「纯本地，不上报」。
 * 只在 localStorage 里记一个不含任何内容的标记。
 */
const NOTICE_KEY = "glasssuite.privacy-notice.v1";

export function usePrivacyNotice(enabled: boolean): boolean {
  const [show, setShow] = useState(false);

  useEffect(() => {
    if (!enabled) return;
    try {
      if (localStorage.getItem(NOTICE_KEY)) return;
    } catch {
      return; // 隐私模式下 localStorage 不可用，不阻塞启动
    }
    setShow(true);
    const id = window.setTimeout(() => {
      setShow(false);
      try {
        localStorage.setItem(NOTICE_KEY, "1");
      } catch {
        /* 忽略：下次启动再提示一次即可 */
      }
    }, 5_000);
    return () => window.clearTimeout(id);
  }, [enabled]);

  return show;
}

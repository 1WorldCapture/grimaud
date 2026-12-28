import { useState } from "react";

const MIN = 260;
const MAX = 640;
const DEFAULT = 380;

export const clampWidth = (width: number) => Math.round(Math.min(MAX, Math.max(MIN, width)));

/** 对话栏的宽度和是否收起，记在本机 */
export function useChatLayout() {
  const [width, setWidth] = useState(() => clampWidth(Number(localStorage.getItem("chat-width")) || DEFAULT));
  const [collapsed, setCollapsed] = useState(() => localStorage.getItem("chat-collapsed") === "1");
  return {
    width,
    collapsed,
    resize(next: number) {
      setWidth(clampWidth(next));
      localStorage.setItem("chat-width", String(clampWidth(next)));
    },
    collapse(next: boolean) {
      setCollapsed(next);
      localStorage.setItem("chat-collapsed", next ? "1" : "0");
    },
  };
}

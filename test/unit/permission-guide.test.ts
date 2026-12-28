import { expect, it, vi } from "vitest";

vi.mock("electron", () => ({}));
const { besideSettings, nextPermission } = await import("../../src/main/permission-guide");

const screen = { x: 0, y: 33, width: 1512, height: 900 };

it("悬浮窗优先放右边，放不下放左边，再不行压在底部", () => {
  expect(besideSettings({ x: 21, y: 33, width: 723, height: 887 }, screen)).toEqual({ x: 756, y: 153 });
  expect(besideSettings({ x: 780, y: 33, width: 723, height: 887 }, screen)).toEqual({ x: 308, y: 153 });
  const squeezed = besideSettings({ x: 100, y: 33, width: 723, height: 887 }, { ...screen, width: 900 });
  expect(squeezed.y).toBe(920 - 132 - 12);
});

it("先辅助功能，再屏幕录制", () => {
  expect(nextPermission({ accessibility: false, screenRecording: false })).toBe("accessibility");
  expect(nextPermission({ accessibility: true, screenRecording: false })).toBe("screenRecording");
  expect(nextPermission({ accessibility: true, screenRecording: true })).toBeNull();
});

import { expect, test, vi } from "vitest";
import type { DesktopWindow } from "../../src/shared/types";
import { backgroundArgs, type Desktop, WindowSession } from "../../src/main/desktop";

test("只在驱动接受时传 delivery_mode", () => {
  expect(backgroundArgs("click", new Set(["pid", "delivery_mode"]))).toEqual({ delivery_mode: "background" });
  expect(backgroundArgs("set_value", new Set(["pid", "value"]))).toEqual({});
});

test("不能保证在后台的操作不执行", () => {
  expect(() => backgroundArgs("click", new Set(["pid"]))).toThrow("没有执行");
  expect(() => backgroundArgs("set_value", undefined)).toThrow("没有执行");
});

const open = (windowId: string, title: string): DesktopWindow => ({ windowId, title, pid: 7, width: 600, height: 400 });

function session(windows: DesktopWindow[]) {
  const state = { windows };
  const act = vi.fn(async () => ({ text: "ok" }));
  const call = vi.fn(async () => ({ text: "内容", images: [{ dataBase64: "", mimeType: "image/png" }], structuredJson: '{"screenshot_width":600,"screenshot_height":400}' }));
  const desktop = { windows: async () => state.windows, launch: async () => state.windows, act, call } as unknown as Desktop;
  const onView = vi.fn();
  return { state, act, onView, window: new WindowSession(desktop, { id: "app", kind: "desktop", name: "文本编辑" } as never, onView, () => {}) };
}

test("只操作读取过的窗口", async () => {
  const { window, act } = session([open("1", "甲"), open("2", "乙")]);
  await expect(window.type("x")).rejects.toThrow("还没有读取过");
  expect((await window.read({ tree: true })).text).toContain("当前是「甲」");
  await window.type("x");
  await window.switchTo("2");
  await expect(window.type("x")).rejects.toThrow("当前窗口是「乙」");
  expect(act).toHaveBeenCalledTimes(1);
});

test("窗口中途关掉后不会改到别的窗口", async () => {
  const { window, state, act } = session([open("1", "甲"), open("2", "乙")]);
  await window.read({ tree: true });
  state.windows = [open("2", "乙")];
  await expect(window.setElement("s:1", "x")).rejects.toThrow("没有执行");
  expect(act).not.toHaveBeenCalled();
});

test("标题变了才通知界面，当前窗口不变", async () => {
  const { window, state, onView } = session([open("1", ""), open("2", "乙")]);
  await window.refresh({ launch: false });
  await window.refresh({ launch: false });
  expect(onView).toHaveBeenCalledTimes(1);
  state.windows = [open("2", "乙"), open("1", "note.txt")];
  await window.refresh({ launch: false });
  expect(window.view.current?.title).toBe("note.txt");
  expect(onView).toHaveBeenCalledTimes(2);
});

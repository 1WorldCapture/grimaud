import { expect, test, vi } from "vitest";

vi.mock("electron", () => ({}));
const { HoverReveal } = await import("../../src/main/web-bar");

const top = { x: 300, y: 2 };
const page = { x: 300, y: 300 };

test("在顶端停够时间才出来，路过不算", () => {
  const hover = new HoverReveal();
  expect(hover.update(top, 900, 0)).toBe(false);
  expect(hover.update(page, 900, 300)).toBe(false);
  expect(hover.update(top, 900, 400)).toBe(false);
  expect(hover.update(top, 900, 800)).toBe(false);
  expect(hover.update(top, 900, 900)).toBe(true);
});

test("出来后在地址栏上不收，离开一会儿才收", () => {
  const hover = new HoverReveal();
  hover.set(true);
  expect(hover.update({ x: 300, y: 40 }, 900, 0)).toBe(true);
  expect(hover.update(page, 900, 100)).toBe(true);
  expect(hover.update({ x: 300, y: 40 }, 900, 300)).toBe(true);
  expect(hover.update(page, 900, 400)).toBe(true);
  expect(hover.update(page, 900, 800)).toBe(false);
});

test("光标在窗口外面或对话栏上时不出来", () => {
  const hover = new HoverReveal();
  for (const now of [0, 1000]) expect(hover.update({ x: -20, y: 2 }, 900, now)).toBe(false);
  for (const now of [2000, 3000]) expect(hover.update({ x: 300, y: -4 }, 900, now)).toBe(false);
});

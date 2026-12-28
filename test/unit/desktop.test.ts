import { expect, test } from "vitest";
import { backgroundArgs } from "../../src/main/desktop";

test("只在驱动接受时传 delivery_mode", () => {
  expect(backgroundArgs("click", new Set(["pid", "delivery_mode"]))).toEqual({ delivery_mode: "background" });
  expect(backgroundArgs("set_value", new Set(["pid", "value"]))).toEqual({});
});

test("不能保证在后台的操作不执行", () => {
  expect(() => backgroundArgs("click", new Set(["pid"]))).toThrow("没有执行");
  expect(() => backgroundArgs("set_value", undefined)).toThrow("没有执行");
});

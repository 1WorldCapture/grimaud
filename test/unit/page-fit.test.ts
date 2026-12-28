import { expect, it } from "vitest";
import { fitZoom } from "../../src/main/page-fit";

it("稍宽的网页缩到刚好放下，太宽的保持原样", () => {
  expect(fitZoom(1000, 900)).toBe(1);
  expect(fitZoom(1049, 1080)).toBe(0.97);
  expect(fitZoom(700, 1000)).toBe(0.7);
  expect(fitZoom(600, 2000)).toBe(1);
});

import { expect, it, vi } from "vitest";

vi.mock("electron", () => ({ safeStorage: {} }));
const { closeToolCalls, dropCompacted } = await import("../../src/main/agent");

it("中途停止后给没做完的工具调用补上结果", () => {
  const messages = [
    { role: "user" as const, content: "做事" },
    {
      role: "assistant" as const,
      content: [
        { type: "tool_use" as const, id: "a", name: "screenshot", toolset_name: "browser" as const, input: {} },
        { type: "tool_use" as const, id: "b", name: "memory", input: {} },
      ],
    },
  ];
  const closed = closeToolCalls(messages);
  expect(closed).toHaveLength(3);
  expect(closed[2]).toMatchObject({
    role: "user",
    content: [
      { type: "tool_result", tool_use_id: "a", toolset_name: "browser", is_error: true },
      { type: "tool_result", tool_use_id: "b", is_error: true },
    ],
  });
  expect(closeToolCalls(closed)).toBe(closed);
});

it("压缩后只留压缩点开始的消息", () => {
  const messages = [
    { role: "user" as const, content: "旧" },
    { role: "assistant" as const, content: [{ type: "compaction" as const, content: "摘要" }] },
    { role: "user" as const, content: "新" },
  ];
  expect(dropCompacted(messages as never)).toEqual(messages.slice(1));
  expect(dropCompacted([{ role: "user", content: "新" }])).toHaveLength(1);
});

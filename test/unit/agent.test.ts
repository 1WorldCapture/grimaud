import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, it, vi } from "vitest";
import { memoryTools } from "../../src/main/memory";

vi.mock("electron", () => ({ safeStorage: {} }));
const { explain } = await import("../../src/main/agent");

const call = async (tools: ReturnType<typeof memoryTools>, name: string, input: object) => {
  const { definition } = tools.find((tool) => tool.definition.name === name)!;
  const { content } = await definition.execute("1", input as never, undefined, undefined, undefined as never);
  return content.map((part) => (part.type === "text" ? part.text : "")).join("");
};

it("记忆只能读写自己目录里的 Markdown 文件", async () => {
  const outer = mkdtempSync(join(tmpdir(), "grimaud-"));
  writeFileSync(join(outer, "secret.md"), "机密");
  const tools = memoryTools(join(outer, "memory"));
  expect(await call(tools, "memory_list", {})).toContain("还没有");
  await call(tools, "memory_write", { path: "skills/发邮件.md", content: "先登录" });
  expect(await call(tools, "memory_list", {})).toBe("skills/发邮件.md");
  expect(await call(tools, "memory_read", { path: "skills/发邮件.md" })).toBe("先登录");
  for (const path of ["../secret.md", join(outer, "secret.md"), "skills/../../secret.md", "a.sh", "."]) {
    await expect(call(tools, "memory_read", { path })).rejects.toThrow("只能用");
  }
  await expect(call(tools, "memory_write", { path: "a.md" })).rejects.toThrow();
});

it("把服务返回的错误说成人话", () => {
  expect(explain("401 Incorrect API key provided")).toContain("API key 无效");
  expect(explain("Connection error.")).toContain("连不上");
  expect(explain("别的错误")).toBe("别的错误");
});

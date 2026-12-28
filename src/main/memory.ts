import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve, sep } from "node:path";
import { z } from "zod";
import { type AgentTool, defineTool, ToolError } from "./tools";

const MAX_FILE = 100_000;

/** agent 的记忆和技能。只能读写这个应用自己的记忆目录，碰不到电脑上的其他文件。 */
export function memoryTools(root: string): AgentTool[] {
  mkdirSync(root, { recursive: true });
  const locate = (path: string): string => {
    const full = resolve(root, path);
    if (!full.startsWith(resolve(root) + sep) || !/\.md$/.test(full)) throw new ToolError("只能用记忆目录里的 .md 文件，例如 notes.md 或 skills/发邮件.md");
    return full;
  };
  const path = z.string().describe("相对路径，例如 notes.md 或 skills/发邮件.md");
  return [
    defineTool({
      name: "memory_list",
      description: "列出你记下的笔记和技能文件。",
      input: z.object({}),
      run: async () => {
        const files = readdirSync(root, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile());
        return files.map((entry) => relative(root, join(entry.parentPath, entry.name)).split(sep).join("/")).sort().join("\n") || "（还没有记忆）";
      },
    }),
    defineTool({
      name: "memory_read",
      description: "读取一个记忆文件。",
      input: z.object({ path }),
      run: async (input) => {
        const file = locate(input.path);
        if (!existsSync(file)) throw new ToolError(`没有这个文件：${input.path}`);
        return readFileSync(file, "utf8") || "（空文件）";
      },
    }),
    defineTool({
      name: "memory_write",
      description: "新建或整篇替换一个记忆文件。改已有的文件前先读一遍，别丢掉还有用的内容。",
      input: z.object({ path, content: z.string().max(MAX_FILE) }),
      run: async (input) => {
        const file = locate(input.path);
        mkdirSync(dirname(file), { recursive: true });
        writeFileSync(file, input.content);
        return `已保存 ${input.path}`;
      },
    }),
    defineTool({
      name: "memory_delete",
      description: "删除一个过时的记忆文件。",
      input: z.object({ path }),
      run: async (input) => {
        const file = locate(input.path);
        if (!existsSync(file)) throw new ToolError(`没有这个文件：${input.path}`);
        rmSync(file);
        return `已删除 ${input.path}`;
      },
    }),
  ];
}

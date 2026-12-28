import type { AgentToolResult, ToolDefinition } from "@earendil-works/pi-coding-agent";
import { setTimeout as sleep } from "node:timers/promises";
import { z } from "zod";

/** 会原样告诉模型的失败原因。 */
export class ToolError extends Error {}

export interface ToolOutput {
  text?: string;
  image?: { data: string; mimeType: string };
}

export interface AgentTool {
  definition: ToolDefinition;
  /** 要看得懂图片才有用，模型不支持图片时不提供 */
  needsVision: boolean;
}

/** 用普通的函数调用格式定义工具，任何支持工具调用的模型都能用。 */
export function defineTool<S extends z.ZodObject>(options: {
  name: string;
  description: string;
  input: S;
  needsVision?: boolean;
  run(input: z.output<S>, signal: AbortSignal | undefined): Promise<ToolOutput | string>;
}): AgentTool {
  const { $schema: _, ...parameters } = z.toJSONSchema(options.input, { io: "input" });
  return {
    needsVision: options.needsVision ?? false,
    definition: {
      name: options.name,
      label: options.name,
      description: options.description,
      parameters: parameters as ToolDefinition["parameters"],
      // 操作的是同一个页面或窗口，一步做完再做下一步
      executionMode: "sequential",
      async execute(_id, params, signal): Promise<AgentToolResult<undefined>> {
        signal?.throwIfAborted();
        const parsed = options.input.safeParse(params);
        if (!parsed.success) throw new ToolError(z.prettifyError(parsed.error));
        const output = await options.run(parsed.data, signal);
        const { text, image } = typeof output === "string" ? { text: output, image: undefined } : output;
        const content: AgentToolResult["content"] = [];
        if (text || !image) content.push({ type: "text", text: text || "完成" });
        if (image) content.push({ type: "image", ...image });
        return { content, details: undefined };
      },
    },
  };
}

export const WAIT = {
  description: "等几秒，让页面或软件反应过来。",
  input: z.object({ seconds: z.number().min(0).max(30) }),
  run: async ({ seconds }: { seconds: number }, signal: AbortSignal | undefined) => {
    await sleep(seconds * 1000, undefined, { signal });
    return "完成";
  },
};

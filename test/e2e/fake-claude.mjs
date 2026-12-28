import { createServer } from "node:http";

/**
 * 假的 Claude API：按脚本依次返回内容，让测试走真实的 SDK、工具和界面，但不花钱也不需要密钥。
 * 脚本里的每一步是一组内容块，或根据请求生成内容块的函数。
 */
export async function startFakeClaude() {
  const requests = [];
  let script = [];
  let failure = null;
  const server = createServer(async (request, response) => {
    let raw = "";
    for await (const chunk of request) raw += chunk;
    const body = JSON.parse(raw);
    requests.push(body);
    const step = script.shift() ?? [{ type: "text", text: "脚本用完了" }];
    let blocks;
    try {
      blocks = typeof step === "function" ? step(body) : step;
    } catch (error) {
      // 断言失败时让这一轮正常结束，测试才能收尾；错误由 check() 抛出
      failure ??= error;
      script = [];
      blocks = [{ type: "text", text: "测试断言失败" }];
    }
    response.writeHead(200, { "content-type": "text/event-stream" });
    const send = (event) => response.write(`event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`);
    send({
      type: "message_start",
      message: { id: `msg_${requests.length}`, type: "message", role: "assistant", model: body.model, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } },
    });
    blocks.forEach((block, index) => {
      if (block.type === "text") {
        send({ type: "content_block_start", index, content_block: { type: "text", text: "" } });
        send({ type: "content_block_delta", index, delta: { type: "text_delta", text: block.text } });
      } else {
        send({ type: "content_block_start", index, content_block: { ...block, id: `toolu_${requests.length}_${index}`, input: {} } });
        send({ type: "content_block_delta", index, delta: { type: "input_json_delta", partial_json: JSON.stringify(block.input) } });
      }
      send({ type: "content_block_stop", index });
    });
    const stop_reason = blocks.some((block) => block.type === "tool_use") ? "tool_use" : "end_turn";
    send({ type: "message_delta", delta: { stop_reason, stop_sequence: null }, usage: { output_tokens: 1 } });
    send({ type: "message_stop" });
    response.end();
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const check = () => {
    if (failure) throw failure;
  };
  return { url: `http://127.0.0.1:${server.address().port}`, requests, play: (steps) => (script = [...steps]), check,  close: () => server.close() };
}

export const say = (text) => ({ type: "text", text });
export const browser = (name, input = {}) => ({ type: "tool_use", name, toolset_name: "browser", input });
export const computer = (name, input = {}) => ({ type: "tool_use", name, toolset_name: "computer", input });
export const tool = (name, input = {}) => ({ type: "tool_use", name, input });

const partText = (part) => part.text ?? (part.type === "image" ? "" : JSON.stringify(part));

/** 上一轮工具结果里的全部文字，包括标签页状态 */
export function lastText(body) {
  return body.messages
    .at(-1)
    .content.flatMap((block) => (typeof block.content === "string" ? [block.content] : (block.content ?? []).map(partText)))
    .join("\n");
}

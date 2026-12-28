import { createServer } from "node:http";

/**
 * 假的模型服务，兼容 OpenAI 接口：按脚本依次返回内容，让测试走真实的 Pi、工具和界面，但不花钱也不需要密钥。
 * 脚本里的每一步是一组内容块，或根据请求生成内容块的函数。
 */
export async function startFakeModel() {
  const requests = [];
  let script = [];
  let failure = null;
  const server = createServer(async (request, response) => {
    let raw = "";
    for await (const chunk of request) raw += chunk;
    if (request.headers.authorization !== "Bearer test-key") {
      return response.writeHead(401, { "content-type": "application/json" }).end('{"error":{"message":"Incorrect API key provided"}}');
    }
    if (request.method === "GET" && request.url === "/v1/models") {
      const data = [{ id: "text-only", architecture: { input_modalities: ["text"] } }, { id: "see-all", name: "全能", architecture: { input_modalities: ["text", "image"] } }];
      return response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ object: "list", data }));
    }
    if (request.url !== "/v1/chat/completions") return response.writeHead(404).end();
    const body = JSON.parse(raw);
    let blocks;
    if (body.messages.at(-1).content === "回复 OK" || JSON.stringify(body.messages.at(-1)).includes('"回复 OK"')) blocks = [say("OK")];
    else {
      requests.push(body);
      const step = script.shift() ?? [say("脚本用完了")];
      try {
        blocks = typeof step === "function" ? await step(body) : step;
      } catch (error) {
        // 断言失败时让这一轮正常结束，测试才能收尾；错误由 check() 抛出
        failure ??= error;
        script = [];
        blocks = [say("测试断言失败")];
      }
    }
    response.writeHead(200, { "content-type": "text/event-stream" });
    const send = (delta, finish_reason = null) =>
      response.write(`data: ${JSON.stringify({ id: "1", object: "chat.completion.chunk", model: body.model, choices: [{ index: 0, delta, finish_reason }] })}\n\n`);
    let index = 0;
    for await (const block of blocks) {
      if (block.text !== undefined) send({ content: block.text });
      else send({ tool_calls: [{ index, id: `call_${requests.length}_${index++}`, type: "function", function: { name: block.name, arguments: JSON.stringify(block.input) } }] });
    }
    send({}, index > 0 ? "tool_calls" : "stop");
    response.end("data: [DONE]\n\n");
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const check = () => {
    if (failure) throw failure;
  };
  return { url: `http://127.0.0.1:${server.address().port}`, requests, play: (steps) => (script = [...steps]), check, close: () => server.close() };
}

export const say = (text) => ({ text });
export const tool = (name, input = {}) => ({ name, input });

/** 上一轮全部工具结果里的文字 */
export function lastText(body) {
  const from = body.messages.findLastIndex((message) => message.role === "assistant");
  return body.messages
    .slice(from + 1)
    .flatMap((message) => (typeof message.content === "string" ? [message.content] : message.content.map((part) => part.text ?? "")))
    .join("\n");
}

// Local Responses API fixture for the real Codex App Server.
import { createServer } from "node:http";

export const say = (text) => ({ text });
export const tool = (name, input = {}) => ({ name, input });

export function lastText({ input }) {
  const last = input.findLastIndex((item) => item.type === "function_call");
  return input.slice(last + 1).filter((item) => item.type === "function_call_output")
    .flatMap(({ output }) => typeof output === "string" ? [output] : output.map((part) => part.text).filter(Boolean)).join("\n");
}

export async function stream(response, blocks, id) {
  response.writeHead(200, { "content-type": "text/event-stream" });
  const send = (name, fields) => {
    const type = "response." + name;
    response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...fields })}\n\n`);
  };
  const output = [];
  send("created", { response: { id, status: "in_progress" } });
  let reply;
  for await (const block of blocks) {
    const index = output.length;
    if (block.text !== undefined) {
      if (!reply) {
        reply = { type: "message", id: "msg_" + id, role: "assistant", content: [] };
        send("output_item.added", { output_index: index, item: reply });
        reply.content.push({ type: "output_text", text: "" });
      }
      reply.content[0].text += block.text;
      send("output_text.delta", { item_id: reply.id, output_index: index, content_index: 0, delta: block.text });
    } else {
      const item = { type: "function_call", id: `fc_${id}_${index}`, call_id: `call_${id}_${index}`, name: block.name, arguments: "" };
      send("output_item.added", { output_index: index, item });
      item.arguments = JSON.stringify(block.input);
      send("function_call_arguments.delta", { item_id: item.id, output_index: index, delta: item.arguments });
      send("output_item.done", { output_index: index, item });
      output.push(item);
    }
  }
  if (reply) {
    send("output_item.done", { output_index: output.length, item: reply });
    output.push(reply);
  }
  send("completed", { response: { id, status: "completed", output } });
  response.end();
}

export async function startFakeModel(extraModels = []) {
  const requests = [];
  let requestCount = 0;
  let script = [];
  let failure;
  const server = createServer(async (request, response) => {
    requestCount++;
    let raw = "";
    for await (const chunk of request) raw += chunk;
    if (request.headers.authorization !== "Bearer test-key") {
      return response.writeHead(401, { "content-type": "application/json" }).end('{"error":{"message":"Incorrect API key provided"}}');
    }
    if (request.method === "GET" && request.url === "/v1/models") {
      const data = [{ id: "text-only", architecture: { input_modalities: ["text"] } },
        { id: "see-all", name: "全能", architecture: { input_modalities: ["text", "image"] } }, ...extraModels];
      return response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify({ object: "list", data }));
    }
    if (request.method !== "POST" || request.url !== "/v1/responses") return response.writeHead(404).end();
    const body = JSON.parse(raw);
    if (body.tools?.some(t => t.name === "grimaud_probe")) {
      const called = body.input.some(t => t.type === "function_call_output");
      return stream(response, [called ? say("OK") : tool("grimaud_probe")], called ? "confirmed" : "probe");
    }
    requests.push(body);
    try {
      const step = script.shift();
      if (!step) throw Error("模型收到了计划外的请求");
      const blocks = typeof step === "function" ? await step(body) : step;
      await stream(response, blocks, "resp_" + requests.length);
    } catch (error) {
      failure ??= error;
      if (!response.headersSent) await stream(response, [say("测试断言失败")], "failed");
      else response.end();
    }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`, requests,
    get requestCount() { return requestCount; },
    play: (steps) => { script = [...steps]; },
    check: () => { if (failure) { const error = failure; failure = null; throw error; } },
    close: () => { server.close(); server.closeAllConnections(); },
  };
}

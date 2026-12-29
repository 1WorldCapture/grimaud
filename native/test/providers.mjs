// Exercise the bundled Codex binary against four local wire formats and one shared host.
import { stream, say, tool } from "./responses.mjs";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, startSite, until } from "./lib.mjs";

const data = await mkdtemp(join(tmpdir(), "grimaud-providers-"));
const site = await startSite();
const seen = [];
const protocols = ["responses", "chat", "messages", "gemini"];
let skipTool = false;
let requests = 0;
const server = createServer(async (req, res) => {
  requests++;
  const key = req.headers["x-api-key"] ?? req.headers["x-goog-api-key"] ?? req.headers.authorization?.slice(7);
  const api = protocols.find((p) => key === "private-" + p);
  if (!api) return res.writeHead(401).end();
  if (req.url === "/v1/models") {
    return res.end(JSON.stringify({ data: [{ id: "shared", supported_reasoning_efforts: ["low", "high"] }] }));
  }
  const path = {
    responses: "responses",
    chat: "chat/completions",
    messages: "messages",
    gemini: "models/shared:streamGenerateContent?alt=sse",
  }[api];
  if (req.url !== "/v1/" + path) return res.writeHead(400).end();
  let raw = "";
  for await (const chunk of req) raw += chunk;
  const body = JSON.parse(raw);
  const probe = raw.includes("grimaud_probe");
  const hasResult =
    raw.includes("function_call_output") ||
    raw.includes("functionResponse") ||
    raw.includes("tool_result") ||
    raw.includes('"role":"tool"');
  const call = !skipTool && !hasResult && (probe || api !== "responses");
  if (!probe) seen.push({ api, body, raw, hasResult });
  const text = probe ? "OK" : api + " 成功";
  const name = probe ? "grimaud_probe" : "memory_list";
  if (api === "responses") return stream(res, [call ? tool(name) : say(text)], call ? "probe" : "final");
  res.writeHead(200, { "Content-Type": "text/event-stream" });
  const event = (value) => res.write("data: " + JSON.stringify(value) + "\r\n\r\n");

  if (api === "chat") {
    if (call) {
      event({
        choices: [
          {
            delta: {
              reasoning_content: "transient-reason",
              tool_calls: [{ index: 0, id: "call_chat", function: { name, arguments: "{" } }],
            },
          },
        ],
      });
      event({ choices: [{ delta: { tool_calls: [{ index: 0, function: { arguments: "}" } }] } }] });
    } else event({ choices: [{ delta: { content: text } }] });
    event({ choices: [{ delta: {}, finish_reason: call ? "tool_calls" : "stop" }] });
    res.write("data: [DONE]\n\n");
  } else if (api === "messages") {
    if (call) {
      event({ type: "content_block_start", index: 0, content_block: { type: "tool_use", id: "toolu_1", name, input: {} } });
      event({ type: "content_block_delta", index: 0, delta: { type: "input_json_delta", partial_json: "{}" } });
    } else event({ type: "content_block_delta", index: 0, delta: { type: "text_delta", text } });
    event({ type: "message_stop" });
  } else if (api === "gemini") {
    const part = call ? { functionCall: { name, args: {} }, thoughtSignature: "opaque-signature" } : { text };
    event({ candidates: [{ content: { parts: [part], role: "model" }, finishReason: "STOP" }] });
  }
  res.end();
});
await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
const base = "http://127.0.0.1:" + server.address().port + "/v1";
const app = await openApp(resolve(process.argv[2]), { data, background: true });
const send = app.send;
const status = () => send("status");
const settled = () =>
  until(
    async () => {
      const { settings } = await status();
      return !settings?.busy && { settings };
    },
    "连接完成",
    65000,
  );
async function talk(api, prompt) {
  await send("say " + prompt);
  const s = await until(
    async () => {
      const s = await status();
      return !s.running && s;
    },
    "助手完成",
    30000,
  );
  assert.equal(s.transcript.at(-1).text, api + " 成功", JSON.stringify(s.transcript.slice(-2)));
  assert.equal(seen.at(-1).api, api);
  if (api !== "responses") assert.match(JSON.stringify(seen.at(-1).body.tools), /memory_list/);
}
try {
  for (const api of protocols) {
    await send("settings");
    await send("provider " + api + " " + api);
    await send("connect " + base + " private-" + api);
    assert.equal((await settled()).settings.models, 1);
    await send("choose shared");
    if (api === "responses") {
      skipTool = true;
      await send("probe");
      assert.match((await settled()).settings.error, /工具/);
      await assert.rejects(readFile(join(data, "model.json")), { code: "ENOENT" });
      skipTool = false;
      console.log("✓ 模型未调用工具时提示测试失败，保留草稿且不写入连接");
    } else {
      const before = await readFile(join(data, "model.json"), "utf8");
      const count = requests;
      await send("probe");
      const { settings } = await settled();
      assert.ok(settings?.tested, settings?.error);
      assert.ok(requests > count);
      assert.equal(await readFile(join(data, "model.json"), "utf8"), before);
    }
    const count = requests;
    await send("save");
    const result = await settled();
    assert.equal(result.settings, null, "保存 " + api + " 失败 " + result.settings?.error);
    assert.equal(requests, count, "保存不应发出任何请求");
    console.log("✓ " + api + " 测试与保存独立，保存不访问服务商");
  }
  const file = await readFile(join(data, "model.json"), "utf8");
  assert.ok(!file.includes("private-"));
  const saved = JSON.parse(file);
  assert.equal(saved.providers.length, 4);
  assert.equal(saved.providers[0].models[0].tools, null, "未通过测试不能标记为支持工具");
  assert.ok(saved.providers.slice(1).every((p) => p.models[0].tools));
  assert.ok(saved.providers.every((p) => p.models[0].enabled));
  assert.equal(new Set(saved.providers.map((p) => p.credential)).size, 4);
  await send("settings");
  await send("route home 0 shared high");
  await send("route default 1 shared low");
  await send("key escape");
  await talk("responses", "仅限主对话");
  assert.equal(seen.at(-1).body.reasoning.effort, "high");
  await send("add 表单=" + site.base + "/form");
  const id = (await status()).apps[0].id;
  await talk("chat", "仅限账号甲");
  assert.equal(seen.at(-1).body.reasoning_effort, "low");
  assert.ok(seen.at(-1).hasResult && seen.at(-1).raw.includes("transient-reason"));
  for (const index of [2, 3]) {
    await send("settings");
    await send("route " + id + " " + index + " shared high");
    await send("key escape");
    await talk(protocols[index], "使用工具");
    const last = seen.at(-1);
    assert.ok(last.hasResult);
    assert.doesNotMatch(last.raw, /仅限账号甲|仅限主对话|transient-reason/);
    if (index === 2) assert.equal(last.body.output_config.effort, "high");
    else {
      assert.match(last.raw, /opaque-signature/);
      assert.equal(last.body.generationConfig.thinkingConfig.thinkingLevel, "HIGH");
    }
  }
  await send("settings");
  await send("route " + id);
  await send("key escape");
  await talk("chat", "恢复继承");
  console.log("✓ 同地址独立密钥、主对话和应用分配、推理强度、工具往返、签名回传及跨账号历史隔离");
} finally {
  await app.quit();
  server.close();
  server.closeAllConnections();
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}

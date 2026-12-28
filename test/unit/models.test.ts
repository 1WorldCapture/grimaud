import { expect, it, vi } from "vitest";

vi.mock("electron", () => ({ safeStorage: {} }));
const { connect, Models, parseBaseUrl, parseModelList } = await import("../../src/main/models");

const reply = (routes: Record<string, unknown>) =>
  vi.fn(async (url: string, _init: RequestInit) => (url in routes ? Response.json(routes[url]) : new Response("", { status: 404 })));

it("base URL 只收 https，本机和局域网可以用 http", () => {
  expect(parseBaseUrl(" https://api.example.com/v1/chat/completions ").href).toBe("https://api.example.com/v1");
  expect(parseBaseUrl("http://localhost:11434/v1/").href).toBe("http://localhost:11434/v1");
  expect(parseBaseUrl("http://192.168.1.5:8000").hostname).toBe("192.168.1.5");
  for (const bad of ["http://api.example.com/v1", "http://10.evil.com", "http://127.0.0.1.evil.com", "https://a:b@example.com", "file:///etc", "乱写"]) {
    expect(() => parseBaseUrl(bad)).toThrow();
  }
});

it("没写 /v1 也能连上 OpenAI 格式的服务", async () => {
  const request = reply({ "https://api.example.com/v1/models": { data: [{ id: "b" }, { id: "a", context_length: 1000, architecture: { input_modalities: ["text", "image"] } }] } });
  const found = await connect("https://api.example.com", "k", request);
  expect(found).toMatchObject({ baseUrl: "https://api.example.com/v1", api: "openai-completions" });
  expect(found.models.map((model) => model.id)).toEqual(["a", "b"]);
  expect(found.models[0]).toMatchObject({ vision: true, contextWindow: 1000 });
  expect(request.mock.calls[0]![1]).toMatchObject({ headers: { authorization: "Bearer k" }, redirect: "error" });
});

it("认出 Anthropic 格式的服务", async () => {
  const request = reply({ "https://api.anthropic.com/v1/models?limit=1000": { data: [{ id: "claude-x", display_name: "Claude X", max_input_tokens: 5 }] } });
  const found = await connect("https://api.anthropic.com/v1", "k", request);
  expect(found).toMatchObject({ baseUrl: "https://api.anthropic.com", api: "anthropic-messages", models: [{ name: "Claude X", contextWindow: 5 }] });
  expect(request).toHaveBeenCalledTimes(1);
});

it("区分密钥不对、连不上和不是模型服务", async () => {
  await expect(connect("https://a.com", "k", async () => new Response("", { status: 401 }))).rejects.toThrow("API key 不对");
  await expect(connect("https://a.com", "k", async () => Promise.reject(new Error("断网")))).rejects.toThrow("断网");
  await expect(connect("https://a.com", "k", async () => new Response("<html>"))).rejects.toThrow("没有拉到");
  expect(parseModelList({ data: [null, { id: 3 }, "x"] })).toEqual([]);
});

const saved = (baseUrl: string, api: "openai-completions" | "anthropic-messages", id: string) => ({ baseUrl, api, model: { id, name: id }, vision: false, maxTokensField: "max_tokens" as const });
const storeWith = (model: ReturnType<typeof saved>, key = "k") => ({ model: () => model, apiKey: () => key, setModel: vi.fn() }) as never;

it("Pi 认识的服务用它自己的配置，不认识的按通用接口", async () => {
  const official = await new Models(storeWith(saved("https://api.anthropic.com", "anthropic-messages", "claude-opus-5-6"))).open();
  expect(official.model).toMatchObject({ provider: "anthropic", reasoning: true, input: ["text"] });
  const gateway = await new Models(storeWith(saved("https://gw.example.com/v1", "openai-completions", "claude-opus-5-6"))).open();
  expect(gateway.model).toMatchObject({ provider: "grimaud", baseUrl: "https://gw.example.com/v1", contextWindow: 1_000_000 });
  // 密钥以 ! 开头时不能被 Pi 当成命令执行
  const odd = await new Models(storeWith(saved("https://gw.example.com/v1", "openai-completions", "m"), "!echo hi")).open();
  expect((await odd.runtime.getAuth(odd.model))?.auth.apiKey).toBe("!echo hi");
});

it("换了服务就不再沿用旧密钥", async () => {
  const sent: string[] = [];
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    sent.push(JSON.stringify(init.headers));
    return Response.json({ data: [{ id: "m" }] });
  });
  const models = new Models(storeWith(saved("https://old.example.com/v1", "openai-completions", "m"), "旧密钥"));
  await models.list({ baseUrl: "https://old.example.com/v1" });
  await models.list({ baseUrl: "https://new.example.com/v1" });
  vi.unstubAllGlobals();
  expect(sent[0]).toContain("旧密钥");
  expect(sent[1]).not.toContain("旧密钥");
});

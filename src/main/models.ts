import { InMemoryCredentialStore, type Api, type Model } from "@earendil-works/pi-ai";
import { ModelRuntime } from "@earendil-works/pi-coding-agent";
import type { ListedModel, ModelApi, ModelConnection, ModelSettings, ModelSettingsInput } from "../shared/types";
import type { Store } from "./store";

const PROVIDER = "grimaud";

type Fetch = (url: string, init: RequestInit) => Promise<Response>;

/** 只有本机和局域网可以用 http，否则密钥会明文经过网络。 */
export function parseBaseUrl(input: string): URL {
  const text = input.trim();
  if (!URL.canParse(text)) throw new Error("base URL 不是有效的网址，例如 https://api.openai.com/v1");
  const url = new URL(text);
  const { hostname } = url;
  const local =
    hostname === "localhost" || hostname === "[::1]" || hostname.endsWith(".local") || /^(127|10)\.\d+\.\d+\.\d+$|^192\.168\.\d+\.\d+$|^172\.(1[6-9]|2\d|3[01])\.\d+\.\d+$/.test(hostname);
  if (url.protocol !== "https:" && !(url.protocol === "http:" && local)) throw new Error("base URL 要用 https（本机和局域网的服务可以用 http）");
  if (url.username || url.password) throw new Error("请把密钥填在 API key 里，不要放进网址");
  url.search = "";
  url.hash = "";
  // 有人会把完整的接口地址贴进来
  url.pathname = url.pathname.replace(/\/+$/, "").replace(/\/(chat\/completions|models|messages|responses)$/, "");
  return url;
}

const trim = (url: URL | string) => String(url).replace(/\/+$/, "");
/** 有没有写 /v1 都算同一个地址 */
const bare = (url: string) => trim(url).replace(/\/v1$/, "");

/** 先按 OpenAI 的格式拉模型列表，不行再按 Anthropic 的格式。哪个通了就用哪种接口。 */
export async function connect(baseUrl: string, key: string, request: Fetch = fetch): Promise<ModelConnection> {
  const base = trim(parseBaseUrl(baseUrl));
  const root = base.replace(/\/v1$/, "");
  const openai = /\/v\d+\w*$/.test(base) ? [base] : [`${base}/v1`, base];
  const attempts: { api: ModelApi; base: string; url: string; headers: Record<string, string> }[] = [
    ...openai.map((prefix) => ({
      api: "openai-completions" as const,
      base: prefix,
      url: `${prefix}/models`,
      headers: key ? { authorization: `Bearer ${key}` } : ({} as Record<string, string>),
    })),
    { api: "anthropic-messages", base: root, url: `${root}/v1/models?limit=1000`, headers: { "x-api-key": key, "anthropic-version": "2023-06-01" } },
  ];
  if (/anthropic/i.test(base)) attempts.reverse();

  let rejected = false;
  let reached = false;
  let cause = "";
  for (const attempt of attempts) {
    try {
      const response = await request(attempt.url, { headers: attempt.headers, redirect: "error", signal: AbortSignal.timeout(20_000) });
      reached = true;
      if (response.status === 401 || response.status === 403) rejected = true;
      if (!response.ok) continue;
      const models = parseModelList(await response.json());
      if (models.length > 0) return { baseUrl: attempt.base, api: attempt.api, models };
    } catch (error) {
      cause = error instanceof Error ? error.message : String(error);
    }
  }
  if (rejected) throw new Error("连上了，但 API key 不对或没有权限");
  if (!reached) throw new Error(`连不上这个 base URL${cause ? `（${cause}）` : ""}`);
  throw new Error("连上了，但没有拉到模型列表。请检查 base URL，多数服务以 /v1 结尾");
}

type Json = Record<string, unknown>;
const positive = (...values: unknown[]) => values.find((value): value is number => typeof value === "number" && value > 0);

/** 各家的列表都有 data[].id，其余信息有就用。 */
export function parseModelList(body: unknown): ListedModel[] {
  const data = Array.isArray(body) ? body : (body as Json | null)?.["data"];
  if (!Array.isArray(data)) return [];
  const models = (data as Json[]).flatMap((item): ListedModel[] => {
    const id = item?.["id"];
    if (typeof id !== "string" || !id) return [];
    const modalities = (item["architecture"] as Json | undefined)?.["input_modalities"];
    const image = ((item["capabilities"] as Json | undefined)?.["image_input"] as Json | undefined)?.["supported"];
    const name = item["display_name"] ?? item["name"];
    return [
      {
        id,
        name: typeof name === "string" && name ? name : id,
        vision: Array.isArray(modalities) ? modalities.includes("image") : typeof image === "boolean" ? image : undefined,
        contextWindow: positive(item["context_length"], item["max_input_tokens"], item["context_window"], item["max_model_len"]),
        maxTokens: positive(item["max_tokens"], item["max_output_tokens"], (item["top_provider"] as Json | undefined)?.["max_completion_tokens"]),
      },
    ];
  });
  return [...new Map(models.map((model) => [model.id, model])).values()].sort((a, b) => a.id.localeCompare(b.id));
}

const lastPart = (id: string) => id.split("/").at(-1)?.toLowerCase().replace(/:.*$/, "") ?? id;

/** 全局默认模型：连接、保存，并准备好给 Pi 用的模型。 */
export class Models {
  constructor(private readonly store: Store) {}

  settings(): ModelSettings | null {
    const saved = this.store.model();
    return saved && { baseUrl: saved.baseUrl, modelId: saved.model.id, name: saved.model.name, vision: saved.vision, hasKey: Boolean(this.store.apiKey()) };
  }

  /** 没重新填密钥时沿用已存的，但只发给原来的服务，换了地址就要重填。 */
  private key(baseUrl: string, typed: string | undefined): string {
    if (typed?.trim()) return typed.trim();
    const saved = this.store.model();
    return saved && new URL(saved.baseUrl).origin === parseBaseUrl(baseUrl).origin ? (this.store.apiKey() ?? "") : "";
  }

  async list(input: { baseUrl: string; key?: string }): Promise<ModelConnection> {
    const connection = await connect(input.baseUrl, this.key(input.baseUrl, input.key));
    const runtime = await this.runtime();
    return { ...connection, models: connection.models.map((model) => ({ ...model, vision: model.vision ?? known(runtime, model.id)?.input.includes("image") })) };
  }

  /** 先真的发一句话试试，能用才保存。有些服务不带密钥也能拉列表，只看列表不够。 */
  async save(input: ModelSettingsInput): Promise<void> {
    parseBaseUrl(input.baseUrl);
    const key = this.key(input.baseUrl, input.key);
    let failure = "";
    for (const maxTokensField of ["max_tokens", "max_completion_tokens"] as const) {
      const saved = { baseUrl: input.baseUrl, api: input.api, model: input.model, vision: input.vision, maxTokensField };
      const { runtime, model } = await this.prepare(saved, key);
      const reply = await runtime.completeSimple(
        model,
        { messages: [{ role: "user", content: "回复 OK", timestamp: Date.now() }] },
        { maxTokens: 64, signal: AbortSignal.timeout(60_000) },
      );
      if (reply.stopReason !== "error" && reply.stopReason !== "aborted") {
        this.store.setModel(saved, key);
        return;
      }
      failure = reply.errorMessage ?? "没有回复";
      if (!/max_(completion_)?tokens/.test(failure)) break;
    }
    throw new Error(`这个模型试用失败：${failure.slice(0, 300)}`);
  }

  async open(): Promise<{ runtime: ModelRuntime; model: Model<Api>; vision: boolean }> {
    const saved = this.store.model();
    if (!saved) throw new Error("还没有设置模型，请点左下角的设置");
    return { ...(await this.prepare(saved, this.store.apiKey() ?? "")), vision: saved.vision };
  }

  private runtime(): Promise<ModelRuntime> {
    // 只用内存里的密钥，不读也不改用户自己装的 Pi 的配置；也不联网更新目录
    return ModelRuntime.create({ credentials: new InMemoryCredentialStore(), modelsPath: null, refreshOnCreate: false });
  }

  private async prepare(saved: SavedModel, key: string): Promise<{ runtime: ModelRuntime; model: Model<Api> }> {
    const runtime = await this.runtime();
    const { id, name, contextWindow, maxTokens } = saved.model;
    const input: ("text" | "image")[] = saved.vision ? ["text", "image"] : ["text"];

    // Pi 认识的服务直接用它的配置，思考、缓存这些细节都已调好
    const exact = runtime.getModels().find((model) => model.id === id && bare(model.baseUrl) === bare(saved.baseUrl));
    if (exact) {
      await runtime.setRuntimeApiKey(exact.provider, key || "none");
      return { runtime, model: { ...exact, input } };
    }

    const similar = known(runtime, id, saved.api);
    const anthropic = saved.api === "anthropic-messages" && similar?.api === "anthropic-messages" ? similar : undefined;
    runtime.registerProvider(PROVIDER, {
      baseUrl: saved.baseUrl,
      api: saved.api,
      apiKey: "none",
      models: [
        {
          type: "chat",
          id,
          name,
          input,
          reasoning: anthropic?.reasoning ?? false,
          ...(anthropic?.thinkingLevelMap ? { thinkingLevelMap: anthropic.thinkingLevelMap } : {}),
          compat: anthropic ? anthropic.compat : saved.api === "openai-completions" ? { supportsStore: false, maxTokensField: saved.maxTokensField } : undefined,
          cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
          contextWindow: contextWindow ?? similar?.contextWindow ?? 128_000,
          maxTokens: Math.min(maxTokens ?? similar?.maxTokens ?? 8192, 32_000),
        },
      ],
    });
    if (key) await runtime.setRuntimeApiKey(PROVIDER, key);
    const model = runtime.getModel(PROVIDER, id);
    if (!model) throw new Error(`用不了这个模型：${id}`);
    return { runtime, model };
  }
}

export interface SavedModel {
  baseUrl: string;
  api: ModelApi;
  model: ListedModel;
  vision: boolean;
  maxTokensField: "max_tokens" | "max_completion_tokens";
}

/** 在 Pi 自带的目录里找同名模型，用来补上能不能看图、上下文多长 */
function known(runtime: ModelRuntime, id: string, api?: ModelApi): Model<Api> | undefined {
  const same = runtime.getModels().filter((model) => lastPart(model.id) === lastPart(id));
  return same.find((model) => model.api === api) ?? same[0];
}

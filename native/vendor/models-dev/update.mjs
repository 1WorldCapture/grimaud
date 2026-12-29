// Regenerate the offline subset. Only metadata is trusted, never endpoints or credentials.
import { readFile, writeFile } from "node:fs/promises";
const response = process.argv[2] ? null : await fetch("https://models.dev/api.json");
if (response && !response.ok) throw Error(response.statusText);
const data = response ? await response.json() : JSON.parse(await readFile(process.argv[2], "utf8"));
const providers = [
  "openai",
  "google",
  "anthropic",
  "deepseek",
  "kimi-code-plan-cn",
  "kimi-code-plan-global",
  "moonshotai-cn",
  "moonshotai",
  "zhipuai",
  "zai",
  "zhipuai-coding-plan",
  "zai-coding-plan",
  "minimax-cn",
  "minimax",
  "openrouter",
];
const catalog = {};
for (const provider of providers) {
  const models = Object.values(data[provider].models).filter(
    (m) => m.modalities?.output?.includes("text") && m.status !== "deprecated",
  );
  if (!models.length) throw Error(provider);
  catalog[provider] = models
    .map((m) => ({
      id: m.id,
      name: m.name,
      vision: m.modalities?.input?.includes("image"),
      tools: m.tool_call,
      contextWindow: m.limit?.context,
      maxTokens: m.limit?.output,
      efforts:
        m.reasoning_options?.find((o) => o.type === "effort")?.values ??
        (["zhipuai", "zai"].includes(provider) && m.reasoning_options?.some((o) => o.type === "toggle")
          ? ["disabled", "enabled"]
          : undefined),
    }))
    .sort((a, b) => a.id.localeCompare(b.id, "en"));
}
await writeFile(
  new URL("./models.json", import.meta.url),
  JSON.stringify(catalog).replaceAll('},{"id":', '},\n{"id":') + "\n",
);

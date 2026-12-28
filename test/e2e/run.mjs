import { mkdir } from "node:fs/promises";

const suites = { web: "./web.mjs", desktop: "./desktop.mjs" };
const chosen = process.argv.slice(2);
const shots = process.env.SHOTS;
if (shots) await mkdir(shots, { recursive: true });

for (const name of chosen.length ? chosen : process.platform === "darwin" ? ["web", "desktop"] : ["web"]) {
  const { run } = await import(suites[name]);
  await run(shots);
}
process.exit(0);

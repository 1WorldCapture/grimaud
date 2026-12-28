import { mkdir } from "node:fs/promises";

const suites = { web: "./web.mjs", desktop: "./desktop.mjs", real: "./real.mjs", repack: "./repack.mjs" };
const chosen = process.argv.slice(2);
const shots = process.env.SHOTS;
if (shots) await mkdir(shots, { recursive: true });

for (const name of chosen.length ? chosen : ["web"]) {
  const { run } = await import(suites[name]);
  await run(shots);
}
process.exit(0);

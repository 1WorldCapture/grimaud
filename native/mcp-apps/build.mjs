import { build } from "esbuild";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";

const out = process.argv[2] ?? "../target/mcp-apps";
await mkdir(out, { recursive: true });
async function bundle(entry) {
  const result = await build({
    entryPoints: [entry], bundle: true, minify: true, platform: "browser",
    target: "chrome135", write: false, legalComments: "inline",
  });
  return result.outputFiles[0].text;
}

const html = await readFile("dashboard.html", "utf8");
const script = await bundle("dashboard.js");
await writeFile(join(out, "dashboard.html"), html.replace("<!-- app -->", () => `<script>${script}</script>`));
await writeFile(join(out, "host.js"), await bundle("host.js"));

import electronPath from "electron";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { _electron } from "playwright-core";

const root = join(import.meta.dirname, "../..");

export async function launch(claudeUrl, dataDir) {
  const data = dataDir ?? (await mkdtemp(join(tmpdir(), "grimaud-e2e-")));
  const app = await _electron.launch({
    timeout: 30_000,
    executablePath: electronPath,
    args: [...(process.platform === "linux" ? ["--no-sandbox"] : []), root],
    env: { ...process.env, GRIMAUD_DATA_DIR: data, ANTHROPIC_BASE_URL: claudeUrl, ANTHROPIC_API_KEY: "test-key" },
  });
  app.process().stderr.on("data", (chunk) => process.env.VERBOSE && process.stderr.write(chunk));
  const ui = await app.firstWindow();
  ui.setDefaultTimeout(15_000);
  ui.on("pageerror", (error) => console.error("界面报错：", error));
  await ui.locator(".shell").waitFor();
  return { app, ui, data };
}

/** 在内嵌网页里执行一段代码 */
export function inPage(app, urlPart, code) {
  return app.evaluate(
    ({ webContents }, [part, source]) => {
      const page = webContents.getAllWebContents().find((contents) => contents.getURL().includes(part));
      if (!page) throw new Error(`没有打开 ${part}：${webContents.getAllWebContents().map((contents) => contents.getURL())}`);
      return page.executeJavaScript(source);
    },
    [urlPart, code],
  );
}

export async function until(check, what, timeout = 15_000) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    try {
      last = await check();
      if (last) return last;
    } catch (error) {
      last = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  throw new Error(`等不到：${what}（最后：${last}）`);
}

export async function send(ui, text) {
  await ui.locator(".composer textarea").fill(text);
  await ui.getByRole("button", { name: "发送" }).click();
}

export const idle = (ui) => ui.getByRole("button", { name: "发送" }).waitFor({ timeout: 60_000 });

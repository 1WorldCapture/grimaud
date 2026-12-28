import electronPath from "electron";
import { execFileSync } from "node:child_process";
import { mkdtemp } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { _electron, chromium } from "playwright-core";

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

async function freePort() {
  const server = createServer();
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address();
  await new Promise((resolve) => server.close(resolve));
  return port;
}

/**
 * 用系统的 open 启动打包好的 Grimaud.app。这样 macOS 把辅助功能和屏幕录制权限算在 Grimaud 名下，
 * 而不是启动测试的终端。只能操作界面，不能在主进程里执行代码。
 */
export async function launchBundle(claudeUrl) {
  const data = await mkdtemp(join(tmpdir(), "grimaud-e2e-"));
  const port = await freePort();
  const env = { GRIMAUD_DATA_DIR: data, ANTHROPIC_BASE_URL: claudeUrl, ANTHROPIC_API_KEY: "test-key" };
  const bundle = process.env.GRIMAUD_APP ?? join(root, `dist/mac${process.arch === "arm64" ? "-arm64" : ""}/Grimaud.app`);
  execFileSync("/usr/bin/open", [
    "-n",
    ...Object.entries(env).flatMap(([key, value]) => ["--env", `${key}=${value}`]),
    "-a",
    bundle,
    "--args",
    `--remote-debugging-port=${port}`,
  ]);
  const browser = await until(() => chromium.connectOverCDP(`http://127.0.0.1:${port}`), "Grimaud.app 启动", 30_000);
  const ui = await until(() => browser.contexts().flatMap((context) => context.pages()).find((page) => page.url().endsWith("/index.html")), "Grimaud 窗口");
  ui.setDefaultTimeout(15_000);
  await ui.locator(".shell").waitFor();
  // 关掉唯一的窗口，应用就会退出
  return { ui, close: () => ui.evaluate(() => window.close()).catch(() => {}) };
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

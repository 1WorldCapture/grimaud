import electronPath from "electron";
import { execFileSync } from "node:child_process";
import { mkdtemp, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { _electron, chromium } from "playwright-core";

const root = join(import.meta.dirname, "../..");

export async function launch(dataDir) {
  const data = dataDir ?? (await mkdtemp(join(tmpdir(), "grimaud-e2e-")));
  const app = await _electron.launch({
    timeout: 30_000,
    executablePath: electronPath,
    args: [...(process.platform === "linux" ? ["--no-sandbox", "--password-store=basic"] : []), root],
    env: { ...process.env, GRIMAUD_DATA_DIR: data },
  });
  app.process().stderr.on("data", (chunk) => process.env.VERBOSE && process.stderr.write(chunk));
  // 测试机没有钥匙串服务，允许用简单加密，好走完真实的保存流程
  if (process.platform === "linux") await app.evaluate(({ safeStorage }) => safeStorage.setUsePlainTextEncryption(true));
  // 地址栏也是一个页面，要按地址认出主界面
  const ui = await until(() => app.windows().find((page) => page.url().endsWith("/index.html")), "Grimaud 窗口");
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
export async function launchBundle(modelUrl) {
  const data = await mkdtemp(join(tmpdir(), "grimaud-e2e-"));
  // 直接写好模型设置，密钥走环境变量，不碰用户的钥匙串
  const model = { baseUrl: `${modelUrl}/v1`, api: "openai-completions", model: { id: "see-all", name: "全能" }, vision: true, maxTokensField: "max_tokens" };
  await writeFile(join(data, "model.json"), JSON.stringify(model));
  return openBundle({ GRIMAUD_DATA_DIR: data, GRIMAUD_API_KEY: "test-key" });
}

const defaultBundle = () => process.env.GRIMAUD_APP ?? join(root, `dist/mac${process.arch === "arm64" ? "-arm64" : ""}/Grimaud.app`);

export async function openBundle(env, bundle = defaultBundle()) {
  const port = await freePort();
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
  // 关掉唯一的窗口，应用就会退出。等它真的退出，免得它又往数据目录里写东西
  const close = async () => {
    const gone = new Promise((resolve) => browser.once("disconnected", resolve));
    await ui.evaluate(() => window.close()).catch(() => {});
    await Promise.race([gone, new Promise((resolve) => setTimeout(resolve, 10_000))]);
    await new Promise((resolve) => setTimeout(resolve, 1000));
  };
  /** 应用里打开的内嵌网页 */
  const embedded = (urlPart) =>
    until(() => browser.contexts().flatMap((context) => context.pages()).find((page) => page.url().includes(urlPart)), `内嵌网页 ${urlPart}`);
  return { ui, embedded, close };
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

export const idle = (ui, timeout = 60_000) => ui.getByRole("button", { name: "发送" }).waitFor({ timeout });

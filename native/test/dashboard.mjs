// Run against a packaged native build with an isolated profile and no model.
import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, startSite, until } from "./lib.mjs";

const bundle = resolve(process.argv[2]);
const data = await mkdtemp(join(tmpdir(), "grimaud-dashboard-"));
const site = await startSite();
let app;
const read = () => app.send("dashboard");
const status = () => app.send("status");
const names = async () => (await read()).names;
const waitCount = count => until(async () => (await read())?.count === String(count), "首页应用数 " + count);
const click = async selector => {
  const [x, y] = (await read()).centers[selector];
  await app.send(`click ${(await status()).panelLeft + x} ${y}`);
};

try {
  app = await openApp(bundle, { data, background: true });
  await waitCount(0);
  const empty = await read();
  assert.equal(empty.empty, true);
  assert.equal(empty.origin, "null");
  assert.ok(empty.parentBlocked && empty.cookiesBlocked);
  assert.equal((await status()).selected, null);
  console.log("✓ 无需配置模型即可加载首页，沙箱无法读取宿主文档或 Cookie");
  await app.quit();
  app = null;

  const name = "项目 <b>进展</b>";
  await writeFile(join(data, "apps.json"), JSON.stringify([
    { id: "mac", kind: "desktop", name: "文本编辑", bundleId: "local.test.mockeditor" },
    { id: "project", kind: "web", name, url: site.base + "/home?private=test", allowedHosts: ["extra.invalid"] },
  ]));
  app = await openApp(bundle, { data, background: true });
  await waitCount(2);
  assert.deepEqual(await names(), ["文本编辑", name]);
  assert.doesNotMatch((await read()).text, /private|extra.invalid|mockeditor/);
  await click('[data-kind="desktop"]');
  await until(async () => (await names()).length === 1, "筛选 Mac 软件");
  assert.deepEqual(await names(), ["文本编辑"]);
  await click("#search");
  await app.send("type 127");
  await until(async () => (await names()).length === 0, "在类型筛选内搜索");
  await app.send("key escape");
  await until(async () => (await names()).join() === "文本编辑", "先清空搜索");
  await app.send("key escape");
  await until(async () => (await names()).length === 2, "再还原全部类型");
  console.log("✓ 首页 Esc 依次清除搜索和应用类型筛选");
  await click("#search");
  await app.send("type 127");
  await until(async () => (await names()).join() === name, "按域名搜索");
  const before = (await read()).renders;
  await click("#refresh");
  await until(async () => (await read()).renders > before, "界面调用 list_apps");
  assert.deepEqual(await names(), [name]);
  assert.deepEqual((await status()).transcript, []);
  console.log("✓ 网页与桌面软件、搜索、筛选、转义和界面直接刷新");
  await click(".card");
  await until(async () => (await status()).selected === name, "切换到正确的应用");
  await until(async () => (await app.send("eval document.title")) === "测试页", "网页加载");
  assert.equal(await app.send("eval typeof window.mcpHost"), "undefined");
  await app.send("remove");
  await app.send("home");
  await waitCount(1);
  await click("#reset");
  await until(async () => (await names()).join() === "文本编辑", "移除后仅保留桌面软件");
  await app.send(`add 第二个网页=${site.base}/login`);
  await app.send("home");
  await waitCount(2);
  assert.deepEqual(await names(), ["文本编辑", "第二个网页"]);
  assert.deepEqual((await status()).transcript, []);
  console.log("✓ 卡片按 ID 打开，切换后隔离，增删后列表同步，全程未调用模型");
} finally {
  await app?.quit();
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}

// Exercise the packaged browser against a local site with a controllable load.
import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, probe, sleep, until } from "./lib.mjs";

const bundle = resolve(process.argv[2]);
const data = await mkdtemp(join(tmpdir(), "grimaud-session-"));
const hits = [];
let pause = false, pending;
const server = createServer((req, res) => {
  hits.push(req.url);
  if (req.url === "/hold" && pause) {
    pending = res;
    return;
  }
  if (req.url === "/hold" || req.url.endsWith(".ico")) return res.writeHead(204).end();
  res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" });
  res.end(`<!doctype html><style>body{background:#b7e4cf}button{width:480px;height:400px}</style>
    <button onclick="clicks++">Document</button><script>var clicks = 0, initialWidth = innerWidth;</script>
    <img hidden src="/hold">`);
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
const base = `http://127.0.0.1:${server.address().port}`;
const last = "/doc/42?tab=notes";
const launch = () => openApp(bundle, { data, background: true });
let app;
const status = () => app.send("status");
const evaluate = code => app.send(`eval ${code}`);
const loaded = path => until(async () => {
  const state = await status();
  return !state.preview && !state.loading && state.url === base + path && await evaluate("document.readyState === 'complete' && typeof clicks === 'number'");
}, `打开 ${path}`);
try {
  app = await launch();
  await app.send(`add 文档=${base}/start`);
  await loaded("/start");
  const { apps: [{ id }], panelLeft } = await status();
  const dir = join(data, "apps", id);
  const record = async () => JSON.parse(await readFile(join(dir, "web-session.json"), "utf8"));
  const image = join(dir, "web-preview.jpg");
  await evaluate(`(history.pushState({}, '', '${last}'), true)`);
  await until(async () => (await record()).url === base + last, "记住单页应用的新地址");
  await until(() => existsSync(image), "保存页面快照");
  assert.equal((await stat(image)).mode & 0o077, 0);
  assert.equal((await readFile(image)).readUInt16BE(0), 0xffd8);
  await evaluate("clicks = 42");
  await app.send("home");
  await app.send("select 0");
  assert.equal(await evaluate("clicks"), 42);
  assert.equal(hits.filter(path => path === "/start").length, 1);
  console.log("✓ 切换应用不刷新，单页路由和本地快照已保存");
  await app.quit();
  pause = true;
  hits.length = 0;
  app = await launch();
  await until(() => hits.includes(last) && pending, "主对话后台恢复文档");
  assert.equal((await status()).selected, null);
  await app.send("select 0");
  await until(async () => (await status()).preview, "快照覆盖未加载完的网页");
  await sleep(300);
  assert.equal(await evaluate("initialWidth === innerWidth"), true);
  await app.send(`click ${panelLeft + 120} 180`);
  await sleep(150);
  assert.equal(await evaluate("clicks"), 0);
  assert.equal((await status()).preview, true);
  assert.equal(hits.filter(path => path === last).length, 1);
  pause = false;
  pending.writeHead(204).end();
  await loaded(last);
  await app.send(`click ${panelLeft + 120} 180`);
  await until(async () => await evaluate("clicks") === 1, "页面可以点击");
  console.log("✓ 后台只加载一次，快照阻止点击，加载完成后可以操作");
  const previous = await readFile(image);
  await evaluate("(document.body.style.background = 'navy', true)");
  await sleep(200);
  await app.quit();
  assert.ok(!(await readFile(image)).equals(previous), "退出前更新最后一帧");
  hits.length = 0;
  app = await launch();
  await until(() => hits.includes("/hold"), "预加载请求");
  await sleep(500);
  await app.send("select 0");
  await loaded(last);
  assert.equal(hits.filter(path => path === last).length, 1);
  console.log("✓ 退出时刷新快照，预加载已完成时首帧可以直接使用");

  const toggle = async () => {
    await app.send("rightclick 36 140");
    await sleep(300);
    await app.send("key down");
    await app.send("key down");
    await app.send("key enter");
  };
  await toggle();
  await until(async () => (await record()).no_preview && !existsSync(image), "关闭快照并清除旧图片", 3000);
  await sleep(1100);
  assert.equal(existsSync(image), false);
  await toggle();
  await until(async () => !(await record()).no_preview, "重新启用快照", 3000);
  console.log("✓ 右键关闭快照立即清除图片，延迟任务不会写回");

  await app.send("key cmd-shift-h");
  await loaded("/start");
  await until(async () => (await record()).url === base + "/start", "首页地址不变");
  await until(() => existsSync(image), "重新生成首页快照");
  await evaluate("(history.replaceState({}, '', '/callback?code=private'), true)");
  await until(async () => (await record()).url === null && !existsSync(image), "登录回调不保存");
  assert.equal(JSON.stringify(await record()).includes("private"), false);
  console.log("✓ 首页独立，登录回调不留地址和快照");
  if (process.platform === "darwin") {
    await evaluate("clicks = 27");
    assert.equal(probe("hidden", app.pid), false);
    assert.equal(await app.send("key cmd-w"), true);
    await until(() => probe("hidden", app.pid), "⌘W 隐藏窗口", 3000);
    assert.equal(await evaluate("clicks"), 27);
    console.log("✓ 关闭窗口后原网页继续保留");
  }
  await app.send("remove");
  assert.equal(existsSync(dir), false);
} finally {
  await app?.quit().catch(() => {});
  server.close();
  server.closeAllConnections();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 });
}

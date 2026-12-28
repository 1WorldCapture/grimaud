// 应用栏：拖动排序、成组、命名、解散，重开后还在。不需要网页，Linux 上也能跑。
// 用法：node test/dock.mjs <Grimaud.app 或编译出的程序>
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, sleep, until } from "./lib.mjs";

const bundle = resolve(process.argv[2]);
const data = await mkdtemp(join(tmpdir(), "grimaud-dock-"));
const apps = [
  ["a", "Gmail", "http://mail.demo.localhost:9/"],
  ["b", "Google 日历", "http://calendar.demo.localhost:9/"],
  ["c", "Notion", "http://127.0.0.1:9/"],
  ["d", "一个名字特别长的应用", "http://127.0.0.1:9/"],
].map(([id, name, url]) => ({ id, name, kind: "web", url }));
await writeFile(join(data, "apps.json"), JSON.stringify(apps));
// 早先的版本会把默认宽度也存下来
await writeFile(join(data, "layout.json"), JSON.stringify({ chat_width: 360, chat_collapsed: false }));

let app = await openApp(bundle, { data, background: true });
const status = () => app.send("status");
const shape = async () => (await status()).dock.map((item) => (typeof item === "string" ? item : `[${item.apps.join(" ")}]`)).join(" ");
const TOP = 44, SLOT = 67, GAP = 6; // 一格的高和间隔
/** 第几格的什么位置，0 是上边，1 是下边 */
const y = (index, at) => Math.round(TOP + index * (SLOT + GAP) + SLOT * at);
async function drag(from, to) {
  await app.send(`down 36 ${from}`);
  for (const step of [0.3, 0.6, 1]) {
    await app.send(`drag 36 ${Math.round(from + (to - from) * step)}`);
    await sleep(60);
  }
  await app.send(`up 36 ${to}`);
  await sleep(100);
}

try {
  assert.equal(await shape(), "a b c d");
  const { panelLeft, size } = await status();
  assert.equal(panelLeft, 72 + Math.round(Math.min(360, Math.max(280, size[0] * 0.22))));

  await drag(y(3, 0.5), y(0, 0.1));
  assert.equal(await shape(), "d a b c", "拖到最前");
  await drag(y(0, 0.5), y(3, 0.9));
  assert.equal(await shape(), "a b c d", "拖到最后");
  console.log("✓ 上下拖动换位置");

  // 拖出应用栏松手，什么也不变
  await app.send(`down 36 ${y(0, 0.5)}`);
  await app.send(`drag 60 ${y(2, 0.5)}`);
  await app.send("drag 600 400");
  await app.send("up 600 400");
  assert.equal(await shape(), "a b c d");
  console.log("✓ 拖到外面松手就取消");

  await drag(y(1, 0.5), y(0, 0.5));
  assert.equal(await shape(), "[a b] c d");
  assert.equal((await status()).dock[0].name, "Demo", "同一家网站，自动起名");
  await sleep(400);
  await app.send("type Google");
  await app.send("key enter");
  await until(async () => (await status()).dock[0].name === "Google", "改名", 3000);
  await sleep(500);
  console.log("✓ 拖到一起成组，能起名字");

  // 点组名收起，再把别的应用拖进收起的组
  await app.send(`click 36 ${TOP + 11}`);
  await until(async () => (await status()).dock[0].open === false, "收起", 3000);
  await drag(y(1, 0.5), y(0, 0.5));
  assert.equal(await shape(), "[a b c] d");
  await app.send(`click 36 ${y(0, 0.5)}`);
  await until(async () => (await status()).dock[0].open, "展开", 3000);
  console.log("✓ 收起、展开，拖进收起的组");

  // 添加应用也能用回车；填错了对话框要留着
  await app.send("key cmd-n");
  await sleep(500);
  await app.send("type file:x");
  await app.send("key enter");
  await sleep(500);
  assert.equal((await status()).apps.length, 4);
  await app.send("key secondary-a");
  await app.send("type 127.0.0.1:9");
  await app.send("key enter");
  await until(async () => (await status()).apps.length === 5, "回车添加", 3000);
  await sleep(500);
  assert.equal(await shape(), "[a b c] d " + (await status()).apps[4].id, "只加了一个，排在最后");
  await app.send("remove");
  await sleep(300);
  console.log("✓ 对话框里按回车就提交，填错了不关");

  await app.quit();
  app = await openApp(bundle, { data, background: true });
  assert.equal(await shape(), "[a b c] d");
  assert.equal((await status()).dock[0].name, "Google");
  assert.equal(JSON.parse(await readFile(join(data, "apps.json"), "utf8")).length, 4);
  console.log("✓ 重开后还在");

  // 组名高 22，里面间隔 4。把组里的第一个拖到最后
  await drag(TOP + 22 + 4 + SLOT / 2, TOP + 22 + 3 * (4 + SLOT) + GAP + SLOT * 0.9);
  assert.equal(await shape(), "[b c] d a");
  console.log("✓ 从组里拖出来");
} finally {
  await app.quit().catch(() => {});
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }).catch(() => {});
}

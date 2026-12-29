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
const SLOT = 67, GAP = 6; // 一格的高和间隔
const HOME = 44; // 主对话在最上面，下面是一条线，再下面才是应用
const HOME_SLOT = 50; // 只有图标，没有名字
const TOP = HOME + HOME_SLOT + GAP + 1 + GAP;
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
  assert.equal((await status()).selected, null, "一打开是主对话");
  await app.send(`click 36 ${y(0, 0.5)}`);
  await until(async () => (await status()).selected === "Gmail", "点应用", 3000);
  await app.send(`click 36 ${HOME + HOME_SLOT / 2}`);
  await until(async () => (await status()).selected === null, "点回主对话", 3000);
  await app.send("select 0");
  await app.send("key cmd-n");
  await until(async () => (await status()).selected === null, "快捷键回主对话", 3000);
  console.log("✓ 一打开是主对话，能切到应用再切回来");
  const { panelLeft, size } = await status();
  assert.equal(panelLeft, 72 + Math.round(Math.min(360, Math.max(280, size[0] * 0.22))));

  await drag(y(3, 0.5), y(0, 0.1));
  assert.equal(await shape(), "d a b c", "拖到最前");
  await drag(y(0, 0.5), y(3, 0.9));
  assert.equal(await shape(), "a b c d", "拖到最后");
  await drag(y(0, 0.5), y(4, 0) + 60);
  assert.equal(await shape(), "b c d a", "拖到下面的空白处就放到最后");
  await drag(y(3, 0.5), y(0, 0.1));
  assert.equal(await shape(), "a b c d");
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

  // 右键菜单：打开、删除。d 在组的下面
  const names = async () => (await status()).apps.map(({ id }) => id).join(" ");
  const menu = async (at, downs) => {
    await app.send(`rightclick 36 ${at}`);
    await sleep(300);
    for (let i = 0; i < downs; i++) await app.send("key down");
    await app.send("key enter");
  };
  const d = TOP + 22 + 2 * (4 + SLOT) + GAP + SLOT / 2;
  await menu(d, 1);
  await until(async () => (await status()).selected === "一个名字特别长的应用", "右键菜单里的打开", 3000);
  // Mac 上删除前弹的是系统的确认框，这里点不到
  if (process.platform !== "darwin") {
    const [width, height] = (await status()).size;
    const answer = async (at) => { await sleep(300); await app.send(`click ${width / 2} ${height / 2 + at}`); };
    const [remove, cancel] = [13, 38]; // 确认框在窗口正中，两个按钮上下排
    await menu(d, 3);
    await answer(cancel);
    await sleep(300);
    assert.equal(await names(), "a b c d", "取消就不删");
    // 组里的第一个，没有选中
    await menu(TOP + 22 + 4 + SLOT / 2, 3);
    await answer(remove);
    await until(async () => (await names()) === "a c d", "确认后删除", 3000);
    assert.equal((await status()).selected, "一个名字特别长的应用", "正开着的应用不变");
  }
  console.log("✓ 右键菜单能打开和删除应用");
} finally {
  await app.quit().catch(() => {});
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }).catch(() => {});
}

// 主对话：一打开就在，用一句话添加网页和 Mac 软件。模型是本机假的。不需要网页，Linux 上也能跑大部分。
// 用法：node test/home.mjs <Grimaud.app 或编译出的程序>
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { lastText, say, startFakeModel, tool } from "./responses.mjs";
import { openApp, sleep, startSite, until } from "./lib.mjs";

const bundle = resolve(process.argv[2]);
const onMac = process.platform === "darwin";
const model = await startFakeModel();
const data = await mkdtemp(join(tmpdir(), "grimaud-home-"));
const site = await startSite();
let app = await openApp(bundle, { data, background: true });
const status = () => app.send("status");
const idle = () => until(async () => { const s = await status(); return !s.running && s; }, "agent 做完", 40_000);
const talk = async (text) => { await app.send(`say ${text}`); const s = await idle(); model.check(); return s; };
const last = (s) => s.transcript.at(-1);
const iconFile = (id) => join(data, "apps", id, "icon.png");
const iconOf = async (id) => (await readFile(iconFile(id))).readUInt32BE(16) === 128;
const cards = (s) => s.transcript.filter(({ kind }) => kind === "app").map(({ text }) => text);

try {
  assert.equal((await status()).selected, null);
  assert.match(last(await talk("添加 GitHub")).text, /还没有设置模型/);
  await app.send("reset");
  await app.send("settings");
  await app.send(`connect ${model.url} test-key`);
  await until(async () => { const { settings } = await status(); return settings && !settings.busy; }, "连接完");
  await app.send("choose text-only");
  await app.send("save");
  await until(async () => !(await status()).settings, "保存设置");
  console.log("✓ 一打开是主对话，没设置模型时说清楚");

  await writeFile(join(data, "bots", "main", "AGENTS.md"), "只在主对话加载");
  model.play([
    (body) => {
      assert.match(JSON.stringify(body.input), /只在主对话加载/);
      const names = body.tools.map((item) => item.name).filter((name) => !name.startsWith("memory_") && name !== "message_user");
      assert.deepEqual(names, ["list_apps", "add_web_app", "find_mac_apps", "add_mac_app"], "只有添加应用用的工具");
      assert.match(JSON.stringify(body.input), /add-app\/SKILL.md/, "带上了添加应用的技能");
      return [tool("list_apps"), tool("add_web_app", { url: "http://127.0.0.1:9/a", name: "GitHub" }), tool("add_web_app", { url: "javascript:alert(1)", name: "坏" })];
    },
    (body) => { assert.match(lastText(body), /还没有应用[^]*已添加「GitHub」[^]*网址不对/); return [say("加好了。")]; },
  ]);
  let s = await talk("添加 GitHub");
  assert.deepEqual(s.apps.map(({ name, url }) => [name, url]), [["GitHub", "http://127.0.0.1:9/a"]]);
  assert.deepEqual([cards(s), s.selected, last(s).text], [[s.apps[0].id], null, "加好了。"], "留在主对话，有打开的卡片");
  if (s.chromium !== "(not built in)") {
    await until(async () => (await app.send("dashboard"))?.names.join() === "GitHub", "主对话添加后首页自动更新");
  }
  console.log("✓ 一句话添加网页");

  model.play([
    [tool("add_web_app", { url: "http://127.0.0.1:9/a", name: "又一个" }), tool("list_apps")],
    (body) => { assert.match(lastText(body), /已经有它了，叫「GitHub」[^]*GitHub \| 网页/); return [say("已经有了。")]; },
  ]);
  s = await talk("再加一次");
  assert.equal(s.apps.length, 1);
  console.log("✓ 同一个网页不会加两次");

  model.play([
    [tool("add_mac_app", { id: "com.not.installed", name: "不存在" })],
    (body) => { assert.match(lastText(body), /没有这个 id|读不到已安装的软件/); return [say("没找到。")]; },
  ]);
  s = await talk("加一个没装的软件");
  assert.deepEqual([s.apps.length, s.ask], [1, null]);
  console.log("✓ 没装的 Mac 软件加不进来");

  if (onMac) {
    const add = tool("add_mac_app", { id: "com.apple.TextEdit", name: "文本编辑" });
    model.play([
      [tool("find_mac_apps", { names: ["文本编辑", "TextEdit"] })],
      (body) => { assert.match(lastText(body), /\| com\.apple\.TextEdit/); return [add]; },
      (body) => { assert.match(lastText(body), /用户不同意/); return [say("好，不加。")]; },
    ]);
    await app.send("say 把文本编辑加进来");
    s = await until(async () => { const now = await status(); return now.ask && now; }, "弹出确认");
    assert.match(s.askDetail, /TextEdit/, "确认时能看到是哪个软件");
    await app.send("answer no");
    assert.equal((await idle()).apps.length, 1);
    model.play([[add], [say("加好了。")]]);
    await app.send("say 还是加吧");
    await until(async () => (await status()).ask, "再次确认");
    await app.send("answer yes");
    s = await idle();
    model.check();
    assert.deepEqual([s.apps[1].kind, s.apps[1].bundleId], ["desktop", "com.apple.TextEdit"]);
    assert.equal(cards(s).at(-1), s.apps[1].id);
    console.log("✓ 找到 Mac 软件，用户确认后才添加");

    // 没点开过，图标也要有。第二个会跳到别的网站去登录，要用它自己网站的图标
    model.play([
      [tool("add_web_app", { url: `${site.base}/home`, name: "有图标" }), tool("add_web_app", { url: `${site.base}/away`, name: "要登录" }), tool("add_web_app", { url: `${site.base}/svg`, name: "只写了 SVG" })],
      [say("加好了。")],
    ]);
    s = await talk("加几个网页");
    assert.equal(s.selected, null);
    for (const { id, name } of s.apps.slice(-3)) assert.ok(await iconOf(id), `加好时就有${name}的图标`);
    const [declared, , svg] = await Promise.all(s.apps.slice(-3).map(({ id }) => readFile(iconFile(id))));
    assert.ok(svg.equals(declared), "SVG 里可能只嵌了小图，先用网站的大图标");
    model.play([
      [tool("list_apps")],
      (body) => { assert.match(lastText(body), /GitHub \| 网页 \| \S+ \| 没有图标\n[^]*有图标 \| 网页 \| \S+\n要登录 \| 网页 \| \S+\n只写了 SVG \| 网页 \| \S+$/); return [say("好。")]; },
    ]);
    await talk("看看图标");
    console.log("✓ 取好图标才添加，不用先打开");

    const stuck = tool("add_web_app", { url: `${site.base}/stuck`, name: "取不到图标" });
    const count = s.apps.length;
    model.play([[stuck]]);
    await app.send("say 加一个图标取不下来的");
    await until(() => site.seen.some(({ path }) => path === "/stuck.png"), "开始取图标");
    await app.send("stop");
    s = await idle();
    model.check();
    assert.deepEqual([last(s).text, s.apps.length], ["已停止", count], "取图标时停止，就不添加");
    model.play([[stuck], (body) => { assert.match(lastText(body), /^已添加「取不到图标」，对话里有打开它的卡片$/); return [say("加好了。")]; }]);
    const from = Date.now();
    s = await talk("还是加吧");
    assert.deepEqual([s.apps.length, cards(s).at(-1)], [count + 1, s.apps.at(-1).id]);
    assert.ok(Date.now() - from < 25_000, "不会一直等");
    await app.send(`select ${count}`);
    await app.send("remove");
    await app.send("home");
    s = await status();
    console.log("✓ 取图标时能停止；取不到也会按时加好");
  }

  await app.quit();
  assert.deepEqual(JSON.parse(await readFile(join(data, "bots", "main", "transcript.json"), "utf8")), s.transcript);
  if (onMac) await rm(iconFile(s.apps.at(-1).id));
  app = await openApp(bundle, { data, background: true });
  s = await status();
  assert.deepEqual([s.selected, last(s).kind, cards(s)[0]], [null, "agent", s.apps[0].id]);
  if (onMac) await until(() => iconOf(s.apps.at(-1).id), "补上以前没取到的图标", 30_000);
  await app.send("select 0");
  assert.deepEqual((await status()).transcript, [], "应用的对话是分开的");
  await app.send("remove");
  await app.send("home");
  await sleep(200);
  s = await status();
  assert.equal(cards(s)[0] !== undefined && !s.apps.some(({ id }) => id === cards(s)[0]), true, "应用移除后对话还在");
  console.log("✓ 重开后还是主对话，之前的对话都在");
} finally {
  await app.quit().catch((error) => console.log(error.message));
  model.close();
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 300 }).catch(() => {});
}

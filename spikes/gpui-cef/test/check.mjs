// 功能检查：登录保留、地址栏浮层、中文输入。不碰用户的鼠标键盘和正式数据。
// 用法：node test/check.mjs <第一个包> <第二个包（换了版本）>
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { guard, here, openSpike, probe, sleep, startSite, tree, until } from "./lib.mjs";

const [first, second] = process.argv.slice(2).map((path) => resolve(path));
const shots = join(here, "../results");
await mkdir(shots, { recursive: true });
guard.start();
const site = await startSite();
const data = await mkdtemp(join(tmpdir(), "grimaud-spike-"));
const results = [];

async function step(name, run) {
  try {
    const note = await run();
    results.push([true, name, note]);
    console.log(`✓ ${name}${note ? `：${note}` : ""}`);
  } catch (error) {
    results.push([false, name, error.message]);
    console.log(`✗ ${name}：${error.message}`);
  }
}

let app;
const open = (bundle, path) => openSpike(bundle, { data, apps: [["测试", `${site.base}${path}`]], background: true });
/** 刚打开时网址已经填好、还没开始加载，所以要问网页自己 */
const loaded = (app, path) =>
  until(async () => {
    const ready = await app.send(`eval location.pathname === '${path}' && document.readyState === 'complete'`);
    const s = await app.send("status");
    return ready === true && !s.loading && s;
  }, `打开 ${path}`);
/** 打开 /home 时网站收到的 cookie */
const visit = async (bundle) => {
  const from = site.seen.length;
  app = await open(bundle, "/home"); // 马上记下来，后面失败了也能关掉它
  await loaded(app, "/home");
  return { cookies: site.seen.slice(from).find((item) => item.path === "/home").cookies };
};
const STORE = `(async () => { localStorage.setItem('k','v'); await new Promise((ok, no) => { const r = indexedDB.open('d', 1);
  r.onupgradeneeded = () => r.result.createObjectStore('s'); r.onerror = no;
  r.onsuccess = () => { const t = r.result.transaction('s','readwrite'); t.objectStore('s').put('v','k'); t.oncomplete = ok; }; }); return true })()`;
const LOAD = `(async () => [localStorage.getItem('k'), await new Promise((ok, no) => { const r = indexedDB.open('d', 1);
  r.onupgradeneeded = () => r.result.createObjectStore('s'); r.onerror = no;
  r.onsuccess = () => { const q = r.result.transaction('s').objectStore('s').get('k'); q.onsuccess = () => ok(q.result ?? null); }; })])()`;

app = await open(first, "/login");
try {
  await step("Chromium 能启动并显示网页", async () => {
    const status = await loaded(app, "/login");
    return `Chromium ${status.chromium}，UA ${site.seen.at(-1).agent}`;
  });
  await step("网页进程和 GPU 进程都在沙盒里", async () => {
    // 按启动参数认进程：新版 Chromium 的 GPU 进程用的是不带 (GPU) 的通用 Helper
    const pids = tree(app.pid).slice(1);
    const kindOf = (pid) => /--type=([\w-]+)/.exec(execFileSync("ps", ["-o", "args=", "-p", String(pid)], { encoding: "utf8" }))?.[1];
    const processes = probe("sandbox", ...pids).map(({ sandboxed }, index) => ({ name: kindOf(pids[index]), sandboxed }));
    for (const kind of ["renderer", "gpu-process"]) {
      const found = processes.filter(({ name }) => name === kind);
      assert.ok(found.length, `找到 ${kind} 进程`);
      assert.ok(found.every(({ sandboxed }) => sandboxed), `${kind} 进程不在沙盒里`);
    }
    return processes.map(({ name, sandboxed }) => `${name} ${sandboxed ? "在" : "不在"}`).join("，");
  });
  await step("通行密钥已关掉，页面不会一直等", async () => {
    assert.equal(await app.send("eval typeof PublicKeyCredential"), "undefined");
    assert.equal(await app.send("eval navigator.webdriver === true"), false);
  });

  const { panelLeft: left, size } = await app.send("status");
  const topButton = [left + 60, 30];
  await step("地址栏平时不显示，顶部点击直接到网页", async () => {
    await app.send(`click ${topButton.join(" ")}`);
    await until(async () => (await app.send("eval topClicks")) === 1, "网页收到点击");
    assert.equal((await app.send("status")).bar, false);
  });
  await step("光标停在顶端，地址栏浮出来，盖在网页上面", async () => {
    await app.send(`move ${left + 300} 3`);
    await until(async () => (await app.send("status")).bar, "地址栏浮出", 3000);
    await app.send(`move ${left + 300} 30`);
    await sleep(600);
    assert.equal((await app.send("status")).bar, true, "移到地址栏上不收起");
    const before = (await app.send("status")).overlayClicks;
    await app.send(`click ${size[0] - 14} 30`);
    await sleep(200);
    assert.equal((await app.send("status")).overlayClicks, before + 1, "地址栏收到点击");
    assert.equal(await app.send("eval topClicks"), 1, "网页没有收到点击");
    try {
      const id = execFileSync("swift", ["-e", `import CoreGraphics
for w in CGWindowListCopyWindowInfo([.optionAll], 0) as! [[String: Any]] where w["kCGWindowOwnerPID"] as? Int == ${app.pid} && (w["kCGWindowBounds"] as? [String: Double])?["Height"] ?? 0 > 300 { print(w["kCGWindowNumber"]!); break }`], { encoding: "utf8" }).trim();
      execFileSync("screencapture", ["-x", "-o", "-l", id, join(shots, "overlay.png")]);
      return "截图 results/overlay.png";
    } catch (error) {
      return `截图失败：${error.message.split("\n")[0]}`;
    }
  });
  await step("光标离开后地址栏收起", async () => {
    await app.send(`move ${left + 300} 500`);
    await until(async () => !(await app.send("status")).bar, "地址栏收起", 3000);
  });

  for (const [where, focus, read] of [
    ["网页单行输入框", "text", "document.getElementById('text').value"],
    ["网页多行输入框", "area", "document.getElementById('area').value"],
    ["网页富文本", "rich", "document.getElementById('rich').innerText"],
  ]) {
    await step(`中文输入：${where}`, async () => {
      await app.send("focus page");
      await app.send(`eval (document.getElementById('${focus}').focus(), log.length = 0, true)`);
      await sleep(200); // 焦点要等下一帧才生效
      for (const text of ["n", "ni", "ni h", "ni hao"]) { await app.send(`mark ${text}`); await sleep(40); }
      await until(async () => (await app.send(`eval ${read}`)).trim() === "ni hao", "拼音显示在光标处", 3000);
      await app.send("commit 你好");
      await until(async () => (await app.send(`eval ${read}`)).trim() === "你好", "选字后只留下中文", 3000);
      await app.send("mark shi jie");
      await app.send("commit 世界，𠮷👍");
      await until(async () => (await app.send(`eval ${read}`)).trim() === "你好世界，𠮷👍", "接着输入第二个词、生僻字和表情", 3000);
      const log = await app.send("eval log.join(' ')");
      assert.match(log, /compositionstart.*compositionend:你好/);
    });
  }
  await step("中文输入：原生对话框", async () => {
    await app.send("focus composer");
    await sleep(200); // 焦点要等下一帧才生效
    await app.send("mark ni hao");
    await until(async () => (await app.send("status")).composer === "ni hao", "拼音显示", 3000);
    await app.send("commit 你好");
    await app.send("mark shi jie");
    await app.send("commit 世界，𠮷👍");
    await until(async () => (await app.send("status")).composer === "你好世界，𠮷👍", "选字后只留下中文", 3000);
    await app.send("key enter");
    await until(async () => (await app.send("status")).messages.at(-1) === "你好世界，𠮷👍", "回车发出", 3000);
  });

  await step("焦点在网页里时，Command + L 仍然打开地址栏", async () => {
    await app.send("focus page");
    await app.send(`eval (document.getElementById('text').focus(), true)`);
    await sleep(200);
    await app.send("command-l");
    await until(async () => (await app.send("status")).bar, "地址栏打开", 3000);
    await app.send("focus page");
    await app.send(`move ${left + 300} 500`);
    await until(async () => !(await app.send("status")).bar, "地址栏收起", 3000);
  });
  await step("网页弹窗能打开，关掉后回到原来的网页", async () => {
    const at = await app.send("eval (() => { const r = document.getElementById('open').getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2] })()");
    await app.send(`click ${left + at[0]} ${at[1]}`);
    await until(async () => (await app.send("status")).popup && (await app.send("eval location.pathname")) === "/popup", "弹窗打开", 5000);
    await sleep(500);
    await app.send("eval setTimeout(() => window.close(), 50)");
    await until(async () => !(await app.send("status")).popup, "弹窗关掉", 5000);
    await sleep(500);
    assert.equal(await app.send("eval location.pathname"), "/login", "回到原来的网页");
  });

  await step("登录后正常退出、重新打开，登录还在", async () => {
    await app.send(`eval ${STORE.replaceAll("\n", " ")}`);
    await app.quit();
    const next = await visit(first);
    assert.match(next.cookies, /user=demo/, `cookie：${next.cookies}`);
    assert.deepEqual(await app.send(`eval ${LOAD.replaceAll("\n", " ")}`), ["v", "v"], "localStorage 和 IndexedDB");
    return /session=now/.test(next.cookies) ? "连“关闭浏览器就失效”的 cookie 也保留了" : "长期 cookie 保留，会话 cookie 没保留";
  });
  await step("更新应用（换版本、重新签名）后，登录还在", async () => {
    await app.quit();
    const hash = (bundle) => /CDHash=(\w+)/.exec(execFileSync("sh", ["-c", 'codesign -dvvv "$1" 2>&1', "sh", bundle], { encoding: "utf8" }))?.[1];
    assert.ok(hash(first) && hash(second) && hash(first) !== hash(second), "两个包签名不同");
    const next = await visit(second);
    assert.match(next.cookies, /user=demo/);
    assert.deepEqual(await app.send(`eval ${LOAD.replaceAll("\n", " ")}`), ["v", "v"]);
  });
  await step("登录 40 秒后异常退出，重新打开还在", async () => {
    await app.send(`eval (location.href='/login', true)`);
    await sleep(40_000);
    process.kill(app.pid, "SIGKILL");
    guard.closed(app.pid);
    await sleep(2500);
    const next = await visit(second);
    assert.match(next.cookies, /user=demo/);
  });
} finally {
  await app.quit().catch(() => {});
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => {});
}
const failed = results.filter(([ok]) => !ok).length;
console.log(failed ? `${failed} 项没过，共 ${results.length} 项` : `全部 ${results.length} 项通过`);
process.exit(failed ? 1 : 0);

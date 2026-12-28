// 功能检查：外壳、网页、登录保留、中文输入。不碰用户的鼠标键盘、正式数据和钥匙串。
// 用法：node test/check.mjs <Grimaud.app>
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { here, openApp, probe, sleep, startSite, tree, until } from "./lib.mjs";

const bundle = resolve(process.argv[2]);
const shots = join(here, "../target/shots");
await mkdir(shots, { recursive: true });
const site = await startSite();
const data = await mkdtemp(join(tmpdir(), "grimaud-check-"));
const results = [];

async function step(name, run) {
  try {
    const note = await run();
    results.push(true);
    console.log(`✓ ${name}${note ? `：${note}` : ""}`);
  } catch (error) {
    results.push(false);
    console.log(`✗ ${name}：${error.message}`);
  }
}

let app;
const status = () => app.send("status");
const evaluate = (code) => app.send(`eval ${code.replaceAll("\n", " ")}`);
/** 刚打开时网址已经填好、还没开始加载，所以要问网页自己 */
const loaded = (path) =>
  until(async () => {
    const ready = await evaluate(`location.pathname === '${path}' && document.readyState === 'complete'`);
    const s = await status();
    return ready === true && !s.loading && s;
  }, `打开 ${path}`);
const go = async (path) => {
  await evaluate(`(setTimeout(() => location.href = '${path}', 0), true)`);
  return loaded(new URL(path, site.base).pathname);
};
const shoot = (name) => {
  try {
    const id = execFileSync("swift", ["-e", `import CoreGraphics
for w in CGWindowListCopyWindowInfo([.optionAll], 0) as! [[String: Any]] where w["kCGWindowOwnerPID"] as? Int == ${app.pid} && (w["kCGWindowBounds"] as? [String: Double])?["Height"] ?? 0 > 300 { print(w["kCGWindowNumber"]!); break }`], { encoding: "utf8" }).trim();
    execFileSync("screencapture", ["-x", "-o", "-l", id, join(shots, `${name}.png`)]);
  } catch (error) {
    console.log(`  没有截到 ${name}：${error.message.split("\n")[0]}`);
  }
};
const STORE = `(async () => { localStorage.setItem('k','v'); await new Promise((ok, no) => { const r = indexedDB.open('d', 1);
  r.onupgradeneeded = () => r.result.createObjectStore('s'); r.onerror = no;
  r.onsuccess = () => { const t = r.result.transaction('s','readwrite'); t.objectStore('s').put('v','k'); t.oncomplete = ok; }; }); return true })()`;
const LOAD = `(async () => [localStorage.getItem('k'), await new Promise((ok, no) => { const r = indexedDB.open('d', 1);
  r.onupgradeneeded = () => r.result.createObjectStore('s'); r.onerror = no;
  r.onsuccess = () => { const q = r.result.transaction('s').objectStore('s').get('k'); q.onsuccess = () => ok(q.result ?? null); }; })])()`;

app = await openApp(bundle, { data, background: true });
try {
  await step("一打开是主对话，添加后打开网页", async () => {
    assert.equal((await status()).selected, null);
    shoot("welcome");
    await assert.rejects(app.send("add 坏=javascript:alert(1)"));
    await app.send(`add 测试=${site.base}/login`);
    const s = await loaded("/login");
    return `Chromium ${s.chromium}，UA ${site.seen.at(-1).agent}`;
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
  });
  await step("通行密钥已关掉，页面不会一直等", async () => {
    assert.equal(await evaluate("typeof PublicKeyCredential"), "undefined");
    assert.equal(await evaluate("navigator.webdriver === true"), false);
  });

  await step("应用栏用网站自己的图标", async () => {
    const [{ id }] = (await status()).apps;
    const icon = await until(() => readFile(join(data, "apps", id, "icon.png")), "存下图标", 8000);
    assert.equal(icon.readUInt32BE(16), 128, "做成统一大小");
    await sleep(300);
    shoot("icon");
  });

  const { panelLeft: left, size } = await status();
  await step("地址栏平时不显示，顶部点击直接到网页", async () => {
    await app.send(`click ${left + 60} 30`);
    await until(async () => (await evaluate("topClicks")) === 1, "网页收到点击");
    assert.equal((await status()).bar, false);
  });
  await step("光标停在顶端，地址栏浮出来，盖在网页上面；离开后收起", async () => {
    await app.send(`move ${left + 300} 3`);
    await until(async () => (await status()).bar, "地址栏浮出", 3000);
    await app.send(`move ${left + 300} 30`);
    await sleep(600);
    assert.equal((await status()).bar, true, "移到地址栏上不收起");
    shoot("bar");
    await app.send(`click ${size[0] - 11} 30`);
    await sleep(200);
    assert.equal(await evaluate("topClicks"), 1, "网页没有收到点击");
    await app.send(`move ${left + 300} 500`);
    await until(async () => !(await status()).bar, "地址栏收起", 3000);
  });
  await step("Cmd+L 打开地址栏，输入网址能到，Esc 收起", async () => {
    await app.send("key cmd-l");
    await until(async () => (await status()).bar, "地址栏打开", 3000);
    await sleep(300);
    await app.send(`commit ${site.base}/home`);
    await until(async () => (await status()).address === `${site.base}/home`, "网址整个换掉", 3000);
    await app.send("key enter");
    await loaded("/home");
    assert.equal((await status()).bar, false);
    await app.send("key cmd-l");
    await until(async () => (await status()).bar, "地址栏再次打开", 3000);
    await app.send("key escape");
    await until(async () => !(await status()).bar, "Esc 收起", 3000);
  });
  await step("后退、前进、回到首页", async () => {
    await app.send("key cmd-[");
    await loaded("/login");
    await app.send("key cmd-]");
    await loaded("/home");
    await app.send("key cmd-shift-h");
    await loaded("/login");
  });

  await step("网页去不了普通网页以外的地方", async () => {
    for (const url of ["file:///etc/hosts", "data:text/html,x", "chrome://settings"]) {
      await evaluate(`(setTimeout(() => location.href = '${url}', 0), true)`);
      await sleep(400);
      assert.match((await status()).url, /\/login$/, url);
    }
  });
  await step("到了别的网站，亮一下域名，随后消失", async () => {
    await go(site.base.replace("127.0.0.1", "localhost") + "/home");
    await until(async () => (await status()).notice, "域名提示", 3000);
    shoot("notice");
    await until(async () => !(await status()).notice, "提示消失", 8000);
    await app.send("key cmd-shift-h");
    await loaded("/login");
  });

  await step("网页比面板宽时自动缩小，右边的按钮能看到", async () => {
    await go("/wide");
    await until(async () => (await status()).zoom < 0.95, "缩小", 8000);
    await sleep(700);
    const [right, inner] = await evaluate("[document.getElementById('last').getBoundingClientRect().right, innerWidth]");
    assert.ok(right <= inner + 1, `按钮到 ${right}，画面宽 ${inner}`);
    shoot("wide");
    return `缩到 ${(await status()).zoom}`;
  });
  await step("拖宽对话栏后重新适配，用户自己调过就不再动", async () => {
    const before = (await status()).zoom;
    await app.send(`down ${left} 400`);
    await sleep(100); // 接住拖动的那一层下一帧才出现
    await app.send(`drag ${left + 40} 400`);
    await app.send(`drag ${left + 60} 400`);
    await app.send(`up ${left + 60} 400`);
    assert.equal((await status()).panelLeft, left + 60);
    await until(async () => (await status()).zoom < before, "跟着缩小", 5000);
    await app.send("key cmd-=");
    const chosen = (await status()).zoom;
    await app.send(`down ${left + 60} 400`);
    await sleep(100);
    await app.send(`drag ${left} 400`);
    await app.send(`up ${left} 400`);
    await sleep(1200);
    assert.equal((await status()).zoom, chosen);
    await app.send("key cmd-0");
    await until(async () => Math.abs((await status()).zoom - before) < 0.02, "恢复自动大小", 5000);
  });

  await step("登录弹窗能把结果传回原来的页面", async () => {
    await go("/opener");
    // 网页画出第一帧之前，Chromium 会丢掉点击
    await evaluate("new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))");
    await app.send(`click ${left + 100} 100`);
    await until(async () => (await status()).popup, "弹窗打开");
    await until(async () => (await evaluate("typeof hasOpener !== 'undefined' && hasOpener")) === true, "弹窗连着原页面");
    shoot("popup");
    await evaluate("(setTimeout(finish, 0), true)");
    await until(async () => !(await status()).popup, "弹窗关闭");
    await until(async () => (await evaluate("got")) === "token", "原页面收到结果");
  });
  await step("下载会存到指定的文件夹", async () => {
    await evaluate("(setTimeout(() => location.href = '/file', 0), true)");
    const file = join(data, "downloads/grimaud-test.bin");
    await until(() => existsSync(file), "文件下载完");
    await until(async () => (await readFile(file, "utf8")) === "grimaud", "内容完整");
    await sleep(400);
    shoot("download");
  });
  await step("网站打不开时说明原因，恢复后能重试", async () => {
    const other = await startSite();
    const { port } = new URL(other.base);
    other.close();
    await evaluate(`(setTimeout(() => location.href = 'http://127.0.0.1:${port}/home', 0), true)`);
    const s = await until(async () => { const now = await status(); return now.failure && now; }, "显示失败");
    assert.equal(s.failure[1], "连不上这个网站。");
    shoot("failure");
    const back = await startSite(Number(port));
    await app.send("key cmd-r");
    await loaded("/home");
    assert.equal((await status()).failure, null);
    back.close();
    await app.send("key cmd-shift-h");
    await loaded("/login");
  });

  for (const [where, id, read] of [
    ["网页单行输入框", "text", "document.getElementById('text').value"],
    ["网页富文本", "rich", "document.getElementById('rich').innerText"],
  ]) {
    await step(`中文输入：${where}`, async () => {
      await app.send("focus page");
      await evaluate(`(document.getElementById('${id}').focus(), log.length = 0, true)`);
      await sleep(200); // 焦点要等下一帧才生效
      assert.equal(await evaluate(`document.hasFocus() && document.activeElement.id`), id, "网页有焦点");
      for (const text of ["n", "ni", "ni h", "ni hao"]) { await app.send(`mark ${text}`); await sleep(40); }
      await until(async () => (await evaluate(read)).trim() === "ni hao", "拼音显示在光标处", 3000);
      await app.send("commit 你好");
      await app.send("mark shi jie");
      await app.send("commit 世界，𠮷👍");
      await until(async () => (await evaluate(read)).trim() === "你好世界，𠮷👍", "选字后只留下中文", 3000);
      assert.match(await evaluate("log.join(' ')"), /compositionstart.*compositionend:你好/);
    });
  }
  await step("中文输入：对话框，切换应用后草稿还在", async () => {
    await app.send("focus composer");
    await sleep(200);
    await app.send("mark ni hao");
    await app.send("commit 你好");
    await until(async () => (await status()).composer === "你好", "选字后只留下中文", 3000);
    await app.send(`add 第二个=${site.base}/home`);
    await loaded("/home");
    assert.equal((await status()).composer, "");
    await app.send("select 0");
    assert.equal((await status()).composer, "你好");
    await app.send("focus composer");
    await sleep(200);
    await app.send("key enter");
    await until(async () => (await status()).messages.at(-1) === "你好", "回车发出", 3000);
  });
  await step("语音输入软件认得出输入框", async () => {
    const field = (check, what) => until(async () => { const found = await app.send("field"); return found && check(found) && found; }, what, 5000);
    await app.send("focus composer");
    const composer = await field(({ role }) => role === "AXTextArea", "对话的输入框");
    assert.deepEqual([composer.value, composer.selected, composer.writable], ["", [0, 0], true]);
    await app.send("commit 你好\u{1f44d}");
    await field(({ value, selected }) => value === "你好\u{1f44d}" && selected[0] === 4, "内容和光标跟着变");
    for (let i = 0; i < 3; i++) await app.send("key backspace");
    await app.send("key cmd-l");
    await field(({ role }) => role === "AXTextField", "地址栏");
    await app.send("key escape");
  });
  await step("深色外观", async () => {
    await app.send("dark");
    await sleep(300);
    shoot("dark");
    await app.send("light");
  });

  await step("正常退出再打开：应用列表、布局和登录都在", async () => {
    await evaluate(STORE);
    const { zoom } = await status();
    assert.ok(zoom < 0.95, "这个网站之前量过，要缩小");
    await app.quit();
    const from = site.seen.length;
    app = await openApp(bundle, { data, background: true });
    assert.equal((await status()).selected, null, "一打开是主对话");
    await app.send("select 0");
    await loaded("/login");
    const s = await status();
    assert.deepEqual(s.apps.map(({ name }) => name), ["测试", "第二个"]);
    assert.equal(s.panelLeft, left);
    assert.equal(s.zoom, zoom);
    assert.equal(await evaluate("firstWidth === innerWidth"), true, "一打开就是对的大小，没有再变");
    assert.match(site.seen.slice(from).find(({ path }) => path === "/login").cookies, /user=demo/);
    assert.deepEqual(await evaluate(LOAD), ["v", "v"], "localStorage 和 IndexedDB");
  });
  await step("移除应用后，登录状态保留", async () => {
    await app.send("remove");
    const s = await loaded("/home");
    assert.deepEqual(s.apps.map(({ name }) => name), ["第二个"]);
    assert.match(site.seen.findLast(({ path }) => path === "/home").cookies, /user=demo/);
  });
  await step("应用列表坏了时不启动，也不改动文件", async () => {
    await app.quit();
    const file = join(data, "apps.json");
    await writeFile(file, "[{");
    const broken = execFileSync("sh", ["-c", '"$1" --data "$2" --background 2>&1 & pid=$!; sleep 3; kill $pid; wait $pid 2>/dev/null; true', "sh", join(bundle, "Contents/MacOS/grimaud"), data], { encoding: "utf8" });
    assert.match(broken, /没能启动/);
    assert.equal(await readFile(file, "utf8"), "[{");
  });
} finally {
  await app.quit().catch(() => {});
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => {});
}
const failed = results.filter((ok) => !ok).length;
console.log(failed ? `${failed} 项没过，共 ${results.length} 项` : `全部 ${results.length} 项通过`);
process.exit(failed ? 1 : 0);

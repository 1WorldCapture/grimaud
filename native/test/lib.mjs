import { execFileSync, spawn, spawnSync } from "node:child_process";
import { existsSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { connect } from "node:net";
import { dirname, join } from "node:path";
import { crc32, deflateSync } from "node:zlib";

export const here = import.meta.dirname;
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function until(check, what, timeout = 20_000) {
  const deadline = Date.now() + timeout;
  let last;
  while (Date.now() < deadline) {
    try {
      last = await check();
      if (last) return last;
    } catch (error) {
      last = error;
    }
    await sleep(100);
  }
  throw new Error(`等不到：${what}（最后：${last}）`);
}

export function probe(...args) {
  const source = join(here, "probe.swift");
  const binary = join(here, "../target/probe");
  if (!existsSync(binary) || statSync(binary).mtimeMs < statSync(source).mtimeMs) {
    execFileSync("mkdir", ["-p", dirname(binary)]);
    execFileSync("swiftc", ["-O", source, "-o", binary], { stdio: "inherit" });
  }
  return JSON.parse(execFileSync(binary, args.map(String), { encoding: "utf8" }));
}

/** 一个进程和它的所有子进程 */
export function tree(root) {
  const rows = execFileSync("ps", ["-axo", "pid=,ppid="], { encoding: "utf8" }).trim().split("\n").map((row) => row.trim().split(/\s+/).map(Number));
  const found = [root];
  for (const pid of found) found.push(...rows.filter(([, parent]) => parent === pid).map(([child]) => child));
  return found;
}

export const alive = (pid) => spawnSync("kill", ["-0", String(pid)]).status === 0;

/** 登录、输入和动画的本机测试网页 */
export async function startSite(port = 0) {
  const seen = [];
  const beacons = [];
  const server = createServer((request, response) => {
    const url = new URL(request.url, "http://site");
    const cookies = request.headers.cookie ?? "";
    seen.push({ path: url.pathname, at: Date.now(), cookies, agent: request.headers["user-agent"] });
    if (url.pathname === "/beacon") {
      beacons.push({ at: Date.now(), ...Object.fromEntries(url.searchParams) });
      return response.writeHead(204).end();
    }
    const headers = { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" };
    if (url.pathname === "/login") {
      headers["set-cookie"] = ["user=demo; Max-Age=2592000; Path=/; HttpOnly; SameSite=Lax", "session=now; Path=/; HttpOnly"];
    }
    if (url.pathname === "/away") return response.writeHead(302, { location: `http://localhost:${server.address().port}/home` }).end();
    if (["/icon.png", "/favicon.ico", "/apple-touch-icon.png"].includes(url.pathname)) return response.writeHead(200, { "content-type": "image/png" }).end(ICON);
    if (url.pathname === "/icon.svg") return response.writeHead(200, { "content-type": "image/svg+xml" }).end('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" fill="blue"/></svg>');
    if (url.pathname === "/stuck.png") return; // 一直不回答
    if (url.pathname === "/file") {
      return response.writeHead(200, { "content-type": "application/octet-stream", "content-disposition": 'attachment; filename="grimaud-test.bin"' }).end("grimaud");
    }
    if (url.pathname === "/done") return response.writeHead(200, headers).end(PAGE.replace("<main>", `<main>收到 ${url.searchParams.get("q")}`));
    if (url.pathname === "/form") return response.writeHead(200, headers).end(FORM.replace("OTHER", `http://localhost:${server.address().port}/home`));
    response.writeHead(200, headers).end(PAGES[url.pathname] ?? PAGE);
  });
  await new Promise((resolve) => server.listen(port, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  return { base, seen, beacons, close: () => { server.close(); server.closeAllConnections(); } };
}

const PAINTED = `requestAnimationFrame(() => requestAnimationFrame(() => fetch('/beacon?painted=' + location.pathname)));`;

/** 180×180 的纯色图标 */
const ICON = (() => {
  const chunk = (type, body) => {
    const data = Buffer.concat([Buffer.from(type), body]);
    const [length, sum] = [Buffer.alloc(4), Buffer.alloc(4)];
    length.writeUInt32BE(body.length);
    sum.writeUInt32BE(crc32(data));
    return Buffer.concat([length, data, sum]);
  };
  const head = Buffer.from([0, 0, 0, 180, 0, 0, 0, 180, 8, 2, 0, 0, 0]);
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(180 * 3, Buffer.from([200, 60, 40]))]);
  const rows = deflateSync(Buffer.concat(Array(180).fill(row)));
  return Buffer.concat([Buffer.from("\x89PNG\r\n\x1a\n", "latin1"), chunk("IHDR", head), chunk("IDAT", rows), chunk("IEND", Buffer.alloc(0))]);
})();

const PAGE = `<!doctype html><meta charset="utf-8"><title>测试页</title><link rel="apple-touch-icon" href="/icon.png">
<style>body{font:16px/1.6 -apple-system,"PingFang SC";margin:0;background:#dff3e8}header{height:60px;background:#1f5c4a;color:#fff;padding:0 20px;display:flex;align-items:center;gap:12px}
main{padding:20px}input,textarea{display:block;font:inherit;width:420px;margin:10px 0;padding:8px}</style>
<header><button id="top" onclick="topClicks++">顶部按钮</button>网页自己的顶栏</header>
<main><input id="text" placeholder="单行"><textarea id="area" rows="4" placeholder="多行"></textarea><div id="rich" contenteditable style="width:420px;min-height:60px;border:1px solid #888;padding:8px"></div></main>
<script>
var topClicks = 0, log = [], firstWidth = innerWidth;
for (const type of ['compositionstart', 'compositionupdate', 'compositionend', 'keydown'])
  addEventListener(type, (event) => log.push(type + ':' + (event.data ?? event.key)), true);
${PAINTED}
</script>`;

const ANIMATED = `<!doctype html><meta charset="utf-8"><title>动画</title>
<style>body{margin:0;overflow:hidden;background:#111}canvas{display:block}</style><canvas id="c"></canvas>
<script>
const c = document.getElementById('c'), g = c.getContext('2d');
c.width = innerWidth * devicePixelRatio; c.height = innerHeight * devicePixelRatio;
c.style.width = innerWidth + 'px'; c.style.height = innerHeight + 'px';
let frames = 0, since = performance.now();
function draw(t) {
  frames++;
  g.fillStyle = '#111'; g.fillRect(0, 0, c.width, c.height);
  for (let i = 0; i < 300; i++) { g.fillStyle = 'hsl(' + (i * 7) % 360 + ' 70% 55%)'; g.fillRect((Math.sin(t / 900 + i) + 1) * c.width / 2.1, (Math.cos(t / 700 + i * 1.7) + 1) * c.height / 2.1, 60, 60); }
  if (t - since > 5000) { fetch('/beacon?fps=' + (frames * 1000 / (t - since)).toFixed(1) + '&width=' + innerWidth + '&dpr=' + devicePixelRatio); frames = 0; since = t; }
  requestAnimationFrame(draw);
}
requestAnimationFrame(draw);
${PAINTED}
</script>`;

/** 仿 Google 日历：整页不能横向滚动，顶栏最少要 1150 宽，右边的按钮会被切掉 */
const WIDE = `<!doctype html><meta charset="utf-8"><title>宽页面</title>
<style>html,body{margin:0;height:100%;overflow:hidden}#app{width:100%;height:100%;overflow:hidden}header{min-width:1150px;display:flex;justify-content:space-between;background:#cfe8ff;padding:10px;box-sizing:border-box}</style>
<div id="app"><header><button>菜单</button><button id="last" onclick="document.title='点到头像'">最右边</button></header></div>`;

/** 仿登录弹窗：结果传回打开它的页面 */
const OPENER = `<!doctype html><meta charset="utf-8"><title>打开弹窗</title><button id="go" style="width:300px;height:200px" onclick="open('/child','login','width=400,height=300')">登录</button>
<script>var got = null; addEventListener('message', (event) => got = event.data)</script>`;
const CHILD = `<!doctype html><meta charset="utf-8"><title>弹窗</title>弹窗<script>var hasOpener = !!opener; function finish() { opener.postMessage('token', '*'); close(); }</script>`;

const FORM = `<!doctype html><meta charset="utf-8"><title>表单</title><h1>填写</h1>
<form action="/done"><label>内容 <input name="q"></label><select aria-label="分类"><option>工作</option><option>私人</option></select></form>
<button onclick="document.title='点到了'">点我</button><button onclick="alert('小心'); document.title='弹过了'">弹框</button><a href="OTHER">别的网站</a>`;

const SVG_ICON = `<!doctype html><meta charset="utf-8"><title>只写了 SVG 图标</title><link rel="icon" href="/icon.svg">`;

const STUCK_ICON = `<!doctype html><meta charset="utf-8"><title>图标取不下来</title><link rel="apple-touch-icon" href="/stuck.png">`;

const PAGES = { "/svg": SVG_ICON, "/stuck": STUCK_ICON, "/animate": ANIMATED, "/wide": WIDE, "/opener": OPENER, "/child": CHILD };

/** 连上应用的控制口 */
export async function control(port) {
  const socket = await until(
    () => new Promise((resolve, reject) => { const s = connect(port, "127.0.0.1", () => resolve(s)); s.once("error", reject); }),
    "应用的控制口",
  );
  const waiting = [];
  let buffer = "";
  socket.on("data", (chunk) => {
    buffer += chunk;
    const lines = buffer.split("\n");
    buffer = lines.pop();
    for (const line of lines) waiting.shift()?.resolve(JSON.parse(line));
  });
  socket.on("error", () => {});
  let closed = false;
  socket.on("close", () => { closed = true; waiting.splice(0).forEach(({ reject }) => reject(new Error("应用退出了"))); });
  const send = async (line) => {
    if (closed) throw new Error("应用退出了");
    const answer = await new Promise((resolve, reject) => { waiting.push({ resolve, reject }); socket.write(`${line}\n`); });
    if ("error" in answer) throw new Error(`${line}：${answer.error}`);
    return answer.ok;
  };
  return { send, close: () => socket.destroy() };
}

let nextPort = 19_300 + (process.pid % 500);

/** 打开应用。background 为真时不抢焦点。不是 .app 时直接运行，在 Linux 上测没有网页的部分用 */
export async function openApp(bundle, { data, background = false, keychain = false }) {
  const port = nextPort++;
  const flags = background ? ["-g"] : [];
  const args = ["--data", data, "--control", String(port), ...(keychain ? ["--keychain"] : [])];
  const launched = !bundle.endsWith(".app") ? { pid: spawn(bundle, args, { stdio: "inherit" }).pid } : probe("launch", bundle, ...flags, "-n", "-a", bundle, "--args", ...args, ...(background ? ["--background"] : []));
  const { send, close } = await control(port);
  const quit = async () => {
    await send("quit").catch(() => {});
    close();
    await until(() => !alive(launched.pid), "应用退出", 10_000);
  };
  return { ...launched, send, quit, close };
}

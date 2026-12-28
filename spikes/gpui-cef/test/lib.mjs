import { execFile, execFileSync, spawnSync } from "node:child_process";
import { existsSync, statSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { connect } from "node:net";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { Guard } from "./guard.mjs";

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

/** 看护所有会弹窗口的测试：读到这里就开始看，有人在用电脑就不往下走 */
export const guard = new Guard();

function probeBinary() {
  const source = join(here, "probe.swift");
  const binary = join(here, "../target/probe");
  if (!existsSync(binary) || statSync(binary).mtimeMs < statSync(source).mtimeMs) {
    execFileSync("mkdir", ["-p", dirname(binary)]);
    execFileSync("swiftc", ["-O", source, "-o", binary], { stdio: "inherit" });
  }
  return binary;
}

export const probe = (...args) => JSON.parse(execFileSync(probeBinary(), args.map(String), { encoding: "utf8" }));

/** 打开应用。不能卡住进程，否则等窗口的时候看护不工作 */
const launch = (...args) =>
  guard.launch(async () => JSON.parse((await promisify(execFile)(probeBinary(), ["launch", ...args.map(String)])).stdout));

/** 一个进程和它的所有子进程 */
export function tree(root) {
  const rows = execFileSync("ps", ["-axo", "pid=,ppid="], { encoding: "utf8" }).trim().split("\n").map((row) => row.trim().split(/\s+/).map(Number));
  const found = [root];
  for (const pid of found) found.push(...rows.filter(([, parent]) => parent === pid).map(([child]) => child));
  return found;
}

export const alive = (pid) => spawnSync("kill", ["-0", String(pid)]).status === 0;

/** 登录、输入和动画的本机测试网页 */
export async function startSite() {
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
    response.writeHead(200, headers).end(url.pathname === "/animate" ? ANIMATED : PAGE);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  return { base, seen, beacons, close: () => server.close() };
}

const PAINTED = `requestAnimationFrame(() => requestAnimationFrame(() => fetch('/beacon?painted=' + location.pathname)));`;

const PAGE = `<!doctype html><meta charset="utf-8"><title>测试页</title>
<style>body{font:16px/1.6 -apple-system,"PingFang SC";margin:0;background:#dff3e8}header{height:60px;background:#1f5c4a;color:#fff;padding:0 20px;display:flex;align-items:center;gap:12px}
main{padding:20px}input,textarea{display:block;font:inherit;width:420px;margin:10px 0;padding:8px}</style>
<header><button id="top" onclick="topClicks++">顶部按钮</button><button id="open" onclick="open('/popup', 'p', 'width=400,height=300')">开弹窗</button>网页自己的顶栏</header>
<main><input id="text" placeholder="单行"><textarea id="area" rows="4" placeholder="多行"></textarea><div id="rich" contenteditable style="width:420px;min-height:60px;border:1px solid #888;padding:8px"></div></main>
<script>
var topClicks = 0, log = [];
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

/** 连上小样的控制口 */
export async function control(port) {
  const socket = await until(
    () => new Promise((resolve, reject) => { const s = connect(port, "127.0.0.1", () => resolve(s)); s.once("error", reject); }),
    "小样的控制口",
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
  socket.on("close", () => { closed = true; waiting.splice(0).forEach(({ reject }) => reject(new Error("小样退出了"))); });
  const send = async (line) => {
    if (closed) throw new Error("小样退出了");
    const answer = await new Promise((resolve, reject) => { waiting.push({ resolve, reject }); socket.write(`${line}\n`); });
    if ("error" in answer) throw new Error(`${line}：${answer.error}`);
    return answer.ok;
  };
  return { send, close: () => socket.destroy() };
}

let nextPort = 19_300 + (process.pid % 500);

/** 打开小样。background 为真时不抢焦点 */
export async function openSpike(bundle, { data, apps, background = false, env = {} }) {
  // 网页的接法可以从外面指定，例如 GPUI_WEB_MODE=windowed node test/check.mjs …
  if (process.env.GPUI_WEB_MODE) env = { GPUI_WEB_MODE: process.env.GPUI_WEB_MODE, ...env };
  const port = nextPort++;
  const flags = background ? ["-g"] : [];
  const args = ["--data", data, "--control", String(port), ...apps.flatMap(([name, url]) => ["--app", `${name}=${url}`])];
  const variables = Object.entries(env).flatMap(([name, value]) => ["--env", `${name}=${value}`]);
  const launched = await launch(bundle, ...flags, "-n", ...variables, "-a", bundle, "--args", ...args, ...(background ? ["--background"] : []));
  const { send, close } = await control(port);
  const quit = async () => {
    await send("quit").catch(() => {});
    close();
    await until(() => !alive(launched.pid), "小样退出", 10_000);
    guard.closed(launched.pid);
  };
  return { ...launched, send, quit, close };
}

/** 打开 Electron 版，用调试口切换应用、读网页状态 */
export async function openElectron(bundle, { data, apps }) {
  const list = apps.map(([name, url], index) => ({ kind: "web", id: `app-${index}`, name, url, allowedHosts: [] }));
  await writeFile(join(data, "apps.json"), JSON.stringify(list));
  const port = 19_900 + Math.floor(Math.random() * 90);
  const launched = await launch(bundle, "-n", "--env", `GRIMAUD_DATA_DIR=${data}`, "-a", bundle, "--args", `--remote-debugging-port=${port}`);
  const evaluate = async (matches, expression) => {
    const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
    const page = pages.find(({ url }) => matches(url));
    if (!page) throw new Error(`Electron 版里没有这个页面：${pages.map(({ url }) => url)}`);
    const socket = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise((ok, no) => { socket.onopen = ok; socket.onerror = no; });
    const answer = new Promise((ok) => (socket.onmessage = ({ data }) => ok(JSON.parse(data).result?.result?.value)));
    socket.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, returnByValue: true } }));
    const value = await Promise.race([answer, sleep(1000)]);
    socket.close();
    return value;
  };
  const shell = (url) => url.endsWith("/index.html");
  return {
    ...launched,
    select: (index) => evaluate(shell, `document.querySelectorAll('.dock-app')[${index}].click()`),
    evalPage: (url, expression) => evaluate((found) => new URL(found).host === new URL(url).host, expression),
    quit: async () => {
      await evaluate(shell, "window.close()");
      await until(() => !alive(launched.pid), "Electron 版退出", 10_000);
      guard.closed(launched.pid);
    },
  };
}

/** 进程的用途：Chromium 写在命令行的 --type 里，没有的是主进程 */
const kindOf = (pid) => {
  const command = execFileSync("ps", ["-o", "command=", "-p", String(pid)], { encoding: "utf8" });
  return command.match(/--utility-sub-type=(\S+)/)?.[1] ?? command.match(/--type=(\S+)/)?.[1] ?? "主进程";
};

/** 一段时间里每个进程的内存和平均 CPU（100% 是一个核） */
export async function measure(app, ms = 10_000) {
  const pids = tree(app.pid);
  const [before, start] = [probe("each", ...pids), Date.now()];
  await sleep(ms);
  const [after, elapsed] = [probe("each", ...pids), Date.now() - start];
  const processes = after.map((row) => ({
    kind: kindOf(row.pid),
    memoryMB: Math.round(row.memoryMB),
    cpu: Number((((row.cpuMs - (before.find(({ pid }) => pid === row.pid)?.cpuMs ?? row.cpuMs)) / elapsed) * 100).toFixed(1)),
  }));
  const sum = (key) => Number(processes.reduce((total, row) => total + row[key], 0).toFixed(1));
  return { memoryMB: sum("memoryMB"), cpu: sum("cpu"), processes };
}

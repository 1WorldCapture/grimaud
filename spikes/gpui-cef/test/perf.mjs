// 和 Electron 版比启动速度、内存、CPU。同一台 Mac、同样大小的窗口、同样的网页，两边轮流测。
// 用法：node test/perf.mjs <小样.app> <Grimaud.app>
// 会反复打开窗口、抢焦点，跑之前先跟用户说一声。
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { alive, here, openSpike, probe, sleep, startSite, tree, until } from "./lib.mjs";

const [spike, electron] = process.argv.slice(2).map((path) => resolve(path));
const RUNS = Number(process.env.RUNS ?? 7);
const REAL_PAGES = [
  ["Apple", "https://developer.apple.com/cn/"],
  ["GitHub", "https://github.com/zed-industries/zed"],
  ["MDN", "https://developer.mozilla.org/zh-CN/docs/Web/JavaScript"],
];

const site = await startSite();
const temporary = [];
const freshDir = async () => {
  const path = await mkdtemp(join(tmpdir(), "grimaud-perf-"));
  temporary.push(path);
  return path;
};

/** 测试打开的主进程。中途出错时只关这些，不碰用户自己开着的 */
const opened = new Set();
const track = (app) => {
  opened.add(app.pid);
  return app;
};

const kinds = {
  GPUI: async (data, apps) => {
    const app = track(await openSpike(spike, { data, apps }));
    return {
      ...app,
      select: (index) => app.send(`select ${index}`),
      quit: async () => {
        await app.quit();
        opened.delete(app.pid);
      },
    };
  },
  Electron: async (data, apps) => {
    const list = apps.map(([name, url], index) => ({ kind: "web", id: `app-${index}`, name, url, allowedHosts: [] }));
    await writeFile(join(data, "apps.json"), JSON.stringify(list));
    const port = 19_900 + Math.floor(Math.random() * 90);
    const launched = track(probe("launch", electron, "-n", "--env", `GRIMAUD_DATA_DIR=${data}`, "-a", electron, "--args", `--remote-debugging-port=${port}`));
    const evaluate = async (expression) => {
      const pages = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
      const socket = new WebSocket(pages.find((page) => page.url.endsWith("/index.html")).webSocketDebuggerUrl);
      await new Promise((ok, no) => { socket.onopen = ok; socket.onerror = no; });
      const answer = new Promise((ok) => (socket.onmessage = ({ data }) => ok(data)));
      socket.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression } }));
      await Promise.race([answer, sleep(1000)]);
      socket.close();
    };
    return {
      ...launched,
      select: (index) => evaluate(`document.querySelectorAll('.dock-app')[${index}].click()`),
      quit: async () => {
        await evaluate("window.close()");
        await until(() => !alive(launched.pid), "Electron 版退出", 10_000);
        opened.delete(launched.pid);
      },
    };
  },
};

const painted = (since) => until(() => site.beacons.find((beacon) => beacon.painted && beacon.at >= since), "网页画出来");
const usage = (app) => probe("usage", ...tree(app.pid));
/** 一段时间里平均占用多少 CPU（100% 是一个核） */
async function cpu(app, ms = 10_000) {
  const pids = tree(app.pid);
  const [from, start] = [probe("usage", ...pids).cpuMs, Date.now()];
  await sleep(ms);
  return ((probe("usage", ...pids).cpuMs - from) / (Date.now() - start)) * 100;
}

const median = (list) => [...list].sort((a, b) => a - b)[Math.floor(list.length / 2)];
const result = { machine: execFileSync("sysctl", ["-n", "machdep.cpu.brand_string"], { encoding: "utf8" }).trim(), runs: RUNS };
for (const kind of Object.keys(kinds)) result[kind] = { windowMs: [], pageMs: [] };

try {
  // 1. 启动。先各开一次热身，不计入；之后轮流开，数据目录沿用，像平时重新打开应用
  const dirs = { GPUI: await freshDir(), Electron: await freshDir() };
  for (let run = 0; run <= RUNS; run++) {
    for (const [kind, launch] of Object.entries(kinds)) {
      const app = await launch(dirs[kind], [["测试", `${site.base}/home`]]);
      const page = await painted(app.startedAt);
      if (run > 0) {
        result[kind].windowMs.push(Math.round(app.windowMs));
        result[kind].pageMs.push(Math.round(page.at - app.startedAt));
      }
      if (run === RUNS) {
        await sleep(12_000);
        result[kind].onePage = { ...usage(app), processes: tree(app.pid).length, idleCpu: await cpu(app) };
      }
      await app.quit();
      await sleep(700);
    }
  }
  // 2. 动画：网页一直在重画时的帧数和 CPU
  for (const [kind, launch] of Object.entries(kinds)) {
    const app = await launch(await freshDir(), [["动画", `${site.base}/animate`]]);
    await painted(app.startedAt);
    await sleep(6000);
    const busy = await cpu(app);
    result[kind].animation = { cpu: busy, ...site.beacons.filter((beacon) => beacon.fps).at(-1) };
    await app.quit();
  }
  // 3. 三个真实网页都打开
  for (const [kind, launch] of Object.entries(kinds)) {
    const app = await launch(await freshDir(), REAL_PAGES);
    for (const index of [1, 2, 0]) {
      await sleep(8000);
      await app.select(index);
    }
    await sleep(20_000);
    result[kind].threePages = { ...usage(app), processes: tree(app.pid).length, idleCpu: await cpu(app) };
    await app.quit();
  }
  for (const kind of Object.keys(kinds)) {
    result[kind].windowMedian = median(result[kind].windowMs);
    result[kind].pageMedian = median(result[kind].pageMs);
  }
  await mkdir(join(here, "../results"), { recursive: true });
  await writeFile(join(here, "../results/perf.json"), JSON.stringify(result, null, 2));
  console.log(JSON.stringify(result, null, 2));
} finally {
  for (const pid of opened) if (alive(pid)) process.kill(pid);
  site.close();
  for (const path of temporary) await rm(path, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => {});
}
process.exit(0);

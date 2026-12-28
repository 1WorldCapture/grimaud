// 公平地比网页开销：两边打开同样的网页，确认网页真的在显示、在动，再分进程测 CPU 和内存。
// 用法：node test/compare.mjs <小样.app> <Grimaud.app>
// 约 18 分钟，会反复开窗口、抢焦点；窗口被挡住时 Chromium 可能停画，所以期间不要用电脑。
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { loadavg, tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { alive, guard, here, measure, openElectron, openSpike, sleep, startSite } from "./lib.mjs";

const [spike, electron] = process.argv.slice(2).map((path) => resolve(path));
const ROUNDS = Number(process.env.ROUNDS ?? 2);
const APPLE = ["Apple", "https://developer.apple.com/cn/"];
const GITHUB = ["GitHub", "https://github.com/zed-industries/zed"];
const MDN = ["MDN", "https://developer.mozilla.org/zh-CN/docs/Web/JavaScript"];
guard.start();
const site = await startSite();

/** 名字、打开的网页（最后停在第一个） */
const cases = [
  ["只开 Apple", [APPLE]],
  ["三页，停在 MDN", [MDN, APPLE, GITHUB]],
  ["动画", [["动画", `${site.base}/animate`]]],
];

const spikeWith = (env) => async (data, apps) => {
  const app = await openSpike(spike, { data, apps, env });
  return { ...app, select: (index) => app.send(`select ${index}`), evalPage: (_url, expression) => app.send(`eval ${expression}`) };
};
const kinds = {
  Electron: (data, apps) => openElectron(electron, { data, apps }),
  "GPUI 跟随屏幕": spikeWith({}),
  "GPUI 60 帧": spikeWith({ GPUI_WEB_FPS: "60" }),
  "GPUI 直接显示": spikeWith({ GPUI_WEB_MODE: "windowed" }),
};

// 都写成一行，小样的控制口一行一条命令
const STATE = "JSON.stringify({ title: document.title, visibility: document.visibilityState, width: innerWidth, height: innerHeight, dpr: devicePixelRatio, animations: document.getAnimations().filter((a) => a.playState === 'running').length, videos: [...document.querySelectorAll('video')].map((v) => ({ paused: v.paused, time: v.currentTime })) })";
const COUNT = "(() => { const c = window.__count = { frames: 0, from: performance.now() }; const step = () => { c.frames++; c.ms = performance.now() - c.from; if (c.ms < 3000) requestAnimationFrame(step); }; requestAnimationFrame(step); return 'ok'; })()";
const FRAMES = "JSON.stringify(window.__count)";

const results = [];
let current;
try {
  for (let round = 1; round <= ROUNDS; round++) {
    for (const [name, apps] of cases) {
      for (const [kind, launch] of Object.entries(kinds)) {
        const data = await mkdtemp(join(tmpdir(), "grimaud-compare-"));
        const row = { round, name, kind };
        try {
          current = await launch(data, apps);
          for (const index of apps.length > 1 ? [1, 2, 0] : []) {
            await sleep(6000);
            await current.select(index);
          }
          await sleep(15_000);
          const page = apps[0][1];
          const read = async (expression) => JSON.parse(await current.evalPage(page, expression));
          row.load = Number(loadavg()[0].toFixed(1));
          // 前后各看一次视频进度：测 CPU 时不往网页里加东西，免得影响结果
          row.before = await read(STATE);
          Object.assign(row, await measure(current));
          row.after = await read(STATE);
          await current.evalPage(page, COUNT);
          await sleep(4000);
          const count = await read(FRAMES);
          row.fps = Math.round((count.frames * 1000) / count.ms);
          await current.quit();
          current = undefined;
        } catch (error) {
          row.error = String(error);
        } finally {
          if (current && alive(current.pid)) process.kill(current.pid);
          current = undefined;
          await sleep(1000);
          await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => {});
        }
        results.push(row);
        console.log(JSON.stringify(row));
      }
    }
  }
} finally {
  await mkdir(join(here, "../results"), { recursive: true });
  await writeFile(join(here, "../results/compare.json"), JSON.stringify(results, null, 2));
  site.close();
}
process.exit(0);

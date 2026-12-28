// 查网页部分的耗电和内存花在哪个进程、哪种情况。只测小样，在后台开窗口，不抢焦点。
// 用法：node test/pages.mjs <小样.app>
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { alive, here, openSpike, probe, sleep, startSite, tree } from "./lib.mjs";

const spike = resolve(process.argv[2]);
const APPLE = ["Apple", "https://developer.apple.com/cn/"];
const GITHUB = ["GitHub", "https://github.com/zed-industries/zed"];
const MDN = ["MDN", "https://developer.mozilla.org/zh-CN/docs/Web/JavaScript"];
const OLD = { GPUI_WEB_HIDDEN: "slow", GPUI_WEB_FPS: "60" };
const site = await startSite();
const animated = ["动画", `${site.base}/animate`];

/** 名字、打开的网页（最后停在第一个）、环境变量 */
const cases = [
  ["三页，旧行为", [APPLE, GITHUB, MDN], OLD],
  ["三页，只改后台停画", [APPLE, GITHUB, MDN], { GPUI_WEB_FPS: "60" }],
  ["三页，全改", [APPLE, GITHUB, MDN], {}],
  ["三页，全改，停在 MDN", [MDN, APPLE, GITHUB], {}],
  ["只开 Apple", [APPLE], {}],
  ["只开 GitHub", [GITHUB], {}],
  ["只开 MDN", [MDN], {}],
  ["动画，旧行为", [animated], OLD],
  ["动画，全改", [animated], {}],
];

/** 进程的用途：Chromium 写在命令行的 --type 里，没有的是主进程 */
const kindOf = (pid) => {
  const command = execFileSync("ps", ["-o", "command=", "-p", String(pid)], { encoding: "utf8" });
  return command.match(/--utility-sub-type=(\S+)/)?.[1] ?? command.match(/--type=(\S+)/)?.[1] ?? "主进程";
};

async function measure(app, ms = 10_000) {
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

const results = [];
let current;
try {
  for (const [name, apps, env] of cases) {
    const data = await mkdtemp(join(tmpdir(), "grimaud-pages-"));
    try {
      current = await openSpike(spike, { data, apps, env, background: true });
      const since = Date.now();
      for (const index of apps.length > 1 ? [1, 2, 0] : []) {
        await sleep(8000);
        await current.send(`select ${index}`);
      }
      await sleep(20_000);
      const row = { name, ...(await measure(current)), fps: site.beacons.filter((beacon) => beacon.fps && beacon.at > since).at(-1)?.fps };
      results.push(row);
      console.log(JSON.stringify(row));
      await current.quit();
      current = undefined;
    } finally {
      if (current && alive(current.pid)) process.kill(current.pid);
      await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => {});
    }
  }
} finally {
  await mkdir(join(here, "../results"), { recursive: true });
  await writeFile(join(here, "../results/pages.json"), JSON.stringify(results, null, 2));
  site.close();
}
process.exit(0);

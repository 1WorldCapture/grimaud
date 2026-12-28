// 看护会弹窗口的测试：只在没人用电脑时开始，一有人动键盘鼠标就停掉测试和它打开的窗口。
// 和测试在同一个进程里，停就是整个停，不会只关掉一个窗口、测试还继续跑。
// 单独运行 node test/guard.mjs 是演习：不开窗口，用一个 sleep 进程代替，等到有人动键盘鼠标，看它会不会停。
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

export const STOPPED = 75;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const alive = (pid) => spawnSync("kill", ["-0", String(pid)]).status === 0;

/** 距离上次动键盘鼠标过了多少毫秒 */
export function idleMs() {
  const text = execFileSync("ioreg", ["-c", "IOHIDSystem", "-d", "4", "-r", "-w", "0"], { encoding: "utf8" });
  const values = [...text.matchAll(/"HIDIdleTime" = (\d+)/g)].map((match) => Number(match[1]) / 1e6);
  if (!values.length) throw new Error("读不到键盘鼠标的空闲时间，不敢开始");
  return Math.min(...values);
}

async function kill(pids) {
  const signal = (name) => pids.filter(alive).forEach((pid) => { try { process.kill(pid, name); } catch {} });
  signal("SIGTERM");
  for (let i = 0; i < 30 && pids.some(alive); i++) await pause(100);
  signal("SIGKILL");
}

export class Guard {
  /** 测试打开的进程；还没拿到进程号的打开动作 */
  opened = new Set();
  launches = new Set();
  stopping = false;

  constructor({ idle = idleMs, needIdle = 300_000, every = 500, exit = process.exit, log = console.error } = {}) {
    Object.assign(this, { idle, needIdle, every, exit, log });
  }

  start() {
    const idle = this.idle();
    if (idle < this.needIdle) {
      this.log(`有人在用电脑（${Math.round(idle / 1000)} 秒前动过键盘鼠标），没有开始`);
      return this.exit(STOPPED);
    }
    // 测试期间别让屏幕自己熄灭或锁上，进程结束就失效；不改系统设置
    if (process.platform === "darwin") spawn("caffeinate", ["-d", "-w", String(process.pid)], { stdio: "ignore" }).unref();
    // 空闲时间应该一直变长；变短了就是有人动过
    let last = idle;
    this.timer = setInterval(() => {
      let now;
      try { now = this.idle(); } catch (error) { return this.stop(error.message); }
      if (now < last) return this.stop("有人开始用电脑");
      last = now;
    }, this.every);
  }

  /** 打开一个应用，并记下它的进程 */
  async launch(open) {
    if (this.stopping) return new Promise(() => {});
    const launch = open();
    this.launches.add(launch);
    try {
      const app = await launch;
      this.opened.add(app.pid);
      if (this.stopping) return new Promise(() => {}); // 让 stop 来收尾，测试不再往下走
      return app;
    } finally {
      this.launches.delete(launch);
    }
  }

  closed(pid) {
    this.opened.delete(pid);
  }

  async stop(why) {
    if (this.stopping) return;
    this.stopping = true;
    clearInterval(this.timer);
    this.log(`停止测试：${why}`);
    await kill([...this.opened]);
    // 正在打开的窗口要等它出现，才知道关哪个
    await Promise.allSettled([...this.launches]);
    await kill([...this.opened]);
    this.log("测试打开的窗口都关了");
    this.exit(STOPPED);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const guard = new Guard({ needIdle: 0 });
  guard.start();
  const app = await guard.launch(async () => ({ pid: spawn("sleep", ["3600"], { stdio: "ignore" }).pid }));
  console.log(`演习开始，替身进程 ${app.pid}。等有人动键盘鼠标……`);
  process.on("exit", () => console.log(alive(app.pid) ? "✗ 替身进程还在" : "✓ 替身进程已关掉，测试已停"));
}

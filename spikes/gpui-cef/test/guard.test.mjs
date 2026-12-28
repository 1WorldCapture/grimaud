import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { test } from "node:test";
import { Guard, STOPPED } from "./guard.mjs";

const alive = (pid) => spawnSync("kill", ["-0", String(pid)]).status === 0;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const app = () => ({ pid: spawn("sleep", ["60"], { stdio: "ignore" }).pid });

function setup(first = 400_000) {
  const state = { idle: first };
  let exit;
  const exited = new Promise((resolve) => (exit = resolve));
  const guard = new Guard({ idle: () => state.idle, every: 20, exit, log: () => {} });
  return { state, guard, exited };
}

test("有人在用时不开始", async () => {
  const { guard, exited } = setup(1000);
  guard.start();
  assert.equal(await exited, STOPPED);
});

test("一有人动就关掉所有窗口并整个停下", async () => {
  const { state, guard, exited } = setup();
  guard.start();
  const apps = [await guard.launch(async () => app()), await guard.launch(async () => app())];
  state.idle += 100;
  await pause(60);
  assert.equal(guard.stopping, false, "空闲时不停");
  state.idle = 0;
  assert.equal(await exited, STOPPED);
  assert.ok(apps.every(({ pid }) => !alive(pid)));
});

test("正在打开的窗口也会关掉，之后不再打开新的", async () => {
  const { state, guard, exited } = setup();
  guard.start();
  let late;
  let went = false;
  void guard.launch(async () => { await pause(300); return (late = app()); }).then(() => (went = true));
  await pause(50);
  state.idle = 0;
  assert.equal(await exited, STOPPED);
  assert.equal(alive(late.pid), false);
  assert.equal(went, false, "测试没有继续往下走");
  let opened = false;
  void guard.launch(async () => { opened = true; return app(); });
  await pause(30);
  assert.equal(opened, false);
});

test("读不到空闲时间就停", async () => {
  const { guard, exited } = setup();
  guard.start();
  guard.idle = () => { throw new Error("读不到"); };
  assert.equal(await exited, STOPPED);
});

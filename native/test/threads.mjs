// Two bots share one process. Stop one while the other is using its own workspace.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, until } from "./lib.mjs";
import { lastText, say, startFakeModel, tool } from "./responses.mjs";

const data = await mkdtemp(join(tmpdir(), "grimaud-threads-"));
const model = await startFakeModel();
const bots = ["alpha", "beta"];
const dir = id => join(data, "bots", id);
const binding = async id => JSON.parse(await readFile(join(dir(id), "codex/thread.json"))).thread_id;
const apps = bots.map(id => ({ id, name: id, kind: "web", url: "https://" + id + ".example.org/" }));
let app;
const send = command => app.send(command);
const idle = () => until(async () => {
  const s = await send("status");
  return !s.running && s;
}, "完成对话");
// Resolve the instance by its unique data directory even when other tests launch the same bundle.
const processes = () => {
  const rows = execFileSync("ps", ["-axww", "-o", "pid=,ppid=,command="], { encoding: "utf8" })
    .trim().split("\n").map(line => line.trim().split(/\s+/));
  const owner = rows.find(([, , ...args]) => args.includes("--data") && args[args.indexOf("--data") + 1] === data);
  assert.ok(owner, "找不到当前测试实例");
  return rows.filter(([, parent, ...args]) => parent === owner[0] && args.includes("app-server") && args.includes("--stdio"))
    .map(([pid]) => pid);
};
const inspect = (id, body) => {
  const text = JSON.stringify(body.input);
  assert.ok(text.includes("instructions-" + id) && text.includes("body-" + id));
  assert.ok(!text.includes(bots.find(other => other !== id)));
  const names = body.tools.map(t => t.name);
  assert.ok(names.includes("exec_command") && names.includes("write_stdin"));
  assert.ok(!names.includes("list_apps"));
};
const release = Promise.withResolvers();
try {
  await writeFile(join(data, "apps.json"), JSON.stringify(apps));
  for (const id of bots) {
    const skill = join(dir(id), ".agents/skills/check");
    await mkdir(skill, { recursive: true });
    await writeFile(join(dir(id), "AGENTS.md"), "instructions-" + id);
    await writeFile(join(skill, "SKILL.md"), "---\nname: check\ndescription: 检查当前应用\n---\nbody-" + id);
  }
  app = await openApp(resolve(process.argv[2]), { data, background: true });
  await send("settings");
  await send("connect " + model.url + " test-key");
  await until(async () => (await send("status")).settings?.busy === false, "连接模拟模型");
  await send("choose text-only");
  await send("save");
  await until(async () => !(await send("status")).settings, "保存设置");
  model.play([
    async body => { inspect("alpha", body); await release.promise; return [say("不会显示")]; },
    body => {
      inspect("beta", body);
      const cmd = 'test "$PWD" = "$HOME" && test -z "$GRIMAUD_MODEL_KEY" && echo shell-ok > proof && cat proof';
      return [tool("wait", { seconds: 1 }), tool("exec_command", {cmd}), tool("memory_read", {path: ".agents/skills/check/SKILL.md"})];
    },
    body => { assert.match(lastText(body), /body-beta/); return [say("完成 beta")]; },
  ]);
  await send("select 0");
  await send("say $check alpha");
  await until(() => model.requests.length === 1, "第一个请求");
  model.check();
  const first = processes();
  assert.equal(first.length, 1);
  await send("select 1");
  await send("say $check beta");
  await until(() => model.requests.length === 2, "并发请求");
  model.check();
  assert.deepEqual(processes(), first);
  assert.notEqual(await binding("alpha"), await binding("beta"));
  await send("select 0");
  await send("stop");
  assert.equal((await idle()).transcript.at(-1).text, "已停止");
  release.resolve();
  await send("select 1");
  const {transcript} = await idle();
  model.check();
  assert.equal(transcript.at(-1).text, "完成 beta");
  assert.ok(transcript.some(item => item.kind === "action" && /退出码 0[^]*shell-ok/.test(item.result)));
  assert.equal(await readFile(join(dir("beta"), "proof"), "utf8"), "shell-ok\n");
  assert.deepEqual(processes(), first);
  console.log("✓ 两个独立工作目录和同名技能共享一个 Codex 进程，停止一个不影响另一个");
  const previous = await binding("beta");
  process.kill(Number(first[0]), "SIGTERM");
  await until(() => processes().length === 0, "测试进程退出");
  model.play([body => {
    inspect("beta", body);
    assert.match(JSON.stringify(body.input), /完成 beta/);
    const cmd = process.env.TEST_AGENT_BROWSER
      ? "cat proof && agent-browser --version && agent-browser skills get core | head -n 3"
      : "cat proof";
    return [tool("exec_command", {cmd})];
  }, body => {
    assert.match(lastText(body), /shell-ok/);
    if (process.env.TEST_AGENT_BROWSER) assert.match(lastText(body), /agent-browser \d+\.[^]*name: core/);
    return [tool("exec_command", {cmd: 'read -r line && echo "received:$line"', tty: true, yield_time_ms: 250})];
  }, body => {
    const running = /session ID (\d+)/i.exec(lastText(body));
    assert.ok(running, lastText(body));
    return [tool("write_stdin", {session_id: Number(running[1]), chars: "test-input\n"})];
  }, body => {
    assert.match(lastText(body), /received:test-input/);
    return [say("已恢复")];
  }]);
  await send("say 继续");
  const resumed = await idle();
  model.check();
  assert.equal(resumed.transcript.at(-1).text, "已恢复");
  assert.equal(await binding("beta"), previous);
  assert.equal(processes().length, 1);
  console.log("✓ 恢复原 Thread 后仍能运行命令并向交互进程写入输入");
} finally {
  release.resolve();
  await app?.quit();
  model.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5 });
}

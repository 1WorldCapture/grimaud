// Run the bundled CLI through real Codex shell tools against two existing CEF pages.
// A short, private path leaves space for Unix domain socket names on macOS.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { openApp, startSite, until } from "./lib.mjs";
import { lastText, say, startFakeModel, tool } from "./responses.mjs";

const bundle = resolve(process.argv[2]);
const cli = join(bundle, "Contents/MacOS/agent-browser");
console.log(execFileSync(cli, ["--version"], { encoding: "utf8" }).trim());
const data = await mkdtemp("/tmp/grimaud-ab-");
const site = await startSite();
const model = await startFakeModel();
const bots = ["alpha", "beta"];
const dir = id => join(data, "bots", id);

let app;
const send = cmd => app.send(cmd);
const select = id => send("select " + bots.indexOf(id));

async function start(binary) {
  app = await openApp(binary, { data, background: true });
  await send("settings");
  await send("connect " + model.url + " test-key");
  await until(async () => (await send("status")).settings?.busy === false, "连接模拟模型");
  await send("choose text-only");
  await send("save");
  await until(async () => !(await send("status")).settings, "保存设置");
}

async function page(id) {
  await select(id);
  const targetId = await until(async () => {
    const s = await send("status");
    return s.selected === id && !s.loading && s.url === site.base + "/" + id && s.targetId;
  }, "等待内置页面 " + id);
  const skill = join(dir(id), ".agents/skills/agent-browser/SKILL.md");
  assert.deepEqual(await readFile(skill), await readFile(join(bundle, "Contents/Resources/agent-browser/SKILL.md")));
  return targetId;
}

const bothReady = Promise.withResolvers();
const snapshots = new Set();
const shell = cmd => tool("exec_command", { cmd, yield_time_ms: 10000 });
async function respond(body) {
  const id = bots.find(name => JSON.stringify(body.input).includes("test-" + name));
  assert.ok(id);
  const command = "agent-browser ";
  const output = lastText(body);
  if (!output) {
    assert.ok(body.tools.some(t => t.name === "exec_command"));
    assert.match(JSON.stringify(body.input), /agent-browser skills get core/);
    return [shell("command -v agent-browser && agent-browser --version && agent-browser skills get core | sed -n '1,3p'; agent-browser snapshot -i")];
  }
  assert.match(output, /Process exited with code 0/);
  if (!snapshots.has(id)) {
    assert.ok(output.includes(cli), output);
    assert.match(output, /agent-browser 0\.45\.1[^]*name: core/);
    const field = /textbox "单行" \[ref=(e\d+)\]/.exec(output);
    const button = /button "顶部按钮" \[ref=(e\d+)\]/.exec(output);
    assert.ok(field && button, output);
    snapshots.add(id);
    if (snapshots.size === bots.length) bothReady.resolve();
    await bothReady.promise;
    return [shell(command + "fill @" + field[1] + " value-" + id + " && " + command + "click @" + button[1])];
  }
  return [say("完成 " + id)];
}

try {
  const apps = bots.map(id => ({ id, name: id, kind: "web", url: site.base + "/" + id }));
  await writeFile(join(data, "apps.json"), JSON.stringify(apps));
  const thread = async () => JSON.parse(await readFile(join(dir("alpha"), "codex/thread.json"))).thread_id;
  let oldThread;
  if (process.argv[3]) {
    await start(resolve(process.argv[3]));
    await select("alpha");
    model.play([[say("升级前")]]);
    await send("say 保留会话");
    await until(async () => (await send("status")).transcript.at(-1)?.text === "升级前", "旧版本对话");
    oldThread = await thread();
    await app.quit();
    app = null;
  }
  await start(bundle);
  const ids = new Map();
  for (const id of bots) {
    ids.set(id, await page(id));
    await send("eval document.getElementById('top').addEventListener('click', () => fetch('/clicked-' + document.getElementById('text').value)), true");
  }
  assert.notEqual(ids.get("alpha"), ids.get("beta"));
  assert.equal(await send("eval fetch('/login').then(r => r.ok)"), true);
  console.log("✓ 两个 WebView 各自匹配现有 CEF 页面，已在测试页登录");
  model.play(Array(6).fill(respond));
  const initial = model.requests.length;
  for (const id of bots) {
    await select(id);
    await send("say $agent-browser test-" + id);
    await until(() => model.requests.length >= initial + bots.indexOf(id) + 1, "启动 " + id);
  }
  await until(() => snapshots.size === bots.length || model.requests.length >= initial + 4, "两个 CLI 均读取到页面快照").catch(error => {
    model.check();
    throw error;
  });
  for (const id of bots) {
    await select(id);
    const status = await until(async () => {
      const s = await send("status");
      return (!s.running || s.transcript.at(-1)?.kind === "error") && s;
    }, "完成 " + id, 30000);
    model.check();
    assert.equal(status.transcript.at(-1).text, "完成 " + id);
    assert.equal(status.targetId, ids.get(id));
    assert.deepEqual(await send("eval [document.getElementById('text').value, topClicks]"), ["value-" + id, 1]);
    const click = await until(() => site.seen.find(r => r.path === "/clicked-value-" + id), "按钮请求 " + id);
    assert.match(click.cookies, /user=demo/);
    console.log("✓ " + id + " 通过原生 Shell 快照、填写、点击，内置页面与测试登录态一致");

  }
  console.log("✓ 断开 CLI 后两个原页面和输入内容均保留");
  if (oldThread) {
    assert.equal(await thread(), oldThread);
    console.log("✓ 旧版 Thread 恢复后可用内置 CLI 和官方 Skill");
  }
  model.play([[shell("agent-browser get value '#text'")], body => {
    assert.match(lastText(body), /value-beta/);
    return [say("重连成功")];
  }]);
  await send("say 再看一次");
  const next = await until(async () => {
    const s = await send("status");
    return !s.running && s;
  }, "下一轮重连");
  model.check();
  assert.equal(next.transcript.at(-1).text, "重连成功");
  console.log("✓ 下一轮自动重连原 WebView");
  const idle = () => until(async () => {
    const s = await send("status");
    return !s.running && s;
  }, "完成浏览器命令");
  model.play([[shell("agent-browser open " + site.base + "/form && agent-browser get url")], body => {
    assert.match(lastText(body), /Process exited with code 0/);
    assert.ok(lastText(body).includes(site.base + "/form"), lastText(body));
    return [say("已导航")];
  }]);
  await send("say 打开表单");
  const form = await idle();
  model.check();
  assert.equal(form.url, site.base + "/form");
  assert.equal(form.targetId, ids.get("beta"));
  const foreign = site.base.replace("127.0.0.1", "localhost") + "/outside";
  model.play([[shell("agent-browser open " + foreign)], body => {
    assert.doesNotMatch(lastText(body), /Process exited with code 0/);
    return [say("未访问")];
  }]);
  await send("say 尝试跨站");
  const prompt = await until(async () => {
    const s = await send("status");
    return (s.ask || !s.running) && s;
  }, "跨站授权");
  assert.match(prompt.ask ?? "", /localhost/);
  await send("answer no");
  const denied = await idle();
  model.check();
  assert.equal(denied.url, form.url);
  assert.ok(!site.seen.some(r => r.path === "/outside"));
  console.log("✓ 同站导航保持页面绑定，跨站拒绝后没有发出请求");
} finally {
  bothReady.resolve();
  await app?.quit();
  model.close();
  site.close();
  await rm(data, { recursive: true, force: true, maxRetries: 5 });
}

// Run with no arguments for the offline installation checks, or pass a bundle to exercise CEF.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, until } from "./lib.mjs";
import { lastText, say, startFakeModel, tool } from "./responses.mjs";

const data = await mkdtemp(join(tmpdir(), "grimaud-x-package-"));
const bot = join(data, "bots", "social");
const skills = join(bot, "skills");
const installer = join(import.meta.dirname, "../packages/x/install.mjs");
const apps = [
  { id: "social", name: "X", kind: "web", url: "https://x.com/", allowedHosts: [] },
  { id: "other", name: "X", kind: "web", url: "https://x.com.example.org/" },
];
function install(id, success) {
  const result = spawnSync(process.execPath, [installer, id, "--data", data], { encoding: "utf8" });
  assert.equal(result.status, success ? 0 : 1, result.stderr);
}

try {
  await writeFile(join(data, "apps.json"), JSON.stringify(apps));
  for (const id of ["main", "social", "other"]) await mkdir(join(data, "bots", id, "skills"), { recursive: true });
  for (const id of ["main", "other", "../social"]) install(id, false);
  const conflict = join(skills, "x-publish.md");
  await writeFile(conflict, "保留原文");
  install("social", false);
  assert.deepEqual(await readdir(bot), ["skills"]);
  assert.deepEqual(await readdir(skills), ["x-publish.md"]);
  assert.equal(await readFile(conflict, "utf8"), "保留原文");
  await rm(conflict);
  await symlink(join(data, "apps.json"), conflict);
  install("social", false);
  await rm(conflict);
  await mkdir(join(skills, "large"));
  await writeFile(join(skills, "large", "SKILL.md"), "a".repeat(64 * 1024));
  install("social", false);
  assert.deepEqual(await readdir(bot), ["skills"]);
  assert.deepEqual(await readdir(skills), ["large"]);
  await rm(join(skills, "large"), { recursive: true });
  await writeFile(join(skills, "personal.md"), "本地自定义技能");
  await writeFile(join(bot, "transcript.json"), "[]");
  install("social", true);
  install("social", true);
  assert.deepEqual((await readdir(skills)).sort(), ["personal.md", "x-publish.md", "x-read.md", "x-search.md"]);
  assert.equal(await readFile(join(skills, "personal.md"), "utf8"), "本地自定义技能");
  assert.equal(await readFile(join(bot, "transcript.json"), "utf8"), "[]");
  assert.deepEqual(JSON.parse(await readFile(join(data, "apps.json"), "utf8")), apps);
  assert.deepEqual(await readdir(join(data, "bots", "main")), ["skills"]);
  assert.deepEqual(await readdir(join(data, "bots", "other")), ["skills"]);
  console.log("✓ 只安装到指定的 X 应用，拒绝冲突和链接，重复安装保留用户数据和权限");
  if (process.argv[2]) await checkBrowser(resolve(process.argv[2]));
} finally {
  await rm(data, { recursive: true, force: true, maxRetries: 4 });
}

async function checkBrowser(bundle) {
  const model = await startFakeModel();
  let app;
  try {
    app = await openApp(bundle, { data, background: true });
    const status = () => app.send("status");
    await app.send("select 0");
    await app.send("settings");
    await app.send(`connect ${model.url} test-key`);
    await until(async () => (await status()).settings?.busy === false, "连接模拟模型");
    await app.send("choose text-only");
    await app.send("save");
    await until(async () => !(await status()).settings, "保存设置");

    const url = "https://api.fxtwitter.com/2/status/20";
    const visit = () => tool("navigate", { url });
    const answer = async (choice) => {
      await app.send("say 查看公开帖子 20");
      const state = await until(async () => {
        const current = await status();
        return (current.ask || !current.running) && current;
      }, "跨站授权");
      model.check();
      assert.match(state.ask ?? "", /api\.fxtwitter\.com/);
      await app.send("answer " + choice);
      await until(async () => !(await status()).running, "完成读取", 45_000);
      model.check();
    };
    model.play([
      (body) => {
        const prompt = JSON.stringify(body.input[0]);
        for (const marker of ["# X 助手", "# 搜索与调研", "# 读取公开内容", "# 起草与发布", "本地自定义技能"]) {
          assert.ok(prompt.includes(marker), marker);
        }
        assert.ok(prompt.includes("https://api.fxtwitter.com/2/status/{id}"));
        return [visit()];
      },
      (body) => { assert.match(lastText(body), /用户没有允许/); return [say("留在 X")]; },
    ]);
    await answer("no");
    assert.equal((await status()).transcript.at(-1).text, "留在 X");
    console.log("✓ Codex 收到包内指令、三项技能和个人技能，拒绝授权后没有读取接口");

    model.play([
      [visit()],
      (body) => { assert.match(lastText(body), /HTTP 200/); return [tool("get_page_text")]; },
      (body) => {
        const text = lastText(body);
        assert.match(text, /"code"\s*:\s*200/);
        assert.match(text, /"id"\s*:\s*"20"/);
        assert.match(text, /"text"\s*:\s*"[^"]+"/);
        return [tool("navigate", { url: "back" })];
      },
      (body) => { assert.match(lastText(body), /https:\/\/x\.com\//); return [say("已返回 X")]; },
    ]);
    await answer("yes");
    assert.equal((await status()).transcript.at(-1).text, "已返回 X");
    console.log("✓ 授权后从真实 FxTwitter 读取公开帖子，再返回 X");
  } finally {
    await app?.quit();
    model.close();
  }
}

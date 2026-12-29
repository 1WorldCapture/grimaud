// Exercise CEF and the Codex App Server using the existing integration harness.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, until } from "./lib.mjs";
import { lastText, say, startFakeModel, tool } from "./responses.mjs";

if (!process.argv[2]) throw Error("请提供 Grimaud.app 路径");
const data = await mkdtemp(join(tmpdir(), "grimaud-x-package-"));
try {
  const app = { id: "social", name: "X", kind: "web", url: "https://x.com/", allowedHosts: [] };
  await writeFile(join(data, "apps.json"), JSON.stringify([app]));
  const skills = join(data, "bots", app.id, "skills");
  await mkdir(skills, { recursive: true });
  await writeFile(join(skills, "personal.md"), "本地自定义技能");
  execFileSync("cargo", ["run", "--locked", "--quiet", "-p", "install-x", "--", app.id, "--data", data], {
    cwd: join(import.meta.dirname, ".."), stdio: "inherit",
  });
  await checkBrowser(resolve(process.argv[2]));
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

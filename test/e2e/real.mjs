import assert from "node:assert/strict";
import { copyFile, mkdtemp, readFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { openTextEdit, testDocument } from "./desktop.mjs";
import { idle, openBundle, send, until } from "./harness.mjs";

/** 一个能改昵称的本机网页 */
async function startSite() {
  const state = { name: "旧昵称" };
  const server = createServer((request, response) => {
    const url = new URL(request.url, "http://site");
    if (url.pathname === "/save") state.name = url.searchParams.get("name");
    response.writeHead(200, { "content-type": "text/html" }).end(
      `<!doctype html><meta charset="utf-8"><title>个人资料</title><h1>个人资料</h1><p>当前昵称：${state.name.replaceAll("<", "&lt;")}</p>
       <form action="/save"><label>昵称 <input name="name"></label><button>保存</button></form>`,
    );
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { url: `http://127.0.0.1:${server.address().port}/`, state, close: () => server.close() };
}

/**
 * 用用户在 Grimaud 里填好的真实模型干两件小事，会花一点额度。只能在 Mac 上跑。
 * 设置和加密的密钥复制到临时目录，不读内容，跑完删掉。
 */
export async function run(shots) {
  const data = await mkdtemp(join(tmpdir(), "grimaud-real-"));
  const saved = join(homedir(), "Library/Application Support/Grimaud");
  for (const name of ["model.json", "model-key.bin"]) await copyFile(join(saved, name), join(data, name));
  const site = await startSite();
  const { ui, close } = await openBundle({ GRIMAUD_DATA_DIR: data });

  const ask = async (name, text) => {
    const started = Date.now();
    await send(ui, text);
    // 只替用户同意操作测试文稿；模型想看别的窗口时不同意，那可能是用户自己的文稿
    const card = (title) => ui.locator(".ask", { hasText: title });
    const allow = card("允许 agent 操作").getByRole("button", { name: "允许", exact: true });
    const peek = card("另一个窗口");
    const refuse = setInterval(async () => {
      if (!(await peek.count().catch(() => 0))) return;
      console.log("模型想看别的窗口，已拒绝：", await peek.first().innerText().catch(() => ""));
      await peek.first().getByRole("button", { name: "不允许" }).click().catch(() => {});
    }, 300);
    const done = ui.locator(".message.agent, .message.error").last().waitFor({ timeout: 180_000 }).then(() => idle(ui, 180_000));
    const approve = allow.waitFor({ timeout: 180_000 }).then(() => allow.click()).catch(() => {});
    await Promise.race([done, approve.then(() => done)]).finally(() => clearInterval(refuse));
    await ui.evaluate(() => document.querySelectorAll("details.actions").forEach((item) => (item.open = true)));
    console.log(`—— ${name}，用了 ${Math.round((Date.now() - started) / 1000)} 秒\n${await ui.locator(".messages").innerText()}`);
    if (shots) await ui.screenshot({ path: `${shots}/real-${name}.png` });
    assert.equal(await ui.locator(".message.error").count(), 0, "模型没有报错");
  };

  try {
    await ui.locator(".dock-add").click();
    await ui.getByLabel("网址", { exact: true }).last().fill(site.url);
    await ui.getByLabel("名称（可不填）").fill("个人资料");
    await ui.locator("dialog button.primary").click();
    await ui.locator("dialog").waitFor({ state: "detached" });
    await ask("网页", "把我的昵称改成 Grimaud 并保存。");
    assert.equal(site.state.name, "Grimaud", "昵称改对了");
    console.log("✓ 真实模型操作网页");

    const file = await testDocument("待办\n买牛奶\n交电费\n");
    await openTextEdit(ui, file);
    await ask("文稿", "把“交电费”那一行改成“交电费（已完成）”，最后加一行“订机票”，然后存盘。别的内容不要动。");
    await until(async () => (await readFile(file, "utf8")).trim() === "待办\n买牛奶\n交电费（已完成）\n订机票", "文稿改对并存盘", 5000).catch(async (error) => {
      console.log("文件现在的内容：", JSON.stringify(await readFile(file, "utf8")));
      throw error;
    });
    console.log("✓ 真实模型操作 TextEdit");
  } finally {
    await close();
    site.close();
    await rm(data, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 }).catch(() => console.log("临时目录没删干净：", data));
  }
}

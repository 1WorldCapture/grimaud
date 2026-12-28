import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { lastText, computer, say, startFakeClaude, tool } from "./fake-claude.mjs";
import { idle, launch, send, until } from "./harness.mjs";

const sh = (file, ...args) => execFileSync(file, args, { encoding: "utf8" }).trim();

/** 当前在最前面的应用 */
const front = () => /"([^"]+)"/.exec(sh("lsappinfo", "info", "-only", "name", sh("lsappinfo", "front")).split("=").at(-1))?.[1];

const token = (body, pattern) => {
  const text = lastText(body);
  const snapshot = /snapshot_id=(\w+)/.exec(text)?.[1];
  const row = text.split("\n").find((line) => /\[\d+\]/.test(line) && pattern.test(line));
  assert.ok(snapshot && row, `窗口里没有 ${pattern}：\n${text.slice(0, 4000)}`);
  return `${snapshot}:${/\[(\d+)\]/.exec(row)[1]}`;
};

/** 在真的 Mac 上：TextEdit 在后台被操作，同时画面投进面板。 */
export async function run(shots) {
  const file = join(await mkdtemp(join(tmpdir(), "grimaud-")), "note.txt");
  await writeFile(file, "first line\n");
  sh("open", "-g", "-a", "TextEdit", file);

  const claude = await startFakeClaude();
  const { app, ui } = await launch(claude.url);
  try {
    const permissions = await ui.evaluate(() => window.grimaud.desktopPermissions(false));
    console.log("系统授权：", permissions);
    assert.deepEqual(permissions, { accessibility: true, screenRecording: true });

    await ui.locator(".dock-add").click();
    await ui.getByRole("tab", { name: "Mac 软件" }).click();
    await ui.getByLabel("搜索软件").fill("TextEdit");
    await ui.locator(".installed button", { hasText: "TextEdit" }).first().click();
    await ui.locator(".window-title", { hasText: "note.txt" }).waitFor();

    const frame = () =>
      ui.evaluate(() => {
        const video = document.querySelector(".live video");
        if (!video?.videoWidth) return null;
        const canvas = document.createElement("canvas");
        canvas.width = 160;
        canvas.height = 100;
        const context = canvas.getContext("2d");
        context.drawImage(video, 0, 0, 160, 100);
        const { data } = context.getImageData(0, 0, 160, 100);
        let hash = 0;
        const colors = new Set();
        for (let i = 0; i < data.length; i += 4) {
          const value = (data[i] << 16) | (data[i + 1] << 8) | data[i + 2];
          colors.add(value);
          hash = (hash * 31 + value) | 0;
        }
        return { width: video.videoWidth, height: video.videoHeight, colors: colors.size, hash };
      });
    const before = await until(async () => {
      const seen = await frame();
      return seen && seen.colors > 5 ? seen : null;
    }, "面板里有窗口画面").catch(async (error) => {
      const sources = await app.evaluate(({ desktopCapturer }) => desktopCapturer.getSources({ types: ["window"] }).then((all) => all.map(({ id, name }) => ({ id, name }))));
      console.log("可捕获的窗口：", sources, "面板：", await ui.locator(".panel").innerText());
      throw error;
    });
    console.log("✓ 窗口画面投进面板", before);

    // 用户在用别的软件
    sh("open", "-a", "Finder");
    await until(() => front() === "Finder" || front() === "访达", `Finder 在最前，现在是 ${front()}`);

    claude.play([
      [tool("read_window")],
      (body) => [tool("set_element_value", { element_token: token(body, /AXTextArea|text ?area/i), value: "written in background" })],
      [tool("read_window")],
      (body) => {
        assert.match(lastText(body), /written in background/);
        return [tool("invoke_menu", { path: ["File", "Save"] })];
      },
      (body) => {
        console.log("保存菜单：", lastText(body));
        return [computer("screenshot"), computer("left_click", { coordinate: [200, 120] }), computer("type", { text: "typed " }), computer("screenshot")];
      },
      (body) => {
        console.log("按坐标点击和输入：", lastText(body));
        return [tool("read_window")];
      },
      (body) => {
        console.log("最后的窗口内容：", lastText(body).slice(0, 1500));
        return [say("写好了")];
      },
    ]);
    await send(ui, "写点东西");
    await ui.getByRole("button", { name: "允许", exact: true }).click();

    // 整个过程里最前面的应用一直没变
    const fronts = new Set();
    const watch = setInterval(() => fronts.add(front()), 200);
    await ui.locator(".message.agent, .message.error").last().waitFor({ timeout: 60_000 });
    await idle(ui);
    clearInterval(watch);
    if (shots) {
      await ui.screenshot({ path: `${shots}/desktop.png` });
      sh("screencapture", "-x", `${shots}/desktop-screen.png`);
    }
    assert.equal(await ui.locator(".message.agent").last().innerText(), "写好了", await ui.locator(".messages").innerText());
    console.log("操作期间在最前面的应用：", [...fronts]);
    assert.equal(fronts.size, 1, "没有抢走焦点");

    const after = await until(async () => {
      const seen = await frame();
      return seen && seen.hash !== before.hash ? seen : null;
    }, "画面跟着变");
    console.log("✓ 后台写入，画面实时更新，焦点没被抢", after);
    console.log("磁盘上的文件：", JSON.stringify(await readFile(file, "utf8")));
  } finally {
    await app.close();
    claude.close();
  }
}

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { lastText, computer, say, startFakeClaude, tool } from "./fake-claude.mjs";
import { idle, launchBundle, send, until } from "./harness.mjs";

const sh = (file, ...args) => execFileSync(file, args, { encoding: "utf8" }).trim();

const TEXT_EDIT = "com.apple.TextEdit";

/** 当前在最前面的应用。用 bundle id，不受系统语言影响 */
const front = () => /"([\w.-]+)"\s*$/.exec(sh("lsappinfo", "info", "-only", "bundleid", sh("lsappinfo", "front")))?.[1];

/** TextEdit 的“存储”菜单跟着系统语言变 */
function saveMenu() {
  const language = /"?([a-zA-Z-]+)"?/.exec(sh("defaults", "read", "-g", "AppleLanguages").replace(/^\(\s*/, ""))?.[1] ?? "en";
  if (language.startsWith("zh-Hans")) return ["文件", "存储"];
  if (language.startsWith("zh")) return ["檔案", "儲存"];
  assert.ok(language.startsWith("en"), `测试还不认识系统语言 ${language} 的菜单`);
  return ["File", "Save"];
}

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
  const { ui, close } = await launchBundle(claude.url);
  try {
    const permissions = await ui.evaluate(() => window.grimaud.desktopPermissions(false));
    console.log("系统授权：", permissions);
    if (!permissions.accessibility || !permissions.screenRecording) await ui.evaluate(() => window.grimaud.desktopPermissions(true));
    assert.deepEqual(permissions, { accessibility: true, screenRecording: true }, "请给 Grimaud 授权后重跑");

    await ui.locator(".dock-add").click();
    await ui.getByRole("tab", { name: "Mac 软件" }).click();
    // 中文系统上它显示为“文本编辑”
    const name = await ui.evaluate(async (id) => (await window.grimaud.installedApps()).find((item) => item.bundleId === id)?.name, TEXT_EDIT);
    assert.ok(name, "软件列表里没有 TextEdit");
    await ui.getByLabel("搜索软件").fill(name);
    await ui.locator(".installed button", { has: ui.getByText(name, { exact: true }) }).first().click();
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
      console.log("面板：", await ui.locator(".panel").innerText());
      throw error;
    });
    console.log("✓ 窗口画面投进面板", before);

    // 用户在用别的软件
    sh("open", "-a", "Finder");
    await until(() => front() === "com.apple.finder", `Finder 在最前，现在是 ${front()}`);

    claude.play([
      [tool("read_window")],
      (body) => [tool("set_element_value", { element_token: token(body, /AXTextArea|text ?area/i), value: "written in background" })],
      [tool("read_window")],
      (body) => {
        assert.match(lastText(body), /written in background/);
        return [tool("invoke_menu", { path: saveMenu() })];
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
    const fronts = new Set([front()]);
    const watch = setInterval(() => fronts.add(front()), 200);
    await ui.locator(".message.agent, .message.error").last().waitFor({ timeout: 60_000 });
    await idle(ui);
    clearInterval(watch);
    if (shots) {
      await ui.screenshot({ path: `${shots}/desktop.png` });
      sh("screencapture", "-x", `${shots}/desktop-screen.png`);
    }
    console.log("操作期间在最前面的应用：", [...fronts]);
    claude.check();
    assert.equal(await ui.locator(".message.agent").last().innerText(), "写好了", await ui.locator(".messages").innerText());
    assert.deepEqual([...fronts], ["com.apple.finder"], "没有抢走焦点");

    const after = await until(async () => {
      const seen = await frame();
      return seen && seen.hash !== before.hash ? seen : null;
    }, "画面跟着变");
    console.log("✓ 后台写入，画面实时更新，焦点没被抢", after);
    await until(async () => (await readFile(file, "utf8")).startsWith("written in background"), "内容存进文件", 5000);
    console.log("✓ 后台用菜单存盘成功");
  } finally {
    await close();
    claude.close();
  }
}

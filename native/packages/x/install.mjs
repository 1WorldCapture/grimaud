// Manual installation for the bundled X files only. Never create apps or grant hosts.
import { lstatSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { extname, join } from "node:path";

// Mirror the local Markdown budget in src/agent/bot.rs, including personal skills.
function checkBudget(bot, files) {
  let bytes = files.reduce((total, file) => total + file.content.length, 0);
  const skills = join(bot, "skills");
  for (const entry of readdirSync(skills, { withFileTypes: true })) {
    let path = join(skills, entry.name);
    if (entry.isDirectory()) path = join(path, "SKILL.md");
    else if (!entry.isFile() || extname(path) !== ".md") continue;
    if (files.some(file => file.path === path)) continue;
    const info = lstatSync(path, { throwIfNoEntry: false });
    if (info?.isFile()) bytes += info.size;
  }
  if (bytes > 64 * 1024) throw Error("安装后助手指令和技能合计超过 64 KiB，请先精简");
}

function install([id, flag, data, ...rest]) {
  if (!/^[a-z0-9_-]+$/i.test(id ?? "") || /^(main|home)$/i.test(id) ||
      (flag !== undefined && (flag !== "--data" || !data || rest.length))) {
    throw Error("用法：node packages/x/install.mjs <应用 ID> [--data 测试数据目录]");
  }
  const home = homedir();
  const store = data ?? join(home, process.platform === "darwin" ? "Library/Application Support" : ".local/share", "com.grimaud.desktop");
  const root = data ? join(data, "bots") : join(home, ".grimaude", "bots");
  const manifest = JSON.parse(readFileSync(new URL("manifest.json", import.meta.url), "utf8"));
  const apps = JSON.parse(readFileSync(join(store, "apps.json"), "utf8"));
  const matches = apps.filter(item => item.id.toLowerCase() === id.toLowerCase());
  const [app] = matches;
  if (matches.length !== 1 || app.id !== id || app.kind !== "web" || new URL(app.url).origin !== new URL(manifest.application.url).origin) {
    throw Error("只能安装到已有的 https://x.com 网页应用，请核对应用 ID");
  }
  const bot = join(root, id);
  for (const dir of [root, bot, join(bot, "skills")]) {
    if (!lstatSync(dir, { throwIfNoEntry: false })?.isDirectory()) {
      throw Error(`需要已有的普通目录，不能使用符号链接：${dir}`);
    }
  }

  // Check all collisions before writing. Repeating the same installation is harmless.
  const files = [manifest.instructions, ...manifest.skills].map(name => {
    if (name !== "AGENT.md" && !/^skills\/[a-z0-9-]+\.md$/.test(name)) throw Error(`不支持的文件名：${name}`);
    const content = readFileSync(new URL(name, import.meta.url));
    const path = join(bot, name);
    const existing = lstatSync(path, { throwIfNoEntry: false });
    if (existing && (!existing.isFile() || !content.equals(readFileSync(path)))) {
      throw Error(`已有不同的文件，请先人工核对：${path}`);
    }
    return { path, content, existing };
  });
  checkBudget(bot, files);
  for (const { path, content, existing } of files) {
    if (!existing) writeFileSync(path, content, { flag: "wx", mode: 0o600 });
  }
  console.log(`已安装 ${manifest.name} ${manifest.version}，下一轮对话生效。目录为 ${bot}`);
}

try {
  install(process.argv.slice(2));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}

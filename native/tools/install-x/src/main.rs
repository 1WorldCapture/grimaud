//! Manual installation into an existing X bot. No access to the agent runtime.
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use url::Url;

const FILES: &[(&str, &str)] = &[
    ("AGENT.md", include_str!("../../../packages/x/AGENT.md")),
    ("skills/x-search.md", include_str!("../../../packages/x/skills/x-search.md")),
    ("skills/x-read.md", include_str!("../../../packages/x/skills/x-read.md")),
    ("skills/x-publish.md", include_str!("../../../packages/x/skills/x-publish.md")),
];

#[derive(Deserialize)]
struct App {
    id: String,
    name: String,
    kind: String,
    url: Option<String>,
}

impl App {
    fn is_x(&self) -> bool {
        self.kind == "web"
            && self
                .url
                .as_deref()
                .and_then(|s| Url::parse(s).ok())
                .is_some_and(|url| url.scheme() == "https" && url.host_str() == Some("x.com") && url.port().is_none())
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (target, data, bots) = match args.as_slice() {
        [target] => {
            let home = std::env::home_dir().context("找不到用户目录")?;
            let base = if cfg!(target_os = "macos") { "Library/Application Support" } else { ".local/share" };
            (target, home.join(base).join("com.grimaud.desktop"), home.join(".grimaude/bots"))
        }
        [target, flag, dir] if flag == "--data" && !dir.is_empty() => {
            let data = PathBuf::from(dir);
            (target, data.clone(), data.join("bots"))
        }
        _ => bail!("用法：install-x <应用 ID 或 --list> [--data 测试数据目录]"),
    };
    let path = data.join("apps.json");
    let apps: Vec<App> = serde_json::from_slice(&fs::read(&path).with_context(|| format!("读取 {}", path.display()))?)?;
    if target == "--list" {
        for app in apps.iter().filter(|a| a.is_x()) {
            println!("{}  {}", app.id, app.name);
        }
        return Ok(());
    }
    install(&apps, &bots, target)?;
    println!("已安装 X Package，下一轮对话生效。目录为 {}", bots.join(target).display());
    Ok(())
}

fn install(apps: &[App], bots: &Path, id: &str) -> Result<()> {
    let mut matches = apps.iter().filter(|a| a.id.eq_ignore_ascii_case(id));
    ensure!(
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && !id.eq_ignore_ascii_case("main")
            && !id.eq_ignore_ascii_case("home")
            && matches.next().is_some_and(|a| a.id == id && a.is_x())
            && matches.next().is_none(),
        "只能安装到已有的 https://x.com 网页应用，请核对应用 ID"
    );
    let bot = bots.join(id);
    let skills = bot.join("skills");
    for dir in [bots, &bot, &skills] {
        ensure!(
            dir.symlink_metadata().is_ok_and(|m| m.is_dir()),
            "需要已有的普通目录，不能使用符号链接：{}",
            dir.display()
        );
    }

    // Check every conflict and the runtime budget before creating any file.
    let mut missing = Vec::new();
    for &(name, content) in FILES {
        let path = bot.join(name);
        match path.symlink_metadata() {
            Ok(m) if m.is_file() && m.len() == content.len() as u64 && fs::read(&path)? == content.as_bytes() => {}
            Ok(_) => bail!("已有不同的文件，请先人工核对：{}", path.display()),
            Err(e) if e.kind() == ErrorKind::NotFound => missing.push((path, content)),
            Err(e) => return Err(e.into()),
        }
    }
    check_budget(&bot)?;
    for (path, content) in missing {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)?.write_all(content.as_bytes())?;
    }
    Ok(())
}

// Match the Markdown files loaded by src/agent/bot.rs.
fn check_budget(bot: &Path) -> Result<()> {
    let mut bytes: u64 = FILES.iter().map(|(_, text)| text.len() as u64).sum();
    for entry in fs::read_dir(bot.join("skills"))? {
        let entry = entry?;
        let mut path = entry.path();
        if entry.file_type()?.is_dir() {
            path.push("SKILL.md");
        } else if path.extension().is_none_or(|ext| ext != "md") || FILES.iter().any(|(name, _)| bot.join(name) == path)
        {
            continue;
        }
        match path.symlink_metadata() {
            Ok(m) if m.is_file() => bytes += m.len(),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    ensure!(bytes <= 64 * 1024, "安装后助手指令和技能合计超过 64 KiB，请先精简");
    Ok(())
}

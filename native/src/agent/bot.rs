//! A bot owns its application binding and local instructions, independently of Codex.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};

use super::{home, memory, models, page, prompt, runtime::Context, window};
use crate::store::{App, Store, Surface};

const MAX_LOCAL_BYTES: usize = 64 * 1024;

#[derive(Clone)]
enum Role {
    Main,
    Application(App),
}

#[derive(Clone)]
pub(super) struct Bot {
    role: Role,
    pub workspace: PathBuf,
}

impl Bot {
    pub fn main(store: &Store) -> Self {
        Self { role: Role::Main, workspace: store.home_dir() }
    }

    pub fn application(store: &Store, app: App) -> Self {
        Self { workspace: store.bot_dir(&app.id), role: Role::Application(app) }
    }

    pub fn model_target(&self) -> &str {
        match &self.role {
            Role::Main => models::HOME,
            Role::Application(app) => &app.id,
        }
    }

    pub fn name(&self) -> &str {
        match &self.role {
            Role::Main => "主助手",
            Role::Application(app) => &app.name,
        }
    }

    pub fn context(&self, vision: bool) -> Result<Context> {
        let (mut instructions, definitions) = match &self.role {
            Role::Main => (prompt::home_prompt(), home::definitions()),
            Role::Application(app) => {
                let definitions = match app.surface {
                    Surface::Web { .. } => page::definitions(),
                    Surface::Desktop(_) => window::definitions(),
                };
                (prompt::application_prompt(app, vision), definitions)
            }
        };
        append_local(&self.workspace, &mut instructions)?;
        let tools = definitions.into_iter().chain(memory::definitions()).filter(|def| vision || !def.needs_vision).collect();
        Ok(Context { instructions, tools, state: self.workspace.clone() })
    }
}

// Load only explicitly supported Markdown files. Never scan memory, logs or parent directories.
fn append_local(root: &Path, prompt: &mut String) -> Result<()> {
    ensure!(!root.is_symlink(), "助手目录不能是符号链接");
    let mut remaining = MAX_LOCAL_BYTES;
    append_file(&root.join("AGENT.md"), "助手指令", prompt, &mut remaining)?;
    let skills = root.join("skills");
    ensure!(!skills.is_symlink(), "技能目录不能是符号链接");
    let entries = match fs::read_dir(&skills) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("读取 {}", skills.display())),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            files.push(path.join("SKILL.md"));
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "md") {
            files.push(path);
        }
    }
    files.sort();
    for file in files {
        append_file(&file, "技能", prompt, &mut remaining)?;
    }
    Ok(())
}

fn append_file(path: &Path, label: &str, prompt: &mut String, remaining: &mut usize) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) if !info.is_file() => return Ok(()),
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("读取 {}", path.display())),
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(*remaining as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= *remaining, "助手指令和技能合计超过 64 KiB，请精简后重试");
    *remaining -= bytes.len();
    let text = std::str::from_utf8(&bytes).with_context(|| format!("{} 需要使用 UTF-8 编码", path.display()))?.trim();
    if !text.is_empty() {
        prompt.push_str(&format!("\n\n## {label}\n{text}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DesktopApp;

    #[test]
    fn bots_share_the_runtime_but_keep_separate_tools_and_history() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path()).unwrap();
        let web = store.add_web("https://example.org", "网站").unwrap();
        let desktop = store.add_desktop("编辑器", DesktopApp::default()).unwrap();
        let main = Bot::main(&store).context(false).unwrap();
        let web = Bot::application(&store, web);
        let desktop = Bot::application(&store, desktop).context(false).unwrap();
        let text = web.context(false).unwrap();
        let has = |context: &Context, name: &str| context.tools.iter().any(|t| t.name == name);
        assert!(main.instructions.contains("# 添加应用"));
        assert!(has(&main, "list_apps") && !has(&main, "read_page") && !has(&main, "read_window"));
        assert!(has(&text, "read_page") && !has(&text, "list_apps") && !has(&text, "screenshot"));
        assert!(has(&web.context(true).unwrap(), "screenshot"));
        assert!(has(&desktop, "read_window") && !has(&desktop, "read_page") && !has(&desktop, "list_apps"));
        assert_ne!(main.state, text.state);
        assert_ne!(text.state, desktop.state);
        assert_eq!(text.instructions, web.context(false).unwrap().instructions);
    }

    #[test]
    fn only_local_instructions_and_skills_are_loaded_in_stable_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut text = String::new();
        append_local(root, &mut text).unwrap();
        assert!(text.is_empty());
        fs::create_dir_all(root.join("skills/a")).unwrap();
        fs::write(root.join("AGENT.md"), "身份").unwrap();
        fs::write(root.join("skills/z.md"), "后一个").unwrap();
        fs::write(root.join("skills/a/SKILL.md"), "前一个").unwrap();
        fs::write(root.join("skills/a/notes.md"), "不要加载").unwrap();
        fs::write(root.join("notes.md"), "不要加载").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("notes.md"), root.join("skills/link.md")).unwrap();
            std::os::unix::fs::symlink(root, root.join("skills/link")).unwrap();
        }
        append_local(root, &mut text).unwrap();
        assert!(text.find("身份").unwrap() < text.find("前一个").unwrap());
        assert!(text.find("前一个").unwrap() < text.find("后一个").unwrap());
        assert!(!text.contains("不要加载"));
        fs::write(root.join("skills/z.md"), vec![b'a'; MAX_LOCAL_BYTES]).unwrap();
        assert!(append_local(root, &mut String::new()).is_err());
    }
}

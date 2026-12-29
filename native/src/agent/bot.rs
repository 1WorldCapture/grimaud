//! A bot owns its application binding and local instructions, independently of Codex.

use std::path::PathBuf;

use anyhow::{Result, ensure};

use super::{home, memory, models, page, prompt, runtime::Context, window};
use crate::store::{App, Store, Surface};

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
        let root = &self.workspace;
        ensure!(
            !root.is_symlink() && !root.join(".agents").is_symlink() && !root.join(".agents/skills").is_symlink(),
            "助手或技能目录不能是符号链接"
        );
        if matches!(self.role, Role::Main) {
            let dir = root.join(".agents/skills/add-app");
            ensure!(!dir.is_symlink(), "技能目录不能是符号链接");
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("SKILL.md");
            if !path.try_exists()? {
                use std::io::Write;
                std::fs::File::create_new(path)?.write_all(prompt::ADD_APP.as_bytes())?;
            }
        }
        let (instructions, definitions) = match &self.role {
            Role::Main => (prompt::home_prompt(), home::definitions()),
            Role::Application(app) => {
                let definitions = match app.surface {
                    Surface::Web { .. } => page::definitions(),
                    Surface::Desktop(_) => window::definitions(),
                };
                (prompt::application_prompt(app, vision), definitions)
            }
        };

        let tools = definitions.into_iter().chain(memory::definitions()).collect();
        Ok(Context { instructions, tools, state: self.workspace.clone() })
    }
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
        assert!(!main.instructions.contains("# 添加应用"));
        assert!(main.state.join(".agents/skills/add-app/SKILL.md").is_file());
        assert!(has(&main, "list_apps") && !has(&main, "read_page") && !has(&main, "read_window"));
        assert!(has(&text, "read_page") && !has(&text, "list_apps") && text.tools.iter().any(|t| t.name == "screenshot" && t.needs_vision));
        assert!(has(&web.context(true).unwrap(), "screenshot"));
        assert!(has(&desktop, "read_window") && !has(&desktop, "read_page") && !has(&desktop, "list_apps"));
        assert_ne!(main.state, text.state);
        assert_ne!(text.state, desktop.state);
        assert_eq!(text.instructions, web.context(false).unwrap().instructions);
    }
}

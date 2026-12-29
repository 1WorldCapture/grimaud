//! 存在本机的应用列表和界面布局。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use url::Url;

use crate::dock::{Dock, Place};
use crate::policy::{host_of, parse_web_url};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub surface: Surface,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum Surface {
    Web {
        url: String,
        /// 用户额外允许这个应用的 agent 操作的主机
        #[serde(default)]
        allowed_hosts: Vec<String>,
    },
    Desktop(DesktopApp),
}

/// 怎么找到并打开一个桌面软件
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopApp {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch_path: Option<String>,
}

impl DesktopApp {
    /// 更新或移动位置后还是同一个软件，所以有 bundle id 时只看它
    fn is_same(&self, other: &Self) -> bool {
        if self.bundle_id.is_some() { self.bundle_id == other.bundle_id } else { self == other }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// 用户自己拖过的宽度；没拖过就随窗口变
    pub chat_width: Option<f32>,
    pub chat_collapsed: bool,
}

impl Layout {
    pub fn clamp(width: f32) -> f32 {
        width.clamp(260., 640.).round()
    }

    pub fn chat_width(&self, window: f32) -> f32 {
        self.chat_width.unwrap_or_else(|| (window * 0.22).clamp(280., 360.).round())
    }
}

pub struct Store {
    root: PathBuf,
    bots: PathBuf,
    apps: Vec<App>,
    dock: Dock,
    pub layout: Layout,
}

impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_with_bots(root, root.join("bots"))
    }

    pub fn open_with_bots(root: &Path, bots: PathBuf) -> Result<Self> {
        let apps: Vec<App> = read_json(&root.join("apps.json"))?;
        // IDs address private workspaces, including on case-insensitive volumes.
        let mut ids = std::collections::HashSet::from(["main".to_owned(), "home".to_owned()]);
        for app in &apps {
            let id = &app.id;
            if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
                || !ids.insert(id.to_ascii_lowercase())
            {
                bail!("应用标识无效或重复：{id}");
            }
        }
        // 布局坏了用默认的就行，不值得拦住启动
        let layout: Layout = read_json(&root.join("layout.json")).unwrap_or_default();
        // 早先的版本会把默认的 360 也存下来，那不是用户选的
        let chat_width = layout.chat_width.filter(|width| *width != 360.).map(Layout::clamp);
        let mut dock: Dock = read_json(&root.join("dock.json")).unwrap_or_default();
        dock.sync(apps.iter().map(|app| app.id.as_str()));
        let store = Self { root: root.into(), bots, apps, dock, layout: Layout { chat_width, ..layout } };
        // A broken local workspace must not prevent opening the other apps.
        let apps = store.apps.iter().map(|app| (app.id.as_str(), matches!(app.surface, Surface::Web { .. })));
        for (id, web) in std::iter::once(("main", false)).chain(apps) {
            if let Err(error) = store.prepare_bot(id, web) {
                tracing::warn!("无法准备助手目录：{error:#}");
            }
        }
        Ok(store)
    }

    pub fn codex_home(&self) -> PathBuf {
        self.bots.with_file_name("codex")
    }

    pub fn bot_dir(&self, id: &str) -> PathBuf {
        self.bots.join(id)
    }

    fn prepare_bot(&self, id: &str, web: bool) -> Result<()> {
        let dir = self.bot_dir(id);
        if dir.is_symlink() || dir.join("skills").is_symlink() || dir.join(".agents").is_symlink() || dir.join(".agents/skills").is_symlink() {
            bail!("助手目录不能是符号链接：{}", dir.display());
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(dir.join(".agents/skills"))?;
        if web {
            let skill = dir.join(".agents/skills/agent-browser");
            if skill.is_symlink() {
                bail!("浏览器技能目录不能是符号链接");
            }
            builder.create(&skill)?;
            let file = skill.join("SKILL.md");
            if file.is_symlink() {
                bail!("浏览器技能不能是符号链接");
            }
            if !file.try_exists()? {
                use std::io::Write;
                let mut draft = tempfile::NamedTempFile::new_in(&skill)?;
                draft.write_all(include_bytes!("../vendor/agent-browser/SKILL.md"))?;
                draft.persist_noclobber(file)?;
            }
        }
        builder.create(dir.join("skills")).with_context(|| format!("创建助手目录 {}", dir.display()))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dock(&self) -> &Dock {
        &self.dock
    }

    fn save_dock(&self) -> Result<()> {
        write_json(&self.root.join("dock.json"), &self.dock)
    }

    /// 移动应用栏里的应用或组。新建了组时返回它的 id
    pub fn place(&mut self, id: &str, place: &Place) -> Result<Option<String>> {
        let name = match place {
            Place::Into(target) => self.shared_name([id, target]),
            _ => None,
        };
        let created = self.dock.place(id, place, || name.unwrap_or_else(|| "新的组".into()));
        self.save_dock()?;
        Ok(created)
    }

    /// 两个应用是同一家网站时，用网站的名字给组起名，例如 mail.google.com 和 calendar.google.com 叫 Google
    fn shared_name(&self, ids: [&str; 2]) -> Option<String> {
        let site = |id: &str| {
            let Surface::Web { url, .. } = &self.get(id)?.surface else { return None };
            let host = host_of(url)?;
            let (rest, end) = host.rsplit_once('.')?;
            let name = rest.rsplit('.').next()?;
            // 短的多半是 co.uk、com.cn 这种后缀，不是名字
            (name.len() > 3 && end.parse::<u8>().is_err()).then(|| name.to_string())
        };
        let name = site(ids[0]).filter(|name| site(ids[1]).as_ref() == Some(name))?;
        Some(name[..1].to_uppercase() + &name[1..])
    }

    pub fn toggle_group(&mut self, id: &str) -> Result<()> {
        let group = self.dock.group_mut(id).context("没有这个组")?;
        group.open = !group.open;
        self.save_dock()
    }

    pub fn rename_group(&mut self, id: &str, name: &str) -> Result<()> {
        let group = self.dock.group_mut(id).context("没有这个组")?;
        if !name.trim().is_empty() {
            group.name = name.trim().into();
        }
        self.save_dock()
    }

    pub fn dissolve_group(&mut self, id: &str) -> Result<()> {
        self.dock.dissolve(id);
        self.save_dock()
    }

    fn icon_file(&self, id: &str) -> PathBuf {
        self.app_dir(id).join("icon.png")
    }

    pub fn icon(&self, id: &str) -> Option<Vec<u8>> {
        std::fs::read(self.icon_file(id)).ok()
    }

    pub fn save_icon(&self, id: &str, png: &[u8]) -> Result<()> {
        let file = self.icon_file(id);
        std::fs::create_dir_all(self.app_dir(id))?;
        std::fs::write(&file, png).with_context(|| format!("写入 {}", file.display()))
    }

    pub fn apps(&self) -> &[App] {
        &self.apps
    }

    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.id == id)
    }

    /// Application assets and web previews stay with the browser profile.
    pub fn app_dir(&self, id: &str) -> PathBuf {
        self.root.join("apps").join(id)
    }

    /// Main uses the same workspace layout as every application bot.
    pub fn home_dir(&self) -> PathBuf {
        self.bot_dir("main")
    }

    /// 这个网址能不能添加，能就返回整理好的网址
    pub fn check_web(&self, url: &str) -> Result<Url> {
        let Some(url) = parse_web_url(url) else { bail!("网址不对，只支持 http 或 https") };
        let same = |app: &App| matches!(&app.surface, Surface::Web { url: old, .. } if *old == url.as_str());
        self.refuse_twice(same)?;
        Ok(url)
    }

    pub fn add_web(&mut self, url: &str, name: &str) -> Result<App> {
        let url = self.check_web(url)?;
        let host = url.host_str().unwrap_or_default();
        let name = match name.trim() {
            "" => host.strip_prefix("www.").unwrap_or(host),
            name => name,
        };
        self.add(name, Surface::Web { url: url.to_string(), allowed_hosts: vec![] })
    }

    pub fn add_desktop(&mut self, name: &str, target: DesktopApp) -> Result<App> {
        self.refuse_twice(|app| matches!(&app.surface, Surface::Desktop(old) if old.is_same(&target)))?;
        self.add(name, Surface::Desktop(target))
    }

    fn refuse_twice(&self, same: impl Fn(&App) -> bool) -> Result<()> {
        match self.apps.iter().find(|app| same(app)) {
            Some(app) => bail!("应用栏里已经有它了，叫「{}」", app.name),
            None => Ok(()),
        }
    }

    fn add(&mut self, name: &str, surface: Surface) -> Result<App> {
        let app = App { id: uuid::Uuid::new_v4().to_string(), name: name.into(), surface };
        self.prepare_bot(&app.id, matches!(app.surface, Surface::Web { .. }))?;
        self.apps.push(app.clone());
        self.sync_dock();
        self.save_apps()?;
        Ok(app)
    }

    fn sync_dock(&mut self) {
        self.dock.sync(self.apps.iter().map(|app| app.id.as_str()));
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        // id 会拼进要删除的路径，只认列表里有的
        let Some(index) = self.apps.iter().position(|app| app.id == id) else { bail!("应用不存在") };
        crate::agent::forget_thread(&self.bot_dir(id))?;
        let app = self.apps.remove(index);
        self.sync_dock();
        self.save_apps()?;
        for dir in [self.app_dir(&app.id), self.bot_dir(&app.id)] {
            if dir.try_exists()? {
                std::fs::remove_dir_all(&dir).with_context(|| format!("删除 {}", dir.display()))?;
            }
        }
        Ok(())
    }

    /// 记住用户允许这个应用的 agent 去的网站
    pub fn allow_host(&mut self, id: &str, host: &str) -> Result<()> {
        let app = self.apps.iter_mut().find(|app| app.id == id).context("应用不存在")?;
        let Surface::Web { allowed_hosts, .. } = &mut app.surface else { bail!("这不是网页") };
        if !allowed_hosts.iter().any(|item| item == host) {
            allowed_hosts.push(host.into());
        }
        self.save_apps()
    }

    fn save_apps(&self) -> Result<()> {
        write_json(&self.root.join("apps.json"), &self.apps)?;
        self.save_dock()
    }

    pub fn save_layout(&self) -> Result<()> {
        write_json(&self.root.join("layout.json"), &self.layout)
    }
}

/// 没有文件时用默认值；文件坏了要报错，不能当成空的再盖掉。
pub fn read_json<T: DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("{} 的内容坏了", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(error).with_context(|| format!("读取 {}", path.display())),
    }
}

/// 先写临时文件再改名，中途退出不会留下半个文件。
pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let draft = path.with_extension("json.tmp");
    std::fs::write(&draft, serde_json::to_vec(value)?)?;
    std::fs::rename(&draft, path).with_context(|| format!("保存 {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("grimaud-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn apps_survive_a_restart() {
        let root = temp();
        let mut store = Store::open(&root).unwrap();
        let mail = store.add_web("mail.test", "").unwrap();
        let docs = store.add_web("https://www.docs.test/a", "文档").unwrap();
        assert_eq!((mail.name.as_str(), docs.name.as_str()), ("mail.test", "文档"));
        std::fs::create_dir_all(store.bot_dir(&mail.id).join("memory")).unwrap();
        store.remove(&mail.id).unwrap();
        assert!(!store.app_dir(&mail.id).exists());
        assert!(!store.bot_dir(&mail.id).exists());
        assert!(store.remove("../..").is_err());
        assert!(store.add_web("www.docs.test/a", "又一个").unwrap_err().to_string().contains("文档"));
        store.allow_host(&docs.id, "drive.test").unwrap();
        let apps = Store::open(&root).unwrap().apps;
        assert_eq!((apps.len(), &apps[0].id), (1, &docs.id));
        let Surface::Web { allowed_hosts, .. } = &apps[0].surface else { panic!() };
        assert_eq!(allowed_hosts, &["drive.test"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bot_workspaces_survive_restart_without_automatic_migration() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let bots = root.path().join("bots");
        let mut store = Store::open_with_bots(&data, bots.clone()).unwrap();
        let mail = store.add_web("mail.test", "").unwrap();
        let state = store.bot_dir(&mail.id);
        assert_eq!(store.home_dir(), bots.join("main"));
        write_json(&store.app_dir(&mail.id).join("transcript.json"), &["旧目录"]).unwrap();
        write_json(&state.join("transcript.json"), &["原来的对话"]).unwrap();
        let mut reopened = Store::open_with_bots(&data, bots.clone()).unwrap();
        let workspace = bots.join(&mail.id);
        assert!(workspace.join("skills").is_dir());
        assert_eq!(read_json::<Vec<String>>(&state.join("transcript.json")).unwrap(), ["原来的对话"]);
        std::fs::write(workspace.join("AGENT.md"), "助手指令").unwrap();
        reopened.remove(&mail.id).unwrap();
        assert!(!workspace.exists());
        assert!(bots.join("main/skills").is_dir());
    }

    #[test]
    fn browser_skill_is_provisioned_only_for_web_bots_and_preserves_edits() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path()).unwrap();
        let web = store.add_web("example.org", "网站").unwrap();
        let desktop = store.add_desktop("编辑器", DesktopApp::default()).unwrap();
        let path = |id: &str| store.bot_dir(id).join(".agents/skills/agent-browser/SKILL.md");
        let official = include_str!("../vendor/agent-browser/SKILL.md");
        assert_eq!(std::fs::read_to_string(path(&web.id)).unwrap(), official);
        assert!(!path(&desktop.id).exists() && !path("main").exists());
        std::fs::remove_file(path(&web.id)).unwrap();
        Store::open(root.path()).unwrap();
        assert_eq!(std::fs::read_to_string(path(&web.id)).unwrap(), official);
        std::fs::write(path(&web.id), "custom").unwrap();
        Store::open(root.path()).unwrap();
        assert_eq!(std::fs::read_to_string(path(&web.id)).unwrap(), "custom");
    }

    #[test]
    fn app_ids_cannot_escape_or_alias_another_bot() {
        let root = tempfile::tempdir().unwrap();
        for ids in [vec!["../outside"], vec!["Main"], vec!["a", "A"]] {
            let apps: Vec<_> = ids.into_iter().map(|id| App {
                id: id.into(), name: id.into(), surface: Surface::Desktop(DesktopApp::default()),
            }).collect();
            write_json(&root.path().join("apps.json"), &apps).unwrap();
            assert!(Store::open(root.path()).is_err());
        }
    }

    #[test]
    fn reads_the_list_the_electron_version_wrote() {
        let old = r#"[{"kind":"web","id":"1","name":"Gmail","url":"https://mail.google.com/","allowedHosts":["a.test"]},
            {"kind":"desktop","id":"2","name":"文本编辑","bundleId":"com.apple.TextEdit"}]"#;
        let apps: Vec<App> = serde_json::from_str(old).unwrap();
        assert_eq!(apps[0].surface, Surface::Web { url: "https://mail.google.com/".into(), allowed_hosts: vec!["a.test".into()] });
        let target = DesktopApp { bundle_id: Some("com.apple.TextEdit".into()), launch_path: None };
        assert_eq!(apps[1].surface, Surface::Desktop(target));
    }

    #[test]
    fn a_damaged_list_is_reported_not_replaced() {
        let root = temp();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("apps.json"), "[{").unwrap();
        assert!(Store::open(&root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}

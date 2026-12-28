//! 存在本机的应用列表和界面布局。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::policy::parse_web_url;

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
}

impl App {
    pub fn url(&self) -> &str {
        let Surface::Web { url, .. } = &self.surface;
        url
    }

    pub fn allowed_hosts(&self) -> &[String] {
        let Surface::Web { allowed_hosts, .. } = &self.surface;
        allowed_hosts
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub chat_width: f32,
    pub chat_collapsed: bool,
}

impl Layout {
    pub const DEFAULT_WIDTH: f32 = 360.;

    pub fn clamp(width: f32) -> f32 {
        width.clamp(260., 640.).round()
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self { chat_width: Self::DEFAULT_WIDTH, chat_collapsed: false }
    }
}

pub struct Store {
    root: PathBuf,
    apps: Vec<App>,
    pub layout: Layout,
}

impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        let apps = read_json(&root.join("apps.json"))?;
        // 布局坏了用默认的就行，不值得拦住启动
        let layout: Layout = read_json(&root.join("layout.json")).unwrap_or_default();
        let layout = Layout { chat_width: Layout::clamp(layout.chat_width), ..layout };
        Ok(Self { root: root.into(), apps, layout })
    }

    pub fn apps(&self) -> &[App] {
        &self.apps
    }

    pub fn get(&self, id: &str) -> Option<&App> {
        self.apps.iter().find(|app| app.id == id)
    }

    /// 每个应用自己的目录：对话、记忆和技能都在里面
    pub fn app_dir(&self, id: &str) -> PathBuf {
        self.root.join("apps").join(id)
    }

    pub fn add_web(&mut self, url: &str, name: &str) -> Result<App> {
        let Some(url) = parse_web_url(url) else { bail!("网址不对，只支持 http 或 https") };
        let host = url.host_str().unwrap_or_default();
        let name = match name.trim() {
            "" => host.strip_prefix("www.").unwrap_or(host),
            name => name,
        };
        let app = App {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            surface: Surface::Web { url: url.to_string(), allowed_hosts: vec![] },
        };
        self.apps.push(app.clone());
        self.save_apps()?;
        Ok(app)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        // id 会拼进要删除的路径，只认列表里有的
        let Some(index) = self.apps.iter().position(|app| app.id == id) else { bail!("应用不存在") };
        let app = self.apps.remove(index);
        self.save_apps()?;
        let dir = self.app_dir(&app.id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).with_context(|| format!("删除 {}", dir.display()))?;
        }
        Ok(())
    }

    /// 记住用户允许这个应用的 agent 去的网站
    pub fn allow_host(&mut self, id: &str, host: &str) -> Result<()> {
        let Some(app) = self.apps.iter_mut().find(|app| app.id == id) else { bail!("应用不存在") };
        let Surface::Web { allowed_hosts, .. } = &mut app.surface;
        if !allowed_hosts.iter().any(|item| item == host) {
            allowed_hosts.push(host.into());
        }
        self.save_apps()
    }

    fn save_apps(&self) -> Result<()> {
        write_json(&self.root.join("apps.json"), &self.apps)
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
        std::fs::create_dir_all(store.app_dir(&mail.id).join("memory")).unwrap();
        store.remove(&mail.id).unwrap();
        assert!(!store.app_dir(&mail.id).exists());
        assert!(store.remove("../..").is_err());
        store.allow_host(&docs.id, "drive.test").unwrap();
        let apps = Store::open(&root).unwrap().apps;
        assert_eq!((apps.len(), &apps[0].id), (1, &docs.id));
        assert_eq!(apps[0].allowed_hosts(), ["drive.test"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_the_list_the_electron_version_wrote() {
        let old = r#"[{"kind":"web","id":"1","name":"Gmail","url":"https://mail.google.com/","allowedHosts":["a.test"]}]"#;
        let apps: Vec<App> = serde_json::from_str(old).unwrap();
        assert_eq!(apps[0].surface, Surface::Web { url: "https://mail.google.com/".into(), allowed_hosts: vec!["a.test".into()] });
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

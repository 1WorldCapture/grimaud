//! Per-app navigation state. Never change the configured home or agent permissions.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui_web::WebView;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::store::{Store, Surface, read_json};

const RECORD: &str = "web-session.json";
const PRELOAD_LIMIT: usize = 3;

#[derive(Default, Deserialize, Serialize)]
struct Record {
    #[serde(default)]
    no_preview: bool,
    selected: Option<SystemTime>,
    url: Option<String>,
}

pub struct WebSession {
    dir: PathBuf,
    record: Record,
}

pub fn recent(store: &Store) -> Vec<String> {
    let mut apps: Vec<_> = store
        .apps()
        .iter()
        .filter_map(|app| {
            let Surface::Web { url, .. } = &app.surface else { return None };
            let session = WebSession::open(store.app_dir(&app.id), url);
            session.record.url.as_ref()?;
            Some((session.record.selected?, app.id.clone()))
        })
        .collect();
    apps.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    apps.into_iter().take(PRELOAD_LIMIT).map(|(_, id)| id).collect()
}

impl WebSession {
    pub fn open(dir: PathBuf, home: &str) -> Self {
        let mut record: Record = read_json(&dir.join(RECORD)).unwrap_or_default();
        record.url = record.url.filter(|url| restorable(home, url));
        Self { dir, record }
    }

    pub fn start<'a>(&'a self, home: &'a str) -> &'a str {
        self.record.url.as_deref().unwrap_or(home)
    }

    pub fn preview_enabled(&self) -> bool {
        !self.record.no_preview
    }

    pub fn toggle_preview(&mut self) {
        self.record.no_preview = !self.record.no_preview;
        self.clear_preview();
        self.save();
    }

    pub fn preview_path(&self, url: &str) -> Option<PathBuf> {
        (self.preview_enabled() && self.record.url.as_deref() == Some(url)).then(|| self.dir.join("web-preview.jpg"))
    }

    fn clear_preview(&self) {
        if let Err(error) = std::fs::remove_file(self.dir.join("web-preview.jpg"))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("没能删除网页快照：{error}");
        }
    }

    pub fn selected(&mut self) {
        self.record.selected = Some(SystemTime::now());
        self.save();
    }

    pub fn remember(&mut self, home: &str, view: &WebView) {
        if view.is_loading() || view.failure().is_some() {
            return;
        }
        let url = view.url();
        let next = (view.can_restore() && restorable(home, &url)).then_some(url);
        if self.record.url != next {
            self.clear_preview();
            self.record.url = next;
            self.save();
        }
    }

    fn save(&self) {
        let result =
            std::fs::create_dir_all(&self.dir).and_then(|_| write_private(&self.dir.join(RECORD), &serde_json::to_vec(&self.record)?));
        if let Err(error) = result {
            tracing::warn!("没能保存网页位置：{error}");
        }
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut draft = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    draft.write_all(bytes)?;
    draft.persist(path)?;
    Ok(())
}

fn restorable(home: &str, url: &str) -> bool {
    let (Ok(home), Ok(url)) = (Url::parse(home), Url::parse(url)) else { return false };
    if !matches!(url.scheme(), "http" | "https")
        || url.origin() != home.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.as_str().len() > 8192
    {
        return false;
    }
    let sensitive = |query: &str| {
        url::form_urlencoded::parse(query.as_bytes()).any(|(key, _)| {
            let k = key.to_ascii_lowercase();
            k.contains("token")
                || k.contains("password")
                || k.contains("signature")
                || matches!(k.as_str(), "code" | "state" | "key" | "api_key" | "secret" | "ticket" | "samlresponse" | "sig")
        })
    };
    let fragment = url.fragment().unwrap_or_default();
    let transient = |path: &str| {
        path.split('/').any(|s| {
            matches!(
                s.to_ascii_lowercase().as_str(),
                "oauth"
                    | "oauth2"
                    | "auth"
                    | "callback"
                    | "login"
                    | "signin"
                    | "sign-in"
                    | "logout"
                    | "signout"
                    | "sign-out"
                    | "authorize"
                    | "reset-password"
                    | "sso"
                    | "checkout"
                    | "unsubscribe"
            )
        })
    };
    !transient(url.path())
        && !sensitive(url.query().unwrap_or_default())
        && !transient(fragment.split('?').next().unwrap_or_default())
        && !sensitive(fragment.rsplit_once('?').map_or(fragment, |(_, query)| query))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_only_safe_same_origin_routes() {
        let home = "https://app.example.org/";
        for url in ["https://app.example.org/doc/17?tab=2", "https://app.example.org/#/inbox/1"] {
            assert!(restorable(home, url));
        }
        for url in [
            "https://other.example.org/",
            "http://app.example.org/",
            "file:///tmp",
            "https://app.example.org:123/",
            "https://user@app.example.org/doc",
            "https://app.example.org/oauth/callback",
            "https://app.example.org/?%63ode=secret",
            "https://app.example.org/#access_token=secret",
            "https://app.example.org/#/doc?token=secret",
            "https://app.example.org/logout",
        ] {
            assert!(!restorable(home, url), "{url}");
        }
    }

    #[test]
    fn only_recent_explicit_selections_are_preloaded() {
        let root = tempfile::tempdir().unwrap();
        let mut store = Store::open(root.path()).unwrap();
        let mut ids = Vec::new();
        for i in 0..5 {
            let home = format!("https://example.org/{i}");
            let app = store.add_web(&home, "test").unwrap();
            let mut session = WebSession::open(store.app_dir(&app.id), &home);
            session.record.url = Some(home);
            session.record.selected = Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(i));
            session.save();
            ids.push(app.id);
        }
        store.add_web("https://new.org", "new").unwrap();
        assert_eq!(recent(&store), [&ids[4], &ids[3], &ids[2]].map(String::clone));
        store.remove(&ids[4]).unwrap();
        assert!(!store.app_dir(&ids[4]).exists());
        std::fs::write(store.app_dir(&ids[3]).join(RECORD), b"{").unwrap();
        assert_eq!(recent(&store), [&ids[2], &ids[1], &ids[0]].map(String::clone));
    }
}

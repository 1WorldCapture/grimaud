//! Account-scoped model discovery, credentials and routing.
pub mod catalog;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::Runtime;
use url::{Host, Url};
use uuid::Uuid;

use super::codex;
use crate::store::{read_json, write_json};

pub static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("agent").enable_all().build().expect("启动后台线程")
});

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Api {
    Responses,
    Chat,
    Messages,
    Gemini,
}

impl Api {
    pub fn label(self) -> &'static str {
        match self {
            Self::Responses => "Responses",
            Self::Chat => "Chat Completions",
            Self::Messages => "Anthropic Messages",
            Self::Gemini => "Gemini",
        }
    }

    pub fn auth(self, request: reqwest::RequestBuilder, key: &str) -> reqwest::RequestBuilder {
        match self {
            Self::Messages => request.header("anthropic-version", "2023-06-01").header("x-api-key", key),
            Self::Gemini => request.header("x-goog-api-key", key),
            _ if key.is_empty() => request,
            _ => request.bearer_auth(key),
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub vision: Option<bool>,
    pub context_window: Option<u32>,
    pub max_tokens: Option<u32>,
    pub tools: Option<bool>,
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default)]
    pub enabled: bool,
}

impl Listed {
    pub fn manual(id: &str) -> Self {
        Self { id: id.into(), name: id.into(), vision: known_vision(id), ..Default::default() }
    }

    pub fn enrich(&mut self, preset: &str) {
        if let Some(info) = catalog::metadata(preset, &self.id) {
            if self.name == self.id {
                self.name = info.name.clone();
            }
            self.vision = self.vision.or(info.vision);
            self.tools = self.tools.or(info.tools);
            self.context_window = self.context_window.or(info.context_window);
            self.max_tokens = self.max_tokens.or(info.max_tokens);
            if self.efforts.is_empty() {
                self.efforts.clone_from(&info.efforts);
            }
        }
        self.vision = self.vision.or_else(|| known_vision(&self.id));
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub preset: String,
    pub name: String,
    pub base_url: String,
    pub api: Api,
    pub models: Vec<Listed>,
    pub preferred: String,
    #[serde(default)]
    credential: Option<String>,
    #[serde(default)]
    legacy: bool,
    #[serde(default)]
    pub needs_probe: bool,
}

impl Provider {
    pub fn new(preset: &str) -> Self {
        let p = catalog::find(preset);
        Self {
            id: Uuid::new_v4().to_string(),
            preset: p.id.into(),
            name: p.label.into(),
            base_url: p.url.into(),
            api: p.api,
            models: vec![],
            preferred: String::new(),
            credential: None,
            legacy: false,
            needs_probe: false,
        }
    }

    pub fn model(&self, id: &str) -> Option<&Listed> {
        self.models.iter().find(|m| m.id == id)
    }

    fn selected(&self) -> Result<&Listed> {
        let model = self.model(&self.preferred).context("请先选择模型")?;
        ensure!(model.tools != Some(false), "此模型不支持工具调用，请换一个模型");
        Ok(model)
    }

    fn account(&self) -> Option<String> {
        if self.legacy {
            origin(&self.base_url)
        } else {
            self.credential.as_ref().map(|token| format!("{}:{}:{}", self.id, token, self.base_url))
        }
    }

    fn scope(&self) -> String {
        if self.id == "legacy" { self.base_url.clone() } else { format!("{}:{}:{}", self.id, self.api.label(), self.base_url) }
    }

    fn pick(&self) -> Pick {
        Pick { provider: self.id.clone(), model: self.preferred.clone(), effort: None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pick {
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
}

pub const HOME: &str = "home";
pub const DEFAULT: &str = "default";

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub providers: Vec<Provider>,
    pub routes: HashMap<String, Pick>,
}

impl Config {
    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|p| p.id == id)
    }

    pub fn resolve(&self, target: &str) -> Result<(&Provider, &Listed, &Pick)> {
        let selection = self.selection(target)?;
        ensure!(!selection.0.needs_probe, "旧版连接需要先在设置中测试模型并保存");
        Ok(selection)
    }

    // A migrated connection can be edited before its protocol is verified for chat.
    fn selection(&self, target: &str) -> Result<(&Provider, &Listed, &Pick)> {
        let pick = self.routes.get(target).or_else(|| self.routes.get(DEFAULT)).context("还没有设置模型，请点左下角的设置")?;
        let p = self.provider(&pick.provider).context("请重新选择服务商")?;
        let model = p.model(&pick.model).filter(|m| m.enabled).context("所选模型已停用，请先在「对话模型」中更换")?;
        ensure!(model.tools != Some(false), "所选模型不支持工具调用");
        if let Some(effort) = &pick.effort {
            ensure!(model.efforts.contains(effort), "所选模型不支持该推理强度，请重新选择");
        }
        Ok((p, model, pick))
    }

    fn validate(&self) -> Result<()> {
        if !self.providers.is_empty() {
            ensure!(self.routes.contains_key(DEFAULT) && self.routes.contains_key(HOME), "请先设置主对话和应用默认模型");
        }
        for target in self.routes.keys() {
            self.selection(target)?;
        }
        Ok(())
    }

    fn migrate(old: Saved) -> Self {
        let mut p = Provider::new("custom");
        p.id = "legacy".into();
        p.name = "原有模型服务".into();
        p.legacy = true;
        p.needs_probe = !old.supports_codex();
        p.base_url = old.base_url;
        let mut m = old.model;
        m.enrich("custom");
        m.vision = Some(old.vision);
        m.enabled = true;
        p.preferred = m.id.clone();
        p.models.push(m);
        Self { routes: HashMap::from([(HOME.into(), p.pick()), (DEFAULT.into(), p.pick())]), providers: vec![p] }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    base_url: String,
    model: Listed,
    vision: bool,
    #[serde(default)]
    api: String,
}
impl Saved {
    fn supports_codex(&self) -> bool {
        self.api == "openai-responses"
    }
}

pub struct Connection {
    pub base_url: String,
    pub models: Vec<Listed>,
    pub notice: Option<String>,
}
/// 只有本机和局域网可以用 http，否则密钥会明文经过网络。
pub fn parse_base_url(input: &str) -> Result<Url> {
    let mut url = Url::parse(input.trim()).map_err(|_| anyhow!("base URL 不是有效的网址，例如 https://api.openai.com/v1"))?;
    let local = match url.host() {
        Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".local"),
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        bail!("base URL 要用 https（本机和局域网的服务可以用 http）");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("请把密钥填在 API key 里，不要放进网址");
    }
    url.set_query(None);
    url.set_fragment(None);
    // 有人会把完整的接口地址贴进来
    let path = url.path().trim_end_matches('/').to_string();
    let path = ["/chat/completions", "/models", "/messages", "/responses"].iter().find_map(|end| path.strip_suffix(end)).unwrap_or(&path);
    url.set_path(path);
    Ok(url)
}

fn origin(url: &str) -> Option<String> {
    Some(parse_base_url(url).ok()?.origin().ascii_serialization())
}

pub fn normalize(input: &str) -> Result<String> {
    Ok(parse_base_url(input)?.to_string().trim_end_matches('/').into())
}

async fn connect(p: &Provider, key: &str) -> Result<Connection> {
    let base = normalize(&p.base_url)?;
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(18)).build()?;
    let mut attempts = vec![base.clone()];
    if p.preset == "custom" && parse_base_url(&base)?.path().trim_end_matches('/').is_empty() {
        attempts.insert(0, format!("{base}/v1"));
    }
    let mut issue = String::new();
    for url in attempts {
        let request = client.get(format!("{url}/models"));
        match p.api.auth(request, key).send().await {
            Ok(response) if matches!(response.status().as_u16(), 401 | 403) => bail!("API key 不对或没有权限"),
            Ok(response) if response.status().is_success() => {
                let mut models = parse_model_list(&response.json().await.unwrap_or_default());
                for m in &mut models {
                    m.enrich(&p.preset);
                }
                if !models.is_empty() {
                    return Ok(Connection { base_url: url, models, notice: None });
                }
                issue = "服务未返回模型列表".into();
            }
            Ok(response) => issue = format!("查询模型列表时收到 {}", response.status()),
            Err(error) => issue = root_cause(&error),
        }
    }
    let models = catalog::models(&p.preset).to_vec();
    ensure!(!models.is_empty(), "{issue}。可以手动填写模型 ID。");
    Ok(Connection { base_url: base, models, notice: Some(format!("{issue}。以下来自 Models.dev，可测试模型确认权限。")) })
}

/// reqwest 的错误只说“发送失败”，真正的原因在最里面
fn root_cause(error: &dyn std::error::Error) -> String {
    let mut error = error;
    while let Some(source) = error.source() {
        error = source;
    }
    error.to_string()
}

/// 各家的列表都有 data[].id，其余信息有就用。
pub fn parse_model_list(body: &Value) -> Vec<Listed> {
    let Some(data) = body.as_array().or_else(|| body["data"].as_array()).or_else(|| body["models"].as_array()) else { return vec![] };
    let mut models: Vec<Listed> = data
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str().or_else(|| item["name"].as_str()?.strip_prefix("models/")).filter(|id| !id.is_empty())?;
            if item["supportedGenerationMethods"].as_array().is_some_and(|a| !a.iter().any(|v| v == "generateContent")) {
                return None;
            }
            let positive = |pointers: &[&str]| {
                let number = |pointer: &&str| item.pointer(pointer)?.as_u64().filter(|n| *n > 0);
                pointers.iter().find_map(number).map(|n| n.min(u32::MAX.into()) as u32)
            };
            let name = item["display_name"]
                .as_str()
                .or(item["displayName"].as_str())
                .or(item["name"].as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or(id);
            let vision = match item.pointer("/architecture/input_modalities").and_then(Value::as_array) {
                Some(kinds) => Some(kinds.iter().any(|kind| kind == "image")),
                None => item.pointer("/capabilities/image_input/supported").and_then(Value::as_bool),
            };
            Some(Listed {
                id: id.into(),
                name: name.into(),
                vision: vision.or_else(|| item["capabilities"]["vision"].as_bool()).or_else(|| known_vision(id)),
                enabled: false,
                tools: item["capabilities"]["function_call"]
                    .as_bool()
                    .or_else(|| item["supported_parameters"].as_array().map(|a| a.iter().any(|v| v == "tools"))),
                efforts: item["supported_reasoning_efforts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect(),
                context_window: positive(&[
                    "/inputTokenLimit",
                    "/context_length",
                    "/max_input_tokens",
                    "/context_window",
                    "/max_model_len",
                ]),
                max_tokens: positive(&["/outputTokenLimit", "/max_tokens", "/max_output_tokens", "/top_provider/max_completion_tokens"]),
            })
        })
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    models
}

/// 多数服务的列表不说能不能看图。名字里看得出来的先替用户勾上，看不出来就让用户自己选。
fn known_vision(id: &str) -> Option<bool> {
    let name = id.rsplit('/').next().unwrap_or(id).to_lowercase();
    let starts = ["gpt-4o", "gpt-4.1", "gpt-5", "claude-", "gemini-"].iter().any(|start| name.starts_with(start));
    (starts || name.contains("-vl") || name.contains("vision")).then_some(true)
}

#[derive(Clone)]
pub struct Ready {
    pub model: Listed,
    pub base_url: String,
    pub scope: String,
    pub api: Api,
    pub effort: Option<String>,
    pub key: String,
}

/// API key 存在哪。自动测试只放内存，不碰用户的钥匙串。
#[derive(Clone)]
pub enum Keys {
    Keychain,
    Memory(Arc<Mutex<HashMap<String, String>>>),
}

const SERVICE: &str = "com.grimaud.desktop.api-key";

impl Keys {
    pub fn memory() -> Self {
        Self::Memory(Arc::default())
    }

    fn read(&self, account: &str) -> Result<Option<String>> {
        match self {
            Self::Memory(keys) => Ok(keys.lock().unwrap().get(account).cloned()),
            #[cfg(target_os = "macos")]
            Self::Keychain => {
                const NOT_FOUND: i32 = -25300;
                match security_framework::passwords::get_generic_password(SERVICE, account) {
                    Ok(key) => Ok(Some(String::from_utf8(key)?)),
                    Err(error) if error.code() == NOT_FOUND => Ok(None),
                    Err(error) => Err(error).context("没能从钥匙串读出 API key"),
                }
            }
            #[cfg(not(target_os = "macos"))]
            Self::Keychain => bail!("这个系统上没有 {SERVICE} 的钥匙串"),
        }
    }

    fn write(&self, account: &str, key: &str) -> Result<()> {
        match self {
            Self::Memory(keys) => {
                keys.lock().unwrap().insert(account.into(), key.into());
                Ok(())
            }
            #[cfg(target_os = "macos")]
            Self::Keychain => {
                security_framework::passwords::set_generic_password(SERVICE, account, key.as_bytes()).context("没能把 API key 存进钥匙串")
            }
            #[cfg(not(target_os = "macos"))]
            Self::Keychain => bail!("这个系统上没有钥匙串"),
        }
    }
    fn delete(&self, account: &str) -> Result<()> {
        match self {
            Self::Memory(keys) => {
                keys.lock().unwrap().remove(account);
                Ok(())
            }
            #[cfg(target_os = "macos")]
            Self::Keychain => match security_framework::passwords::delete_generic_password(SERVICE, account) {
                Err(error) if error.code() != -25300 => Err(error.into()),
                _ => Ok(()),
            },
            #[cfg(not(target_os = "macos"))]
            Self::Keychain => bail!("这个系统上没有钥匙串"),
        }
    }
}

// If the settings page closes during a keychain write, roll back the uncommitted credential.
struct PendingKey(Keys, Option<String>);

impl Drop for PendingKey {
    fn drop(&mut self) {
        if let Some(account) = self.1.take() {
            let keys = self.0.clone();
            RUNTIME.spawn_blocking(move || {
                if let Err(error) = keys.delete(&account) {
                    tracing::warn!("清理密钥失败 {error}");
                }
            });
        }
    }
}

pub struct Models {
    path: PathBuf,
    config: RefCell<Config>,
    keys: Keys,
}

impl Models {
    pub fn open(path: PathBuf, keys: Keys) -> Result<Rc<Self>> {
        let config = match read_json::<Option<Value>>(&path)? {
            None => Config::default(),
            Some(v) if v.get("providers").is_some() => serde_json::from_value(v)?,
            Some(v) => Config::migrate(serde_json::from_value(v)?),
        };
        Ok(Rc::new(Self { path, config: RefCell::new(config), keys }))
    }

    pub fn snapshot(&self) -> Config {
        self.config.borrow().clone()
    }

    pub fn configured(&self, target: &str) -> bool {
        self.config.borrow().resolve(target).is_ok()
    }

    pub fn commit(&self, config: Config) -> Result<()> {
        config.validate()?;
        write_json(&self.path, &config)?;
        *self.config.borrow_mut() = config;
        Ok(())
    }

    pub fn route(&self, target: &str, pick: Option<Pick>) -> Result<()> {
        let mut c = self.snapshot();
        match pick {
            Some(p) => {
                c.routes.insert(target.into(), p);
                c.resolve(target)?;
            }
            None => {
                c.routes.remove(target);
            }
        }
        self.commit(c)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let mut c = self.snapshot();
        let p = c.provider(id).context("没有这条连接")?;
        let account = p.account();
        c.providers.retain(|p| p.id != id);
        if c.providers.is_empty() {
            c.routes.clear();
        }
        ensure!(!c.routes.values().any(|p| p.provider == id), "请先在「对话模型」中更换使用此服务的对话");
        self.commit(c)?;
        if let Some(account) = account {
            self.keys.delete(&account).context("已删除连接，但未能移除钥匙串密钥")?;
        }
        Ok(())
    }

    fn key(&self, p: &Provider, typed: &str) -> impl Future<Output = Result<String>> + use<> {
        let keys = self.keys.clone();
        let typed = typed.trim().to_owned();
        let account = self
            .config
            .borrow()
            .provider(&p.id)
            .filter(|prev| prev.base_url == p.base_url && prev.api == p.api && prev.preset == p.preset)
            .and_then(Provider::account);
        let legacy = p.legacy;
        async move {
            if !typed.is_empty() {
                return Ok(typed);
            }
            let Some(account) = account else { return Ok(String::new()) };
            let key = RUNTIME.spawn_blocking(move || keys.read(&account)).await??;
            ensure!(legacy || key.is_some(), "钥匙串中找不到此服务的密钥，请重新填写");
            Ok(key.unwrap_or_default())
        }
    }

    pub async fn list(self: Rc<Self>, mut p: Provider, typed: String) -> Result<Connection> {
        p.base_url = normalize(&p.base_url)?;
        let key = self.key(&p, &typed).await?;
        RUNTIME.spawn(async move { connect(&p, &key).await }).await?
    }

    pub async fn probe(self: Rc<Self>, mut p: Provider, typed: String) -> Result<()> {
        p.base_url = normalize(&p.base_url)?;
        let model = p.selected()?.clone();
        let key = self.key(&p, &typed).await?;
        let ready = Ready { model, scope: p.scope(), base_url: p.base_url, api: p.api, effort: None, key };
        tokio_util::task::AbortOnDropHandle::new(RUNTIME.spawn(codex::probe(ready)))
            .await?
            .map_err(|e| anyhow!("测试失败，{}", super::prompt::explain(&format!("{e:#}"))))
    }

    pub async fn save(self: Rc<Self>, mut p: Provider, typed: String, tested: bool) -> Result<()> {
        p.base_url = normalize(&p.base_url)?;
        ensure!(!p.name.trim().is_empty(), "请填写连接名称");
        let old = self.config.borrow().provider(&p.id).cloned();
        if let Some(prev) = &old {
            ensure!(
                prev.base_url == p.base_url && prev.api == p.api && prev.preset == p.preset,
                "更换服务地址或协议请新建连接，避免旧对话发送到新地址"
            );
        }
        ensure!(!self.config.borrow().providers.iter().any(|q| q.id != p.id && q.name == p.name), "连接名称已存在，请换一个名称");
        p.selected()?;
        if tested && let Some(model) = p.models.iter_mut().find(|m| m.id == p.preferred) {
            model.tools = Some(true);
            p.needs_probe = false;
        }
        let old_account = old.as_ref().and_then(Provider::account);
        let replace_key = !typed.trim().is_empty();
        let mut pending = if replace_key {
            let key = typed.trim().to_owned();
            p.legacy = false;
            p.credential = Some(Uuid::new_v4().to_string());
            let account = p.account().context("缺少密钥标识")?;
            let keys = self.keys.clone();
            Some(
                RUNTIME
                    .spawn_blocking(move || {
                        keys.write(&account, &key)?;
                        Ok::<_, anyhow::Error>(PendingKey(keys, Some(account)))
                    })
                    .await??,
            )
        } else {
            None
        };

        let mut c = self.snapshot();
        if let Some(slot) = c.providers.iter_mut().find(|q| q.id == p.id) {
            // Preserve edits made on the model management page while the draft was open.
            for m in &slot.models {
                if let Some(new) = p.models.iter_mut().find(|new| new.id == m.id) {
                    if m.id != p.preferred {
                        new.enabled = m.enabled;
                        new.vision = m.vision.or(new.vision);
                    }
                    if new.efforts.is_empty() {
                        new.efforts.clone_from(&m.efforts);
                    }
                } else if m.enabled {
                    p.models.push(m.clone());
                }
            }
            *slot = p;
        } else {
            ensure!(old.is_none(), "连接已移除，请重新添加");
            if c.providers.iter().all(|p| p.needs_probe) {
                c.routes.insert(HOME.into(), p.pick());
                c.routes.insert(DEFAULT.into(), p.pick());
            }
            c.providers.push(p);
        }
        self.commit(c)?;
        if let Some(guard) = &mut pending {
            guard.1 = None;
        }
        if replace_key {
            drop(PendingKey(self.keys.clone(), old_account));
        }
        Ok(())
    }

    pub fn ready(&self, target: &str) -> impl Future<Output = Result<Ready>> + use<> {
        let result = self.config.borrow().resolve(target).map(|(p, m, pick)| {
            (
                Ready {
                    model: m.clone(),
                    base_url: p.base_url.clone(),
                    scope: p.scope(),
                    api: p.api,
                    effort: pick.effort.clone(),
                    key: String::new(),
                },
                self.key(p, ""),
            )
        });
        async move {
            let (mut ready, key) = result?;
            parse_base_url(&ready.base_url)?;
            ready.key = key.await?;
            Ok(ready)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cleans_up_the_address_people_paste() {
        let clean = |text: &str| parse_base_url(text).map(|url| url.to_string()).map_err(|error| error.to_string());
        assert_eq!(clean(" https://api.test/v1/chat/completions?x=1 ").unwrap(), "https://api.test/v1");
        assert!(clean("http://localhost:1234/v1").is_ok() && clean("http://192.168.1.5:80").is_ok());
        assert!(clean("http://api.test/v1").unwrap_err().contains("https"));
        assert!(clean("https://key@api.test").unwrap_err().contains("API key"));
        assert!(clean("api.test").is_err());
    }

    #[test]
    fn reads_the_lists_of_different_services() {
        let models = parse_model_list(&json!({ "data": [
            { "id": "b", "architecture": { "input_modalities": ["text", "image"] }, "context_length": 1000 },
            { "id": "a", "display_name": "甲", "capabilities": { "image_input": { "supported": false } }, "max_tokens": 0 },
            { "id": "a" }, { "id": 3 },
        ] }));
        assert_eq!(models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!((models[0].name.as_str(), models[0].vision, models[0].max_tokens), ("甲", Some(false), None));
        assert_eq!((models[1].vision, models[1].context_window), (Some(true), Some(1000)));
        assert!(parse_model_list(&json!({ "error": "x" })).is_empty());
        assert_eq!(
            parse_model_list(&json!([{ "id": "qwen-vl-max" }, { "id": "other" }])).iter().filter(|m| m.vision == Some(true)).count(),
            1
        );
    }

    #[test]
    fn old_settings_are_readable_but_require_a_responses_probe() {
        let old: Saved = serde_json::from_value(json!({
            "baseUrl":"https://example.org/v1", "api":"openai-completions",
            "model":{"id":"m","name":"旧模型"},"vision":true,"maxTokensField":"max_tokens"
        }))
        .unwrap();
        assert_eq!(old.model.name, "旧模型");
        assert!(!old.supports_codex());
    }

    #[test]
    fn renaming_an_unverified_legacy_connection_keeps_its_key_and_chat_guard() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("model.json");
        let keys = Keys::memory();
        write_json(&path, &json!({"baseUrl":"https://api.test/v1","model":{"id":"a","name":"A"},"vision":true,"api":"openai-completions"}))
            .unwrap();
        keys.write("https://api.test", "original").unwrap();
        let store = Models::open(path.clone(), keys.clone()).unwrap();
        let mut p = store.snapshot().providers.remove(0);
        p.name = "工作代理".into();
        RUNTIME.block_on(store.clone().save(p.clone(), String::new(), false)).unwrap();
        let reopened = Models::open(path, keys).unwrap();
        let saved = reopened.snapshot().providers.remove(0);
        assert_eq!(saved.name, p.name);
        assert_eq!(saved.account(), p.account());
        assert_eq!(saved.models, p.models);
        assert!(!reopened.configured(HOME));
        RUNTIME.block_on(reopened.clone().save(saved, String::new(), true)).unwrap();
        let ready = RUNTIME.block_on(reopened.ready(HOME)).unwrap();
        assert_eq!(ready.key, "original");
        assert_eq!(ready.model.tools, Some(true));
    }

    #[test]
    fn saving_does_not_read_missing_credentials_or_infer_tool_support() {
        let temp = tempfile::tempdir().unwrap();
        let keys = Keys::memory();
        let store = Models::open(temp.path().join("model.json"), keys.clone()).unwrap();
        let mut p = Provider::new("custom");
        p.base_url = "http://127.0.0.1:1/v1".into();
        p.preferred = "manual".into();
        p.models.push(Listed { enabled: true, ..Listed::manual("manual") });
        RUNTIME.block_on(store.clone().save(p, "old".into(), false)).unwrap();
        let mut p = store.snapshot().providers.remove(0);
        let account = p.account().unwrap();
        keys.delete(&account).unwrap();
        p.name = "离线".into();
        RUNTIME.block_on(store.clone().save(p.clone(), String::new(), false)).unwrap();
        let saved = store.snapshot().providers.remove(0);
        assert_eq!(saved.name, p.name);
        assert_eq!(saved.account(), Some(account));
        assert_eq!(saved.models[0].tools, None);
        RUNTIME.block_on(store.clone().save(saved, "new".into(), false)).unwrap();
        assert_eq!(RUNTIME.block_on(store.ready(HOME)).unwrap().key, "new");
    }

    #[test]
    fn regional_accounts_never_reuse_credentials_or_sessions() {
        let temp = tempfile::tempdir().unwrap();
        let keys = Keys::memory();
        let store = Models::open(temp.path().join("model.json"), keys.clone()).unwrap();
        for family in catalog::REGIONAL {
            let mut mainland = Provider::new(family.mainland);
            mainland.credential = Some("cn".into());
            keys.write(&mainland.account().unwrap(), "cn-key").unwrap();
            let mut other = mainland.clone();
            other.preset = family.international.into();
            other.base_url = catalog::find(family.international).url.into();
            store.config.borrow_mut().providers.push(mainland.clone());
            assert_eq!(RUNTIME.block_on(store.key(&mainland, "")).unwrap(), "cn-key");
            assert_eq!(RUNTIME.block_on(store.key(&other, "")).unwrap(), "");
            assert_ne!(mainland.scope(), other.scope());
            assert_ne!(mainland.account(), other.account());
        }
    }

    #[test]
    fn routes_and_secrets_are_account_scoped() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("model.json");
        let keys = Keys::memory();
        keys.write("https://api.test", "old").unwrap();
        write_json(&path, &json!({"baseUrl":"https://api.test/v1","model":{"id":"a","name":"A"},"vision":true,"api":"openai-responses"}))
            .unwrap();
        let store = Models::open(path.clone(), keys.clone()).unwrap();
        let run = |id: &str| RUNTIME.block_on(store.ready(id)).unwrap();
        assert_eq!(run("app").key, "old");
        let mut c = store.snapshot();
        let mut p = Provider::new("custom");
        p.base_url = "https://api.test/v1".into();
        p.preferred = "a".into();
        p.models = c.providers[0].models.clone();
        p.models[0].efforts = vec!["high".into()];
        p.credential = Some("v1".into());
        keys.write(&p.account().unwrap(), "new-secret").unwrap();
        let mut pick = p.pick();
        c.providers.push(p.clone());
        store.commit(c).unwrap();
        pick.effort = Some("high".into());
        store.route("app", Some(pick.clone())).unwrap();
        assert_eq!(run("app").key, "new-secret");
        assert_eq!(run("app").effort.as_deref(), Some("high"));
        assert_ne!(run("app").scope, run(HOME).scope);
        assert_eq!(run("other").key, "old");
        assert!(!std::fs::read_to_string(&path).unwrap().contains("new-secret"));
        assert!(store.remove(&p.id).is_err());
        pick.effort = Some("bogus".into());
        assert!(store.route("app", Some(pick)).is_err());
        p.base_url = "https://api.test/v2".into();
        assert_eq!(RUNTIME.block_on(store.key(&p, "")).unwrap(), "");
        p.base_url = "https://evil.test/v1".into();
        assert_eq!(RUNTIME.block_on(store.key(&p, "")).unwrap(), "");
        store.route("app", None).unwrap();
        store.remove(&p.id).unwrap();
        assert_eq!(run("app").key, "old");
    }
}

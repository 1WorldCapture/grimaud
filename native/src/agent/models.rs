//! 全局默认模型：连接服务、拉模型列表、试用、保存，并准备好给 yoagent 用的配置。

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
use url::{Host, Url};
use yoagent::provider::{
    AnthropicProvider, ApiProtocol, ModelConfig, OpenAiCompat, OpenAiCompatProvider, StreamConfig, StreamProvider,
};
use yoagent::provider::model::MaxTokensField;
use yoagent::types::{Message, StopReason, ThinkingLevel};

use crate::store::{read_json, write_json};

/// 模型请求和 agent 的循环都在这里跑，不占用画界面的主线程
pub static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("agent").enable_all().build().expect("启动后台线程")
});

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Api {
    #[serde(rename = "openai-completions")]
    OpenAi,
    #[serde(rename = "anthropic-messages")]
    Anthropic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub name: String,
    /// 能不能看图；None 表示不知道
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub base_url: String,
    pub api: Api,
    pub models: Vec<Listed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokensField {
    MaxTokens,
    MaxCompletionTokens,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub base_url: String,
    pub api: Api,
    pub model: Listed,
    pub vision: bool,
    pub max_tokens_field: TokensField,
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

/// 先按 OpenAI 的格式拉模型列表，不行再按 Anthropic 的格式。哪个通了就用哪种接口。
pub async fn connect(base_url: &str, key: &str) -> Result<Connection> {
    let base = parse_base_url(base_url)?.to_string().trim_end_matches('/').to_string();
    let root = base.strip_suffix("/v1").unwrap_or(&base);
    let versioned = base.rsplit('/').next().is_some_and(|part| part.starts_with('v') && part[1..].starts_with(|c: char| c.is_ascii_digit()));
    let mut attempts = if versioned { vec![(Api::OpenAi, base.clone())] } else { vec![(Api::OpenAi, format!("{base}/v1")), (Api::OpenAi, base.clone())] };
    attempts.push((Api::Anthropic, format!("{root}/v1")));
    if base.to_lowercase().contains("anthropic") {
        attempts.reverse();
    }

    // 不跟着跳转走，免得把密钥带到别的网站
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(20)).build()?;
    let (mut rejected, mut reached, mut cause) = (false, false, String::new());
    for (api, base_url) in attempts {
        let request = match api {
            Api::OpenAi if key.is_empty() => client.get(format!("{base_url}/models")),
            Api::OpenAi => client.get(format!("{base_url}/models")).bearer_auth(key),
            Api::Anthropic => client
                .get(format!("{base_url}/models?limit=1000"))
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
        };
        match request.send().await {
            Ok(response) => {
                reached = true;
                rejected |= matches!(response.status().as_u16(), 401 | 403);
                if response.status().is_success() {
                    let models = parse_model_list(&response.json().await.unwrap_or_default());
                    if !models.is_empty() {
                        return Ok(Connection { base_url, api, models });
                    }
                }
            }
            Err(error) => cause = root_cause(&error),
        }
    }
    if rejected {
        bail!("连上了，但 API key 不对或没有权限");
    }
    if !reached {
        bail!("连不上这个 base URL（{cause}）");
    }
    bail!("连上了，但没有拉到模型列表。请检查 base URL，多数服务以 /v1 结尾")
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
    let Some(data) = body.as_array().or_else(|| body["data"].as_array()) else { return vec![] };
    let mut models: Vec<Listed> = data
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str().filter(|id| !id.is_empty())?;
            let positive = |pointers: &[&str]| {
                let number = |pointer: &&str| item.pointer(pointer)?.as_u64().filter(|n| *n > 0);
                pointers.iter().find_map(number).map(|n| n.min(u32::MAX.into()) as u32)
            };
            let name = item["display_name"].as_str().or(item["name"].as_str()).filter(|name| !name.is_empty()).unwrap_or(id);
            let vision = match item.pointer("/architecture/input_modalities").and_then(Value::as_array) {
                Some(kinds) => Some(kinds.iter().any(|kind| kind == "image")),
                None => item.pointer("/capabilities/image_input/supported").and_then(Value::as_bool),
            };
            Some(Listed {
                id: id.into(),
                name: name.into(),
                vision: vision.or_else(|| known_vision(id)),
                context_window: positive(&["/context_length", "/max_input_tokens", "/context_window", "/max_model_len"]),
                max_tokens: positive(&["/max_tokens", "/max_output_tokens", "/top_provider/max_completion_tokens"]),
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

/// 给 yoagent 用的一套配置
#[derive(Clone)]
pub struct Ready {
    pub config: ModelConfig,
    pub key: String,
    pub vision: bool,
    pub api: Api,
}

impl Ready {
    fn new(saved: &Saved, key: String) -> Self {
        let Listed { id, name, context_window, max_tokens, .. } = &saved.model;
        let protocol = match saved.api {
            Api::OpenAi => ApiProtocol::OpenAiCompletions,
            Api::Anthropic => ApiProtocol::AnthropicMessages,
        };
        let mut config = ModelConfig::custom(protocol, "grimaud", saved.base_url.clone(), id.clone(), name.clone());
        config.context_window = context_window.unwrap_or(128_000);
        config.max_tokens = max_tokens.unwrap_or(8192).min(32_000);
        if saved.api == Api::OpenAi {
            let host = Url::parse(&saved.base_url).ok().and_then(|url| url.host_str().map(str::to_string)).unwrap_or_default();
            let mut compat = match host.as_str() {
                "api.deepseek.com" => OpenAiCompat::deepseek(),
                "api.openai.com" => OpenAiCompat::openai(),
                "api.x.ai" => OpenAiCompat::xai(),
                "openrouter.ai" => OpenAiCompat::openrouter(),
                _ => OpenAiCompat::default(),
            };
            compat.supports_store = false;
            compat.max_tokens_field = match saved.max_tokens_field {
                TokensField::MaxTokens => MaxTokensField::MaxTokens,
                TokensField::MaxCompletionTokens => MaxTokensField::MaxCompletionTokens,
            };
            config.compat = Some(compat);
        }
        Self { config, key, vision: saved.vision, api: saved.api }
    }

    pub fn provider(&self) -> Arc<dyn StreamProvider> {
        match self.api {
            Api::OpenAi => Arc::new(OpenAiCompatProvider),
            Api::Anthropic => Arc::new(AnthropicProvider),
        }
    }

    /// 真的发一句话试试。有些服务不带密钥也能拉列表，只看列表不够。
    async fn probe(&self) -> Result<(), String> {
        let mut config = StreamConfig::new(self.config.id.clone(), self.key.clone());
        config.messages = vec![Message::user("回复 OK")];
        config.max_tokens = Some(64);
        config.thinking_level = ThinkingLevel::Off;
        config.model_config = Some(self.config.clone());
        let (events, _received) = tokio::sync::mpsc::unbounded_channel();
        let provider = self.provider();
        let reply = provider.stream(config, events, CancellationToken::new());
        match tokio::time::timeout(Duration::from_secs(60), reply).await {
            Err(_) => Err("一分钟没有回复".into()),
            Ok(Err(error)) => Err(error.to_string()),
            Ok(Ok(Message::Assistant { stop_reason: StopReason::Error | StopReason::Aborted, error_message, .. })) => {
                Err(error_message.unwrap_or_else(|| "没有回复".into()))
            }
            Ok(Ok(_)) => Ok(()),
        }
    }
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
            // 重开后内存是空的，测试用环境变量带进来
            Self::Memory(keys) => Ok(keys.lock().unwrap().get(account).cloned().or_else(|| std::env::var("GRIMAUD_API_KEY").ok())),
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
            Self::Keychain => security_framework::passwords::set_generic_password(SERVICE, account, key.as_bytes())
                .context("没能把 API key 存进钥匙串"),
            #[cfg(not(target_os = "macos"))]
            Self::Keychain => bail!("这个系统上没有钥匙串"),
        }
    }
}

/// 设置页要试用并保存的内容
#[derive(Clone)]
pub struct Choice {
    pub connection: Connection,
    pub key: String,
    pub model: Listed,
    pub vision: bool,
}

pub struct Models {
    path: PathBuf,
    saved: RefCell<Option<Saved>>,
    keys: Keys,
}

impl Models {
    pub fn open(path: PathBuf, keys: Keys) -> Result<Rc<Self>> {
        let saved = RefCell::new(read_json(&path)?);
        Ok(Rc::new(Self { path, saved, keys }))
    }

    pub fn saved(&self) -> Option<Saved> {
        self.saved.borrow().clone()
    }

    /// 没重新填密钥时沿用已存的，但只发给原来的服务，换了地址就要重填。
    fn key(&self, base_url: &str, typed: &str) -> impl Future<Output = Result<String>> + use<> {
        let typed = typed.trim().to_string();
        let same = self.saved().and_then(|saved| origin(&saved.base_url)).filter(|saved| Some(saved) == origin(base_url).as_ref());
        let keys = self.keys.clone();
        async move {
            match same {
                _ if !typed.is_empty() => Ok(typed),
                // 钥匙串可能弹框等用户，不能卡住界面
                Some(account) => Ok(RUNTIME.spawn_blocking(move || keys.read(&account)).await??.unwrap_or_default()),
                None => Ok(String::new()),
            }
        }
    }

    pub fn list(&self, base_url: String, typed: &str) -> impl Future<Output = Result<Connection>> + use<> {
        let key = self.key(&base_url, typed);
        async move {
            let key = key.await?;
            RUNTIME.spawn(async move { connect(&base_url, &key).await }).await?
        }
    }

    /// 先试用，能用才保存
    pub async fn save(self: Rc<Self>, choice: Choice) -> Result<()> {
        let Choice { connection, key, model, vision } = choice;
        let key = self.key(&connection.base_url, &key).await?;
        let mut failure = String::new();
        for max_tokens_field in [TokensField::MaxTokens, TokensField::MaxCompletionTokens] {
            let saved = Saved {
                base_url: connection.base_url.clone(),
                api: connection.api,
                model: model.clone(),
                vision,
                max_tokens_field,
            };
            let ready = Ready::new(&saved, key.clone());
            match RUNTIME.spawn(async move { ready.probe().await }).await? {
                Ok(()) => {
                    let account = origin(&saved.base_url).context("base URL 不对")?;
                    let keys = self.keys.clone();
                    if !key.is_empty() {
                        RUNTIME.spawn_blocking(move || keys.write(&account, &key)).await??;
                    }
                    write_json(&self.path, &saved)?;
                    *self.saved.borrow_mut() = Some(saved);
                    return Ok(());
                }
                Err(error) => failure = error,
            }
            if !failure.contains("max_tokens") && !failure.contains("max_completion_tokens") {
                break;
            }
        }
        bail!("这个模型试用失败：{}", failure.chars().take(300).collect::<String>())
    }

    pub fn ready(&self) -> impl Future<Output = Result<Ready>> + use<> {
        let saved = self.saved().context("还没有设置模型，请点左下角的设置");
        let key = saved.as_ref().ok().map(|saved| self.key(&saved.base_url, ""));
        async move {
            let saved = saved?;
            let key = match key {
                Some(key) => key.await?,
                None => String::new(),
            };
            Ok(Ready::new(&saved, key))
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
        assert_eq!(parse_model_list(&json!([{ "id": "qwen-vl-max" }, { "id": "other" }])).iter().filter(|m| m.vision == Some(true)).count(), 1);
    }

    #[test]
    fn a_saved_key_only_goes_to_the_service_it_was_typed_for() {
        let path = std::env::temp_dir().join(format!("grimaud-{}.json", uuid::Uuid::new_v4()));
        let keys = Keys::memory();
        keys.write("https://api.test", "secret").unwrap();
        let models = Models::open(path, keys).unwrap();
        let model = Listed { id: "m".into(), name: "m".into(), vision: None, context_window: None, max_tokens: None };
        let saved = Saved { base_url: "https://api.test/v1".into(), api: Api::OpenAi, model, vision: false, max_tokens_field: TokensField::MaxTokens };
        *models.saved.borrow_mut() = Some(saved);
        let key = |url: &str, typed: &str| RUNTIME.block_on(models.key(url, typed)).unwrap();
        assert_eq!(key("https://api.test/v2", ""), "secret");
        assert_eq!(key("https://evil.test/v1", ""), "");
        assert_eq!(key("http://api.test/v1", ""), "");
        assert_eq!(key("https://evil.test/v1", " typed "), "typed");
    }
}

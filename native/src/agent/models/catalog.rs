//! Pinned service endpoints and the offline models.dev metadata subset.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::{Api, Listed};
use Api::*;

pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub console: &'static str,
    pub api: Api,
}

const fn preset(id: &'static str, label: &'static str, url: &'static str, console: &'static str, api: Api) -> Preset {
    Preset { id, label, url, console, api }
}

pub const PRESETS: &[Preset] = &[
    preset("openai", "OpenAI", "https://api.openai.com/v1", "https://platform.openai.com/api-keys", Responses),
    preset("google", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta", "https://aistudio.google.com/apikey", Gemini),
    preset("anthropic", "Anthropic", "https://api.anthropic.com/v1", "https://platform.claude.com/settings/keys", Messages),
    preset("deepseek", "DeepSeek", "https://api.deepseek.com", "https://platform.deepseek.com/api_keys", Responses),
    preset("kimi-code-plan-cn", "Kimi Code · 中国大陆", "https://api.kimi.com/coding/v1", "https://www.kimi.com/code/console", Responses),
    preset("kimi-code-plan-global", "Kimi Code · 国际", "https://api.kimi.ai/coding/v1", "https://www.kimi.com/code/console", Responses),
    preset("moonshotai-cn", "Moonshot · 中国大陆", "https://api.moonshot.cn/v1", "https://platform.kimi.com/console/api-keys", Responses),
    preset("moonshotai", "Moonshot · 国际", "https://api.moonshot.ai/v1", "https://platform.kimi.ai/console/api-keys", Responses),
    preset(
        "zhipuai",
        "智谱 GLM · 中国大陆",
        "https://open.bigmodel.cn/api/paas/v4",
        "https://bigmodel.cn/usercenter/proj-mgmt/apikeys",
        Chat,
    ),
    preset("zai", "智谱 Z.AI · 国际", "https://api.z.ai/api/paas/v4", "https://z.ai/manage-apikey/apikey-list", Chat),
    preset(
        "zhipuai-coding-plan",
        "智谱 Coding Plan · 中国大陆",
        "https://open.bigmodel.cn/api/v1",
        "https://bigmodel.cn/usercenter/proj-mgmt/apikeys",
        Responses,
    ),
    preset("zai-coding-plan", "智谱 Coding Plan · 国际", "https://api.z.ai/api/v1", "https://z.ai/manage-apikey/apikey-list", Responses),
    preset(
        "minimax-cn",
        "MiniMax · 中国大陆",
        "https://api.minimax.cn/v1",
        "https://platform.minimax.cn/user-center/basic-information/interface-key",
        Responses,
    ),
    preset(
        "minimax",
        "MiniMax · 国际",
        "https://api.minimax.io/v1",
        "https://platform.minimax.io/user-center/basic-information/interface-key",
        Responses,
    ),
    preset("openrouter", "OpenRouter", "https://openrouter.ai/api/v1", "https://openrouter.ai/settings/keys", Responses),
    preset("custom", "自定义", "", "", Responses),
];

pub struct Family {
    pub name: &'static str,
    pub mainland: &'static str,
    pub international: &'static str,
}

pub const REGIONAL: &[Family] = &[
    Family { name: "Kimi Code", mainland: "kimi-code-plan-cn", international: "kimi-code-plan-global" },
    Family { name: "Moonshot", mainland: "moonshotai-cn", international: "moonshotai" },
    Family { name: "智谱 GLM", mainland: "zhipuai", international: "zai" },
    Family { name: "智谱 Coding Plan", mainland: "zhipuai-coding-plan", international: "zai-coding-plan" },
    Family { name: "MiniMax", mainland: "minimax-cn", international: "minimax" },
];

pub fn family(id: &str) -> Option<&'static Family> {
    REGIONAL.iter().find(|f| id == f.mainland || id == f.international)
}

pub fn find(id: &str) -> &'static Preset {
    PRESETS.iter().find(|p| p.id == id).unwrap_or_else(|| PRESETS.last().unwrap())
}

pub fn models(id: &str) -> &'static [Listed] {
    static DATA: LazyLock<HashMap<String, Vec<Listed>>> =
        LazyLock::new(|| serde_json::from_str(include_str!("../../../vendor/models-dev/models.json")).expect("models.dev snapshot"));
    DATA.get(id).map_or(&[], Vec::as_slice)
}

pub fn metadata(preset: &str, id: &str) -> Option<&'static Listed> {
    if preset != "custom" {
        return models(preset).iter().find(|m| m.id == id);
    }
    // Only borrow unambiguous capabilities for custom endpoints. Never borrow a URL.
    let mut matches = PRESETS.iter().flat_map(|p| models(p.id)).filter(|m| m.id == id);
    let first = matches.next()?;
    matches.all(|m| m == first).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_regions_and_complete_catalog() {
        for preset in PRESETS.iter().filter(|p| p.id != "custom") {
            assert!(!models(preset.id).is_empty(), "{}", preset.id);
            assert!(preset.url.starts_with("https://"));
        }
        for f in REGIONAL {
            let (cn, global) = (f.mainland, f.international);
            assert_eq!(find(cn).id, cn);
            assert_eq!(find(global).id, global);
            assert_ne!(find(cn).url, find(global).url);
            assert!(find(cn).label.contains("中国大陆"));
            assert!(find(global).label.contains("国际"));
        }
    }
}

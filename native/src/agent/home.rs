//! 主 agent 的工具：看应用栏里有什么，找 Mac 软件，添加应用。
//! 怎么判断、怎么跟用户说，写在 skills/add-app.md 里。

use gpui_kit::{AsyncApp, WeakEntity};
use serde_json::{Value, json};

use super::tools::{ToolDef, text_arg};
use super::{Agent, Ask, Item};
use crate::desktop::InstalledApp;
use crate::shell::Shell;
use crate::store::{App as AppConfig, Surface};

const MAX_FOUND: usize = 20;
const CLOSED: &str = "窗口已经关了";

pub fn definitions() -> Vec<ToolDef> {
    let name = json!({ "type": "string", "description": "显示在应用栏里的名字，尽量短" });
    vec![
        ToolDef::new("list_apps", "列出应用栏里已经有的应用。", json!({}), &[]),
        ToolDef::new(
            "add_web_app",
            "把一个网页添加到应用栏，连同网站的图标。",
            json!({ "url": { "type": "string", "description": "完整的网址" }, "name": name }),
            &["url", "name"],
        ),
        ToolDef::new(
            "find_mac_apps",
            "在用户的 Mac 上按名字找软件。没找到时返回全部软件的名字。",
            json!({ "names": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "可能的叫法，中英文都写上" } }),
            &["names"],
        ),
        ToolDef::new(
            "add_mac_app",
            "把一个 Mac 软件添加到应用栏。会先弹出确认，用户同意才添加。",
            json!({ "id": { "type": "string", "description": "find_mac_apps 返回的 id" }, "name": name }),
            &["id"],
        ),
    ]
}

pub async fn run(
    agent: &WeakEntity<Agent>,
    shell: &WeakEntity<Shell>,
    name: &str,
    args: &Value,
    cx: &mut AsyncApp,
) -> Result<String, String> {
    let closed = |_| CLOSED.to_string();
    match name {
        "list_apps" => shell.read_with(cx, |shell, _| list(shell.store().apps(), |id| shell.icon(id).is_some())).map_err(closed),
        "add_web_app" => {
            let (url, name) = (text_arg(args, "url")?, text_arg(args, "name")?);
            let icon = shell.update(cx, |shell, cx| shell.icon_for(url, cx)).map_err(closed)?;
            let icon = icon.map_err(|error| format!("{error:#}"))?.await;
            let added = shell.update(cx, |shell, cx| shell.add_web(url, name, icon, cx)).map_err(closed)?;
            show(agent, added, cx)
        }
        "find_mac_apps" => {
            let names: Vec<_> = args["names"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            Ok(find(&installed(shell, cx).await?, &names))
        }
        "add_mac_app" => {
            let id = text_arg(args, "id")?;
            // 只认真的装了的软件，不用模型自己写的位置
            let apps = installed(shell, cx).await?;
            let app = apps.into_iter().find(|app| id_of(app) == Some(id)).ok_or("没有这个 id，请先用 find_mac_apps 查")?;
            let name = args["name"].as_str().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(&app.name).to_string();
            let ask = Ask {
                yes: "添加",
                no: "不添加",
                ..Ask::new(format!("添加 Mac 软件「{}」吗？", app.name), app.target.launch_path.clone().unwrap_or_else(|| id.into()))
            };
            if !Agent::request(agent, ask, cx).await {
                return Err("用户不同意添加这个软件，请不要重试".into());
            }
            let added = shell.update(cx, |shell, cx| shell.add_desktop(&name, app.target, cx)).map_err(closed)?;
            show(agent, added, cx)
        }
        _ => Err(format!("没有这个工具：{name}")),
    }
}

/// 在对话里放一张能点开的卡片
fn show(agent: &WeakEntity<Agent>, added: anyhow::Result<AppConfig>, cx: &mut AsyncApp) -> Result<String, String> {
    let app = added.map_err(|error| format!("{error:#}"))?;
    agent.update(cx, |agent, cx| agent.add(Item::App { text: app.id }, cx)).ok();
    Ok(format!("已添加「{}」，对话里有打开它的卡片", app.name))
}

async fn installed(shell: &WeakEntity<Shell>, cx: &mut AsyncApp) -> Result<Vec<InstalledApp>, String> {
    let desktop = shell.read_with(cx, |shell, _| shell.driver().clone()).map_err(|_| CLOSED)?;
    desktop.installed_apps().await.map_err(|error| format!("读不到已安装的软件：{error}"))
}

fn id_of(app: &InstalledApp) -> Option<&str> {
    app.target.bundle_id.as_deref().or(app.target.launch_path.as_deref())
}

fn list(apps: &[AppConfig], has_icon: impl Fn(&str) -> bool) -> String {
    if apps.is_empty() {
        return "（还没有应用）".into();
    }
    let line = |app: &AppConfig| match &app.surface {
        Surface::Web { url, .. } => {
            format!("{} | 网页 | {url}{}", app.name, if has_icon(&app.id) { "" } else { " | 没有图标" })
        }
        Surface::Desktop(target) => {
            let id = target.bundle_id.as_deref().or(target.launch_path.as_deref()).unwrap_or_default();
            format!("{} | Mac 软件 | {id}", app.name)
        }
    };
    apps.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn find(apps: &[InstalledApp], names: &[&str]) -> String {
    let plain = |text: &str| text.to_lowercase().split_whitespace().collect::<String>();
    let wanted: Vec<_> = names.iter().map(|name| plain(name)).filter(|name| !name.is_empty()).collect();
    let found = |app: &&InstalledApp| {
        // 软件显示的名字和文件名可能一个中文一个英文，所以都看
        let texts = [Some(&app.name), app.target.bundle_id.as_ref(), app.target.launch_path.as_ref()];
        texts.into_iter().flatten().any(|text| wanted.iter().any(|name| plain(text).contains(name)))
    };
    let line = |app: &InstalledApp| {
        Some(format!("{} | {}{}", app.name, id_of(app)?, if app.running { " | 已打开" } else { "" }))
    };
    let lines: Vec<_> = apps.iter().filter(found).filter_map(line).take(MAX_FOUND).collect();
    if !lines.is_empty() {
        return format!("名字 | id\n{}", lines.join("\n"));
    }
    let all: Vec<_> = apps.iter().filter_map(line).collect();
    format!("没找到。已安装的软件（名字 | id）：\n{}", all.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::{InstalledApp, find};
    use crate::store::DesktopApp;

    fn app(name: &str, id: &str, path: &str) -> InstalledApp {
        InstalledApp {
            name: name.into(),
            target: DesktopApp { bundle_id: Some(id.into()), launch_path: Some(path.into()) },
            running: false,
        }
    }

    #[test]
    fn finds_software_by_any_of_its_names() {
        let apps = [
            app("WeChat", "com.tencent.xinWeChat", "/Applications/WeChat.app"),
            app("文本编辑", "com.apple.TextEdit", "/System/Applications/TextEdit.app"),
            app("Visual Studio Code", "com.microsoft.VSCode", "/Applications/Visual Studio Code.app"),
        ];
        assert_eq!(find(&apps, &["微信", "wechat"]), "名字 | id\nWeChat | com.tencent.xinWeChat");
        assert_eq!(find(&apps, &["Text Edit"]), "名字 | id\n文本编辑 | com.apple.TextEdit");
        assert_eq!(find(&apps, &["VS Code", "VisualStudio"]), "名字 | id\nVisual Studio Code | com.microsoft.VSCode");
        let all = find(&apps, &["钉钉", " "]);
        assert!(all.starts_with("没找到") && all.lines().count() == 4, "{all}");
    }
}

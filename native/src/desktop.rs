//! 在后台操作桌面软件。Cua Driver 编在我们的进程里，沿用 Grimaud 自己拿到的系统授权。

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use cua_driver_contract::{AppInfo, ListAppsInput, ListWindowsInput, WindowBounds, WindowInfo};
use cua_driver_sdk::CuaDriver;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::agent::models::RUNTIME;
use crate::store::DesktopApp;

const SETTINGS_ID: &str = "com.apple.systempreferences";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DesktopWindow {
    #[serde(rename = "window_id")]
    pub id: u64,
    #[serde(skip)]
    pub pid: u32,
    pub title: String,
    pub width: f64,
    pub height: f64,
}

impl DesktopWindow {
    pub fn label(&self) -> &str {
        if self.title.is_empty() { "没有标题" } else { &self.title }
    }
}

#[derive(Clone, Debug)]
pub struct InstalledApp {
    pub name: String,
    pub target: DesktopApp,
    pub running: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Permissions {
    pub accessibility: bool,
    pub screen_recording: bool,
}

impl Permissions {
    pub fn current() -> Self {
        let status = cua_driver_sdk::current_mac_os_permission_status();
        Self { accessibility: status.accessibility, screen_recording: status.screen_recording }
    }

    pub fn ready(self) -> bool {
        self.accessibility && self.screen_recording
    }
}

#[derive(Clone, Debug, Default)]
pub struct Reply {
    pub text: String,
    /// 第一张图的 base64 和类型
    pub image: Option<(String, String)>,
    pub data: Value,
}

/// 窗口会话用到的部分，单元测试里换成假的
#[async_trait::async_trait(?Send)]
pub trait Driver {
    async fn windows(&self, name: &str, app: &DesktopApp) -> Result<Vec<DesktopWindow>, String>;
    /// 在后台打开应用，等它的窗口出现
    async fn launch(&self, name: &str, app: &DesktopApp) -> Result<Vec<DesktopWindow>, String>;
    async fn call(&self, tool: &'static str, args: Value) -> Result<Reply, String>;
    /// 在后台执行一个操作
    async fn act(&self, tool: &'static str, args: Value) -> Result<Reply, String>;
}

/// Cua Driver 默认上报匿名使用数据。
///
/// # Safety
/// 改环境变量时不能有别的线程在读，所以要在 main 的最开头调用。
pub unsafe fn disable_telemetry() {
    for (name, value) in [("DO_NOT_TRACK", "1"), ("CUA_TELEMETRY", "0"), ("CUA_DRIVER_RS_TELEMETRY_ENABLED", "false")] {
        // SAFETY: 由调用者保证
        unsafe { std::env::set_var(name, value) };
    }
}

/// 整个进程只有一个 Cua Driver，所有桌面应用共用。第一次用到时才创建。
#[derive(Clone, Default)]
pub struct Desktop {
    driver: Arc<OnceCell<Arc<CuaDriver>>>,
    /// 每个工具接受哪些参数
    accepted: Arc<OnceCell<HashMap<String, HashSet<String>>>>,
}

impl Desktop {
    /// Cua Driver 要在 tokio 里跑，界面在主线程上等结果
    async fn run<T: Send + 'static, F: Future<Output = Result<T, String>> + Send + 'static>(
        &self,
        work: impl FnOnce(Self) -> F,
    ) -> Result<T, String> {
        RUNTIME.spawn(work(self.clone())).await.map_err(|error| error.to_string())?
    }

    async fn driver(&self) -> Result<Arc<CuaDriver>, String> {
        self.driver.get_or_try_init(|| async { CuaDriver::create(None) }).await.cloned().map_err(|error| error.to_string())
    }

    async fn all(&self) -> Result<(Vec<AppInfo>, Vec<WindowInfo>), String> {
        let driver = self.driver().await?;
        let input = ListWindowsInput { pid: None, on_screen_only: None };
        let (apps, windows) =
            tokio::try_join!(driver.list_apps(ListAppsInput {}), driver.list_windows(input)).map_err(|error| error.to_string())?;
        Ok((apps.apps, windows.windows))
    }

    async fn invoke(&self, tool: &str, args: Value) -> Result<Reply, String> {
        let result = self.driver().await?.call_tool(tool.into(), args.to_string()).await.map_err(|error| error.to_string())?;
        if result.is_error {
            let reason = [Some(result.text), result.error_code].into_iter().flatten().find(|text| !text.is_empty());
            return Err(reason.unwrap_or_else(|| format!("{tool} 失败")));
        }
        Ok(Reply {
            text: result.text,
            image: result.images.into_iter().next().map(|image| (image.data_base64, image.mime_type)),
            data: result.structured_json.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default(),
        })
    }

    async fn windows_of(&self, name: &str, app: &DesktopApp) -> Result<Vec<DesktopWindow>, String> {
        let (apps, windows) = self.all().await?;
        let same = |item: &AppInfo| match &app.bundle_id {
            Some(id) => item.bundle_id.as_ref() == Some(id),
            None => item.name == name,
        };
        let pids: HashSet<u32> = apps.iter().filter(|item| item.running && same(item)).map(|item| item.pid).collect();
        Ok(pick_windows(windows, |window| {
            window.pid.is_some_and(|pid| pids.contains(&pid)) || (app.bundle_id.is_none() && window.app_name == name)
        }))
    }

    pub async fn installed_apps(&self) -> Result<Vec<InstalledApp>, String> {
        self.run(|desktop| async move {
            let mut seen = HashSet::new();
            let (apps, _) = desktop.all().await?;
            let mut apps: Vec<_> = apps
                .into_iter()
                .filter(|app| {
                    let key = app.bundle_id.as_ref().or(app.launch_path.as_ref()).unwrap_or(&app.name);
                    !app.name.is_empty() && seen.insert(key.clone())
                })
                .map(|app| InstalledApp {
                    name: app.name,
                    target: DesktopApp { bundle_id: app.bundle_id, launch_path: app.launch_path },
                    running: app.running,
                })
                .collect();
            apps.sort_by_key(|app| (!app.running, app.name.to_lowercase()));
            Ok(apps)
        })
        .await
    }

    /// 系统设置窗口的位置，授权悬浮窗要贴着它
    pub async fn system_settings(&self) -> Result<WindowBounds, String> {
        self.run(|desktop| async move {
            let (apps, windows) = desktop.all().await?;
            let settings: Vec<_> = apps.iter().filter(|app| app.bundle_id.as_deref() == Some(SETTINGS_ID)).collect();
            let mine = |window: &WindowInfo| {
                ["System Settings", "系统设置", "系統設定"].contains(&window.app_name.as_str())
                    || settings.iter().any(|app| app.name == window.app_name || (app.running && Some(app.pid) == window.pid))
            };
            let found = windows.iter().find(|window| mine(window) && window.bounds.width > 400. && window.bounds.height > 300.);
            found.map(|window| window.bounds.clone()).ok_or_else(|| "没找到系统设置窗口".into())
        })
        .await
    }

    /// 把真正的窗口叫到前台，让用户自己动手
    pub async fn focus(&self, app: &DesktopApp, window: Option<&DesktopWindow>) -> Result<(), String> {
        if cfg!(target_os = "macos")
            && let Some(id) = &app.bundle_id
        {
            let status = std::process::Command::new("/usr/bin/open").args(["-b", id]).status().map_err(|error| error.to_string())?;
            return if status.success() { Ok(()) } else { Err("没能切到这个应用".into()) };
        }
        let Some(window) = window else { return Ok(()) };
        self.call("bring_to_front", json!({ "pid": window.pid, "window_id": window.id })).await.map(drop)
    }

    pub async fn shutdown(&self) {
        if let Some(driver) = self.driver.get().cloned() {
            RUNTIME.spawn(async move { driver.shutdown().await.ok() }).await.ok();
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Driver for Desktop {
    async fn windows(&self, name: &str, app: &DesktopApp) -> Result<Vec<DesktopWindow>, String> {
        let (name, app) = (name.to_string(), app.clone());
        self.run(|desktop| async move { desktop.windows_of(&name, &app).await }).await
    }

    async fn launch(&self, name: &str, app: &DesktopApp) -> Result<Vec<DesktopWindow>, String> {
        let (name, app) = (name.to_string(), app.clone());
        self.run(|desktop| async move {
            let args = match &app.bundle_id {
                Some(id) if cfg!(target_os = "macos") => json!({ "bundle_id": id }),
                _ => json!({ "launch_path": app.launch_path, "name": name }),
            };
            desktop.invoke("launch_app", args).await?;
            for _ in 0..20 {
                let windows = desktop.windows_of(&name, &app).await?;
                if !windows.is_empty() {
                    return Ok(windows);
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Ok(vec![])
        })
        .await
    }

    async fn call(&self, tool: &'static str, args: Value) -> Result<Reply, String> {
        self.run(|desktop| async move { desktop.invoke(tool, args).await }).await
    }

    /// 各平台、各工具接受的参数不一样（Mac 的 set_value 就不收 delivery_mode），所以先查驱动自己公布的参数表。
    async fn act(&self, tool: &'static str, mut args: Value) -> Result<Reply, String> {
        self.run(|desktop| async move {
            let accepted = desktop
                .accepted
                .get_or_try_init(|| async {
                    let text = desktop.driver().await?.list_tools_json().await.map_err(|error| error.to_string())?;
                    serde_json::from_str(&text).map(|tools| accepted_args(&tools)).map_err(|error| error.to_string())
                })
                .await?;
            if must_ask_for_background(tool, accepted.get(tool))? {
                args["delivery_mode"] = "background".into();
            }
            desktop.invoke(tool, args).await
        })
        .await
    }
}

fn pick_windows(windows: Vec<WindowInfo>, mine: impl Fn(&WindowInfo) -> bool) -> Vec<DesktopWindow> {
    let mut windows: Vec<_> = windows
        .into_iter()
        .filter(|window| mine(window) && window.minimized != Some(true) && window.layer.unwrap_or(0) == 0 && window.kind.is_none())
        .filter(|window| window.bounds.width >= 80. && window.bounds.height >= 60.)
        .collect();
    windows.sort_by_key(|window| Reverse((window.z_index.unwrap_or(0), (window.bounds.width * window.bounds.height) as i64)));
    windows
        .into_iter()
        .filter_map(|window| {
            let WindowBounds { width, height, .. } = window.bounds;
            Some(DesktopWindow { id: window.window_id, pid: window.pid?, title: window.title, width, height })
        })
        .collect()
}

fn accepted_args(tools: &Value) -> HashMap<String, HashSet<String>> {
    let tools = tools["tools"].as_array().into_iter().flatten();
    tools
        .filter_map(|tool| {
            let args = tool["inputSchema"]["properties"].as_object().map(|args| args.keys().cloned().collect());
            Some((tool["name"].as_str()?.to_string(), args.unwrap_or_default()))
        })
        .collect()
}

/// 要不要带上“在后台执行”。不能保证在后台的工具不执行，免得抢走用户的焦点。
fn must_ask_for_background(tool: &str, accepted: Option<&HashSet<String>>) -> Result<bool, String> {
    // 这两个只走辅助功能接口：没有前台方式，不收这个参数，也不会抢焦点
    let always_background = ["set_value", "invoke_menu"].contains(&tool);
    match accepted {
        Some(args) if args.contains("delivery_mode") => Ok(true),
        Some(_) if always_background => Ok(false),
        _ => Err(format!("Cua Driver 的 {tool} 不能指定后台方式，为免抢走用户的焦点，没有执行")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_runs_that_might_take_the_focus() {
        let tools = json!({ "tools": [
            { "name": "click", "inputSchema": { "properties": { "pid": {}, "delivery_mode": {} } } },
            { "name": "drag", "inputSchema": { "properties": { "pid": {} } } },
            { "name": "set_value", "inputSchema": { "properties": { "value": {} } } },
        ] });
        let accepted = accepted_args(&tools);
        assert_eq!(must_ask_for_background("click", accepted.get("click")), Ok(true));
        assert_eq!(must_ask_for_background("set_value", accepted.get("set_value")), Ok(false));
        assert!(must_ask_for_background("drag", accepted.get("drag")).is_err());
        assert!(must_ask_for_background("set_value", None).is_err());
    }

    #[test]
    fn only_real_windows_are_offered_front_first() {
        let window = |id: u64, z: i64, width: f64, layer: i32, minimized: bool| -> WindowInfo {
            serde_json::from_value(json!({
                "window_id": id, "pid": 7, "app_name": "甲", "title": "", "is_on_screen": true, "z_index": z,
                "layer": layer, "minimized": minimized, "bounds": { "x": 0., "y": 0., "width": width, "height": 400. },
            }))
            .unwrap()
        };
        let windows =
            vec![window(1, 1, 600., 0, false), window(2, 5, 600., 0, false), window(3, 9, 20., 0, false), window(4, 9, 600., 25, false), window(5, 9, 600., 0, true)];
        let ids: Vec<_> = pick_windows(windows, |_| true).iter().map(|window| window.id).collect();
        assert_eq!(ids, [2, 1]);
    }
}

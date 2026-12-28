//! 替 agent 操作右侧的网页。走 Chromium 进程内的调试接口，外面的程序连不进来。

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use futures::FutureExt as _;
use gpui_kit::*;
use gpui_web::WebView;
use serde_json::{Value, json};

use super::ax_tree::{Node, Options, Refs, render};
use super::keys::{bits, key_events, parse_keys, parse_modifiers};
use super::tools::{Output, ToolDef, int_arg, number_arg, text_arg};
use crate::policy::{host_of, is_host_allowed, parse_web_url};

const MAX_SCREENSHOT_EDGE: f64 = 1568.;
const MAX_TEXT: usize = 50_000;
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

/// 页面能去哪里。网页面板和 agent 共用一份，点链接、提交表单和跳转都在这里拦。
pub struct Rules {
    app_url: String,
    allowed: RefCell<Vec<String>>,
    working: Cell<bool>,
    /// 用户自己在地址栏里打开的网站，agent 工作时也放行
    typed: RefCell<Option<String>>,
    notices: RefCell<Vec<String>>,
}

impl Rules {
    pub fn new(app_url: &str, allowed: Vec<String>) -> Rc<Self> {
        Rc::new(Self {
            app_url: app_url.into(),
            allowed: RefCell::new(allowed),
            working: Cell::new(false),
            typed: RefCell::default(),
            notices: RefCell::default(),
        })
    }

    pub fn set_working(&self, working: bool) {
        self.working.set(working);
        self.typed.take();
        self.notices.take();
    }

    pub fn is_working(&self) -> bool {
        self.working.get()
    }

    pub fn allow(&self, host: &str) {
        self.allowed.borrow_mut().push(host.into());
    }

    pub fn typed(&self, url: &str) {
        *self.typed.borrow_mut() = host_of(url);
    }

    pub fn note(&self, text: String) {
        let mut notices = self.notices.borrow_mut();
        if !notices.contains(&text) {
            notices.push(text);
        }
    }

    pub fn is_allowed(&self, host: &str) -> bool {
        is_host_allowed(host, &self.app_url, &self.allowed.borrow())
    }

    /// 页面想跳转时问这里
    pub fn may_go(&self, url: &str) -> bool {
        if url == "about:blank" {
            return true;
        }
        let Some(host) = host_of(url) else { return false };
        if !self.is_working() || self.is_allowed(&host) || self.typed.borrow().as_ref() == Some(&host) {
            return true;
        }
        self.note(format!("页面想跳转到 {host}，已拦下。确实需要去的话，用 navigate 打开，会先问用户"));
        false
    }
}

pub fn definitions() -> Vec<ToolDef> {
    let reference = json!({ "type": "string", "description": "read_page 返回的编号，例如 ref_12" });
    let x = json!({ "type": "number", "description": "截图里的横坐标，像素" });
    let y = json!({ "type": "number", "description": "截图里的纵坐标，像素" });
    let button = json!({ "type": "string", "enum": ["left", "right"], "default": "left" });
    let count = json!({ "type": "integer", "minimum": 1, "maximum": 3, "default": 1, "description": "连续点几下，2 是双击" });
    let modifiers = json!({ "type": "string", "description": "同时按住的修饰键，例如 shift 或 cmd+shift" });
    let direction = json!({ "type": "string", "enum": ["up", "down", "left", "right"] });
    let amount = json!({ "type": "integer", "minimum": 1, "maximum": 10, "default": 3 });
    vec![
        ToolDef::new(
            "navigate",
            "打开网址，或用 back、forward、reload 后退、前进、刷新。",
            json!({ "url": { "type": "string" } }),
            &["url"],
        ),
        ToolDef::new(
            "read_page",
            "读取页面的结构。每个元素后面的 [ref_N] 是它的编号，点击和填写时用。",
            json!({
                "interactive_only": { "type": "boolean", "default": false, "description": "只看能操作的元素" },
                "depth": { "type": "integer", "minimum": 1, "maximum": 50, "default": 15 },
                "ref": { "type": "string", "description": "只读这个元素里面的内容" },
            }),
            &[],
        ),
        ToolDef::new("get_page_text", "读取页面上的全部文字，适合看文章和长内容。", json!({}), &[]),
        ToolDef::new(
            "click",
            "点击一个元素。",
            json!({ "ref": reference, "button": button, "count": count, "modifiers": modifiers }),
            &["ref"],
        ),
        ToolDef::new(
            "fill_field",
            "设置输入框、下拉菜单、复选框的值。下拉菜单填选项的文字，复选框填 true 或 false。",
            json!({ "ref": reference, "value": { "type": "string" } }),
            &["ref", "value"],
        ),
        ToolDef::new(
            "type_text",
            "在当前有焦点的地方输入文字。先点击输入框。",
            json!({ "text": { "type": "string" } }),
            &["text"],
        ),
        ToolDef::new(
            "press_key",
            "按键或快捷键，例如 Enter、cmd+a。多个按键用空格隔开。",
            json!({ "keys": { "type": "string" }, "repeat": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1 } }),
            &["keys"],
        ),
        ToolDef::new(
            "scroll",
            "滚动页面。给出 ref 时滚动那个元素所在的区域。",
            json!({ "direction": direction, "amount": amount, "ref": reference }),
            &["direction"],
        ),
        ToolDef::new("hover", "把鼠标移到一个元素上。", json!({ "ref": reference }), &["ref"]),
        ToolDef::new(
            "wait",
            "等几秒，让页面或软件反应过来。",
            json!({ "seconds": { "type": "integer", "minimum": 0, "maximum": 30 } }),
            &["seconds"],
        ),
        ToolDef::new("screenshot", "截取页面当前可见的部分。", json!({}), &[]).with_vision(),
        ToolDef::new(
            "click_at",
            "按最近一次截图里的坐标点击。优先用 click。",
            json!({ "x": x, "y": y, "button": button, "count": count, "modifiers": modifiers }),
            &["x", "y"],
        )
        .with_vision(),
        ToolDef::new(
            "scroll_at",
            "在最近一次截图里的某个坐标上滚动。",
            json!({ "x": x, "y": y, "direction": direction, "amount": amount }),
            &["x", "y", "direction"],
        )
        .with_vision(),
    ]
}

enum Target {
    Ref(String),
    At(f64, f64),
}

pub struct PageDriver {
    view: Entity<WebView>,
    rules: Rc<Rules>,
    refs: Refs,
    /// 当前文档的编号，变了说明换了页面，旧的引用都作废
    document: String,
    scale: f64,
    attached: bool,
}

impl PageDriver {
    pub fn new(view: Entity<WebView>, rules: Rc<Rules>) -> Self {
        Self { view, rules, refs: Refs::default(), document: String::new(), scale: 1., attached: false }
    }

    pub fn url(&self, cx: &AsyncApp) -> String {
        cx.update(|cx| self.view.read(cx).url())
    }

    /// 执行一个工具。调用前已经确认过当前页面和要去的网站是允许的。
    pub async fn run(&mut self, name: &str, args: &Value, cx: &AsyncApp) -> Result<Output, String> {
        self.attach(cx).await?;
        self.check_document(cx).await;
        let mut output = self.step(name, args, cx).await?;
        self.check_document(cx).await;
        if output.text.is_empty() && output.image.is_none() {
            output.text = "完成".into();
        }
        let state = self.state(cx);
        output.text = if output.text.is_empty() { state } else { format!("{}\n\n{state}", output.text) };
        Ok(output)
    }

    async fn step(&mut self, name: &str, args: &Value, cx: &AsyncApp) -> Result<Output, String> {
        let target = || text_arg(args, "ref").map(|name| Target::Ref(name.into()));
        let at = || Ok::<_, String>(Target::At(number_arg(args, "x")?, number_arg(args, "y")?));
        match name {
            "navigate" => return self.navigate(text_arg(args, "url")?, cx).await.map(Into::into),
            "read_page" => return self.read_page(args, cx).await.map(Into::into),
            "get_page_text" => {
                let value = self.evaluate("document.body ? document.body.innerText : ''", cx).await?;
                return Ok(clip(value.as_str().unwrap_or_default()).into());
            }
            "fill_field" => return self.fill(text_arg(args, "ref")?, text_arg(args, "value")?, cx).await.map(Into::into),
            "screenshot" => return self.screenshot(cx).await,
            "click" => self.click(target()?, args, cx).await?,
            "click_at" => self.click(at()?, args, cx).await?,
            "hover" => {
                let (x, y) = self.point(&target()?, cx).await?;
                self.mouse(json!({ "type": "mouseMoved", "x": x, "y": y }), cx).await?;
            }
            "scroll" => {
                let target = if args["ref"].is_null() { None } else { Some(target()?) };
                self.scroll(target, args, cx).await?;
            }
            "scroll_at" => self.scroll(Some(at()?), args, cx).await?,
            "type_text" => {
                self.call("Input.insertText", json!({ "text": text_arg(args, "text")? }), cx).await?;
                sleep(100, cx).await;
            }
            "press_key" => {
                let chords = parse_keys(text_arg(args, "keys")?)?;
                for _ in 0..int_arg(args, "repeat", 1, 1..=100)? {
                    for chord in &chords {
                        for event in key_events(chord, cfg!(target_os = "macos"))? {
                            self.call("Input.dispatchKeyEvent", event, cx).await?;
                        }
                    }
                }
                self.settle(cx).await;
            }
            _ => return Err(format!("没有这个工具：{name}")),
        }
        Ok(Output::default())
    }

    async fn attach(&mut self, cx: &AsyncApp) -> Result<(), String> {
        if self.attached {
            return Ok(());
        }
        self.call("Page.enable", json!({}), cx).await?;
        self.call("DOM.enable", json!({}), cx).await?;
        // 让页面以为自己有焦点，这样切到别的应用时也能输入
        self.call("Emulation.setFocusEmulationEnabled", json!({ "enabled": true }), cx).await?;
        self.attached = true;
        Ok(())
    }

    pub fn attached_view(&self) -> Option<Entity<WebView>> {
        self.attached.then(|| self.view.clone())
    }

    async fn call(&self, method: &str, params: Value, cx: &AsyncApp) -> Result<Value, String> {
        let call = cx.update(|cx| self.view.read(cx).devtools_call(method, params, cx));
        futures::select_biased! {
            result = call.fuse() => result,
            _ = cx.background_executor().timer(CALL_TIMEOUT).fuse() => Err(format!("{method} 超时，页面没有响应")),
        }
    }

    async fn evaluate(&self, expression: &str, cx: &AsyncApp) -> Result<Value, String> {
        let result = self.call("Runtime.evaluate", json!({ "expression": expression, "returnByValue": true }), cx).await?;
        Ok(result["result"]["value"].clone())
    }

    async fn check_document(&mut self, cx: &AsyncApp) {
        let Ok(tree) = self.call("Page.getFrameTree", json!({}), cx).await else { return };
        let document = tree["frameTree"]["frame"]["loaderId"].as_str().unwrap_or_default();
        if document != self.document {
            self.document = document.into();
            self.refs.clear();
        }
    }

    /// 每一步之后告诉 agent 现在在哪个页面、刚才发生了什么
    fn state(&self, cx: &AsyncApp) -> String {
        let (title, url) = cx.update(|cx| {
            let view = self.view.read(cx);
            (view.title(), view.url())
        });
        let mut lines = vec![format!("当前页面：{title} {url}")];
        lines.append(&mut self.rules.notices.borrow_mut());
        lines.join("\n")
    }

    /// 操作之后等页面稳定，否则下一次读取会读到旧页面
    async fn settle(&self, cx: &AsyncApp) {
        sleep(250, cx).await;
        for _ in 0..100 {
            if !cx.update(|cx| self.view.read(cx).is_loading()) {
                break;
            }
            sleep(100, cx).await;
        }
    }

    async fn navigate(&mut self, target: &str, cx: &AsyncApp) -> Result<String, String> {
        cx.update(|cx| {
            self.view.update(cx, |view, _| {
                match target {
                    "back" if !view.can_go_back() => return Err("没有上一页".to_string()),
                    "forward" if !view.can_go_forward() => return Err("没有下一页".into()),
                    "back" => view.go_back(),
                    "forward" => view.go_forward(),
                    "reload" => view.reload(),
                    _ => view.load_url(parse_web_url(target).ok_or("只能打开 http 或 https 网址")?.as_str()),
                }
                Ok(())
            })
        })?;
        self.settle(cx).await;
        if let Some(failure) = cx.update(|cx| self.view.read(cx).failure()) {
            return Err(format!("打不开这个网址：{}", failure.error));
        }
        let status = self.evaluate("performance.getEntriesByType('navigation')[0]?.responseStatus ?? 0", cx).await;
        Ok(match status.ok().and_then(|value| value.as_i64()).filter(|status| *status > 0) {
            Some(status) => format!("已打开，HTTP {status}"),
            None => "已打开".into(),
        })
    }

    async fn viewport(&self, cx: &AsyncApp) -> Result<(f64, f64), String> {
        let metrics = self.call("Page.getLayoutMetrics", json!({}), cx).await?;
        let size = &metrics["cssLayoutViewport"];
        match (size["clientWidth"].as_f64(), size["clientHeight"].as_f64()) {
            (Some(width), Some(height)) if width > 0. && height > 0. => Ok((width, height)),
            _ => Err("页面还没有显示出来，稍等再试".into()),
        }
    }

    async fn screenshot(&mut self, cx: &AsyncApp) -> Result<Output, String> {
        let (width, height) = self.viewport(cx).await?;
        let shot = self.call("Page.captureScreenshot", json!({ "format": "png" }), cx).await?;
        let scale = (MAX_SCREENSHOT_EDGE / width.max(height)).min(1.);
        // Retina 截图是两倍大小，缩回 CSS 像素，坐标才能和点击对上
        let size = ((width * scale).round() as u32, (height * scale).round() as u32);
        let data = shot["data"].as_str().unwrap_or_default().to_string();
        let image = cx.background_spawn(async move { shrink(&data, size) }).await.map_err(|error| format!("截图失败：{error:#}"))?;
        self.scale = scale;
        Ok(Output { text: String::new(), image: Some(image) })
    }

    fn node(&self, name: &str) -> Result<i64, String> {
        self.refs.node(name).ok_or_else(|| format!("{name} 已经失效或不在当前页面，请重新读取页面"))
    }

    async fn point(&self, target: &Target, cx: &AsyncApp) -> Result<(f64, f64), String> {
        let name = match target {
            Target::At(x, y) => {
                let (width, height) = self.viewport(cx).await?;
                let (x, y) = (x / self.scale, y / self.scale);
                let inside = x >= 0. && y >= 0. && x < width && y < height;
                return if inside { Ok((x, y)) } else { Err("坐标在页面可见范围之外".into()) };
            }
            Target::Ref(name) => name,
        };
        let node = json!({ "backendNodeId": self.node(name)? });
        self.call("DOM.scrollIntoViewIfNeeded", node.clone(), cx)
            .await
            .map_err(|_| format!("{name} 已经不在页面上或不可见，请重新读取页面"))?;
        let quads = self.call("DOM.getContentQuads", node, cx).await?;
        let quad: Vec<f64> = serde_json::from_value(quads["quads"][0].clone()).unwrap_or_default();
        if quad.len() != 8 {
            return Err(format!("{name} 不可见，点不到"));
        }
        let middle = |offset: usize| quad.iter().skip(offset).step_by(2).sum::<f64>() / 4.;
        Ok((middle(0), middle(1)))
    }

    async fn mouse(&self, event: Value, cx: &AsyncApp) -> Result<(), String> {
        self.call("Input.dispatchMouseEvent", event, cx).await.map(|_| ())
    }

    async fn click(&self, target: Target, args: &Value, cx: &AsyncApp) -> Result<(), String> {
        let button = args["button"].as_str().unwrap_or("left");
        if !["left", "right"].contains(&button) {
            return Err("button 只能是 left 或 right".into());
        }
        let count = int_arg(args, "count", 1, 1..=3)?;
        let modifiers = bits(&parse_modifiers(args["modifiers"].as_str().unwrap_or_default())?);
        let (x, y) = self.point(&target, cx).await?;
        self.mouse(json!({ "type": "mouseMoved", "x": x, "y": y, "modifiers": modifiers }), cx).await?;
        for click in 1..=count {
            for kind in ["mousePressed", "mouseReleased"] {
                let event = json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": click, "modifiers": modifiers });
                self.mouse(event, cx).await?;
            }
        }
        self.settle(cx).await;
        Ok(())
    }

    async fn scroll(&self, target: Option<Target>, args: &Value, cx: &AsyncApp) -> Result<(), String> {
        let delta = int_arg(args, "amount", 3, 1..=10)? * 100;
        let (dx, dy) = match text_arg(args, "direction")? {
            "up" => (0, -delta),
            "down" => (0, delta),
            "left" => (-delta, 0),
            "right" => (delta, 0),
            _ => return Err("direction 只能是 up、down、left 或 right".into()),
        };
        let (x, y) = match target {
            Some(target) => self.point(&target, cx).await?,
            None => self.viewport(cx).await.map(|(width, height)| (width / 2., height / 2.))?,
        };
        self.mouse(json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy }), cx).await?;
        sleep(300, cx).await;
        Ok(())
    }

    async fn read_page(&mut self, args: &Value, cx: &AsyncApp) -> Result<String, String> {
        let options = Options {
            interactive_only: args["interactive_only"].as_bool().unwrap_or(false),
            depth: int_arg(args, "depth", 15, 1..=50)? as usize,
            root: args["ref"].as_str().map(|name| self.node(name)).transpose()?,
        };
        let mut tree = self.call("Accessibility.getFullAXTree", json!({}), cx).await?;
        let nodes: Vec<Node> = serde_json::from_value(tree["nodes"].take()).map_err(|error| format!("读不懂页面结构：{error}"))?;
        Ok(clip(&render(&nodes, &mut self.refs, &options)))
    }

    async fn fill(&self, name: &str, value: &str, cx: &AsyncApp) -> Result<String, String> {
        let object = self
            .call("DOM.resolveNode", json!({ "backendNodeId": self.node(name)? }), cx)
            .await
            .map_err(|_| format!("{name} 已经不在页面上，请重新读取页面"))?;
        let params = json!({
            "objectId": object["object"]["objectId"],
            "functionDeclaration": SET_VALUE,
            "arguments": [{ "value": value }],
            "returnByValue": true,
        });
        let result = self.call("Runtime.callFunctionOn", params, cx).await?;
        match result["result"]["value"].as_str() {
            Some("") => {}
            Some(reason) => return Err(reason.into()),
            None => return Err("页面没有接受这个值".into()),
        }
        self.settle(cx).await;
        Ok(format!("{name} 已填好"))
    }
}

/// 干完活就关掉，用户自己用的时候页面上没有这些设置
pub fn detach(view: &Entity<WebView>, cx: &App) {
    let view = view.read(cx);
    for (method, params) in [
        ("Emulation.setFocusEmulationEnabled", json!({ "enabled": false })),
        ("Accessibility.disable", json!({})),
        ("DOM.disable", json!({})),
        ("Page.disable", json!({})),
    ] {
        view.devtools_call(method, params, cx).detach();
    }
}

async fn sleep(milliseconds: u64, cx: &AsyncApp) {
    cx.background_executor().timer(Duration::from_millis(milliseconds)).await;
}

fn shrink(png: &str, (width, height): (u32, u32)) -> anyhow::Result<String> {
    let image = image::load_from_memory_with_format(&BASE64.decode(png)?, image::ImageFormat::Png)?;
    let image = image.resize_exact(width.max(1), height.max(1), image::imageops::FilterType::CatmullRom).to_rgb8();
    let mut jpeg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80).encode_image(&image)?;
    Ok(BASE64.encode(jpeg))
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}\n（内容过长，已截断。用更小的 depth 或 ref 缩小范围）", &text[..end]),
        None => text.into(),
    }
}

/// 在页面里运行。成功返回空字符串，失败返回原因。
const SET_VALUE: &str = r#"function (value) {
  const fire = () => {
    this.dispatchEvent(new Event("input", { bubbles: true }));
    this.dispatchEvent(new Event("change", { bubbles: true }));
  };
  if (this instanceof HTMLSelectElement) {
    const option = [...this.options].find((o) => o.value === value || o.label.trim() === value.trim());
    if (!option) return "没有这个选项。可选：" + [...this.options].slice(0, 50).map((o) => o.label).join("、");
    this.value = option.value;
    fire();
    return "";
  }
  if (this instanceof HTMLInputElement && (this.type === "checkbox" || this.type === "radio")) {
    if (this.checked !== (value === "true")) this.click();
    return "";
  }
  if (this instanceof HTMLInputElement || this instanceof HTMLTextAreaElement) {
    // 走原型上的 setter，React 这类框架才会认为值变了
    const proto = this instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(this, value);
    fire();
    return "";
  }
  return "这个元素不是表单控件，请点击它再输入";
}"#;

#[cfg(test)]
mod tests {
    use super::{BASE64, MAX_TEXT, Rules, clip, shrink};
    use base64::Engine as _;

    #[test]
    fn stops_a_page_from_leaving_only_while_the_agent_works() {
        let rules = Rules::new("https://mail.test/", vec!["docs.test".into()]);
        assert!(rules.may_go("https://other.test/") && !rules.may_go("file:///etc/passwd"));
        rules.set_working(true);
        assert!(rules.may_go("https://a.mail.test/") && rules.may_go("https://docs.test/"));
        assert!(!rules.may_go("https://other.test/") && !rules.may_go("https://other.test/"));
        assert_eq!(rules.notices.borrow().len(), 1);
        rules.typed("https://other.test/login");
        assert!(rules.may_go("https://other.test/"));
        assert!(!rules.is_allowed("other.test"), "用户自己打开，不等于允许 agent 操作");
        rules.allow("other.test");
        assert!(rules.is_allowed("other.test"));
    }

    #[test]
    fn screenshots_shrink_to_page_pixels() {
        let mut png = std::io::Cursor::new(vec![]);
        image::RgbaImage::new(200, 100).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let jpeg = BASE64.decode(shrink(&BASE64.encode(png.into_inner()), (100, 50)).unwrap()).unwrap();
        let image = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((image.width(), image.height()), (100, 50));
    }

    #[test]
    fn long_pages_are_cut_between_characters() {
        assert_eq!(clip("你好"), "你好");
        assert!(clip(&"字".repeat(MAX_TEXT + 1)).contains("已截断"));
    }
}

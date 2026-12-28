//! 替 agent 操作桌面软件的窗口。
//!
//! 画面和操作都跟着“当前窗口”走。它可能中途换掉：用户在面板里换了，或者原来的关了。
//! 这时要重新读取才能继续操作，免得改错文稿。
//!
//! 读到的内容会发给模型服务，所以 agent 只能读用户在面板里看着的窗口，别的窗口要用户逐个同意。

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use futures::future::LocalBoxFuture;
use serde_json::{Value, json};

use super::keys::{Chord, Modifier, parse_keys};
use super::tools::{Output, Picture, ToolDef, int_arg, number_arg, text_arg, wait};
use crate::desktop::{DesktopWindow, Driver, Reply};
use crate::store::DesktopApp;

const MAX_SCREENSHOT_EDGE: u32 = 1568;
const MAX_REPLY: usize = 600;
const NO_WINDOW: &str = "这个窗口不存在，请重新列出窗口";

/// 面板里显示的窗口，和这个应用开着的全部窗口
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub current: Option<DesktopWindow>,
    pub windows: Vec<DesktopWindow>,
}

/// agent 刚刚点了哪里，按窗口宽高的比例
#[derive(Clone, Copy, Debug)]
pub struct Pointer {
    pub x: f32,
    pub y: f32,
    pub at: Instant,
}

/// 问用户能不能看这个窗口
pub type Confirm = Rc<dyn Fn(DesktopWindow) -> LocalBoxFuture<'static, bool>>;

#[derive(Default)]
struct State {
    view: View,
    pointer: Option<Pointer>,
    /// 最近一张截图的大小，坐标都按它算
    image: (f64, f64),
    /// 最近一次读取或截图的窗口，操作只会发给它
    read: Option<u64>,
    /// agent 可以读取和操作的窗口
    permitted: HashSet<u64>,
    confirm: Option<Confirm>,
}

pub struct WindowSession {
    driver: Box<dyn Driver>,
    name: String,
    app: DesktopApp,
    /// Cua Driver 用它区分不同应用的操作
    session: String,
    state: RefCell<State>,
    changed: Sender<()>,
}

impl WindowSession {
    /// 窗口、标题或指针有变化时，`Receiver` 会收到通知
    pub fn new(driver: impl Driver + 'static, id: &str, name: &str, app: DesktopApp) -> (Self, Receiver<()>) {
        let (changed, changes) = async_channel::bounded(1);
        let session = format!("grimaud-{}", id.chars().take(8).collect::<String>());
        (Self { driver: Box::new(driver), name: name.into(), app, session, state: RefCell::default(), changed }, changes)
    }

    pub fn view(&self) -> View {
        self.state.borrow().view.clone()
    }

    pub fn pointer(&self) -> Option<Pointer> {
        self.state.borrow().pointer
    }

    /// 沿用当前窗口；它关掉了就换成最前面的那个。
    pub async fn refresh(&self, launch: bool) -> Result<View, String> {
        let mut windows = self.driver.windows(&self.name, &self.app).await?;
        if windows.is_empty() && launch {
            windows = self.driver.launch(&self.name, &self.app).await?;
        }
        let current = self.state.borrow().view.current.as_ref().map(|window| window.id);
        Ok(self.show(windows, current))
    }

    fn show(&self, windows: Vec<DesktopWindow>, id: Option<u64>) -> View {
        let mut state = self.state.borrow_mut();
        let current = windows.iter().find(|window| Some(window.id) == id).or(windows.first()).cloned();
        let same = |old: &DesktopWindow| current.as_ref().is_some_and(|new| new.id == old.id);
        if !state.view.current.as_ref().is_some_and(same) {
            state.image = (0., 0.);
            state.pointer = None;
        }
        let view = View { current, windows };
        if state.view != view {
            state.view = view.clone();
            self.changed.try_send(()).ok();
        }
        view
    }

    /// 开始一次任务。此刻面板里显示的窗口就是用户要处理的那个。
    pub async fn begin(&self, confirm: Confirm) -> Result<(), String> {
        self.state.borrow_mut().confirm = Some(confirm);
        if let Some(window) = self.refresh(true).await?.current {
            self.state.borrow_mut().permitted.insert(window.id);
        }
        Ok(())
    }

    pub fn end(&self) {
        self.state.borrow_mut().confirm = None;
    }

    async fn permit(&self, window: &DesktopWindow) -> Result<(), String> {
        if self.state.borrow().permitted.contains(&window.id) {
            return Ok(());
        }
        let confirm = self.state.borrow().confirm.clone();
        let allowed = match confirm {
            Some(confirm) => confirm(window.clone()).await,
            None => false,
        };
        if !allowed {
            return Err(format!("用户没有允许查看窗口「{}」，请不要重试", window.label()));
        }
        self.state.borrow_mut().permitted.insert(window.id);
        Ok(())
    }

    /// 用户在面板里选了窗口
    pub async fn choose(&self, id: u64) -> Result<View, String> {
        let view = self.switch_to(id).await?;
        self.state.borrow_mut().permitted.insert(id);
        Ok(view)
    }

    /// agent 想换窗口，先问用户
    async fn request_switch(&self, id: u64) -> Result<(), String> {
        let windows = self.driver.windows(&self.name, &self.app).await?;
        let window = windows.iter().find(|window| window.id == id).ok_or(NO_WINDOW)?;
        self.permit(window).await?;
        self.switch_to(id).await.map(drop)
    }

    async fn switch_to(&self, id: u64) -> Result<View, String> {
        let windows = self.driver.windows(&self.name, &self.app).await?;
        if !windows.iter().any(|window| window.id == id) {
            return Err(NO_WINDOW.into());
        }
        Ok(self.show(windows, Some(id)))
    }

    async fn target(&self) -> Result<DesktopWindow, String> {
        let current = self.refresh(true).await?.current;
        let window = current.ok_or_else(|| format!("{} 没有打开的窗口", self.name))?;
        self.permit(&window).await?;
        Ok(window)
    }

    fn address(&self, window: &DesktopWindow) -> Value {
        json!({ "pid": window.pid, "window_id": window.id, "session": self.session })
    }

    async fn read(&self, tree: bool, query: Option<&str>) -> Result<(String, Picture), String> {
        let window = self.target().await?;
        let mut args = self.address(&window);
        args["include_accessibility_tree"] = tree.into();
        args["include_screenshot"] = true.into();
        args["max_image_dimension"] = MAX_SCREENSHOT_EDGE.into();
        if let Some(query) = query.filter(|query| !query.is_empty()) {
            args["query"] = query.into();
        }
        let Reply { text, image, data } = self.driver.call("get_window_state", args).await?;
        let (data_base64, mime_type) =
            image.ok_or("截不到这个窗口。请确认已给 Grimaud 屏幕录制权限，并且窗口没有最小化。")?;
        let size = |name: &str| data[name].as_f64().unwrap_or(0.);
        let (width, height) = (size("screenshot_width"), size("screenshot_height"));
        let mut state = self.state.borrow_mut();
        // 截图期间窗口被换掉的话，这张图不能用来操作新窗口
        if state.view.current.as_ref().is_some_and(|current| current.id == window.id) && width > 0. && height > 0. {
            state.image = (width, height);
        }
        state.read = Some(window.id);
        // 开着好几个窗口时，告诉 agent 读到的是哪一个
        let note = match state.view.windows.len() {
            0 | 1 => String::new(),
            count => format!(
                "这个应用开着 {count} 个窗口，当前是「{}」。别的窗口可能是用户的私人内容，没有必要就不要看。\n",
                window.label()
            ),
        };
        Ok((note + &text, Picture { data: data_base64, mime_type }))
    }

    /// agent 的坐标是截图里的像素，和 Cua Driver 用的一样，只检查有没有越界。
    fn point(&self, args: &Value, x: &str, y: &str) -> Result<(f64, f64), String> {
        let (x, y) = (number_arg(args, x)?, number_arg(args, y)?);
        let (width, height) = self.state.borrow().image;
        if width == 0. {
            return Err("请先截图或读取窗口，再用坐标操作".into());
        }
        if !(0. ..width).contains(&x) || !(0. ..height).contains(&y) {
            return Err(format!("[{x}, {y}] 在 {width}x{height} 的截图之外"));
        }
        self.point_at(x, y);
        Ok((x, y))
    }

    fn point_at(&self, x: f64, y: f64) {
        let mut state = self.state.borrow_mut();
        let (width, height) = state.image;
        if width > 0. {
            state.pointer = Some(Pointer { x: (x / width) as f32, y: (y / height) as f32, at: Instant::now() });
            self.changed.try_send(()).ok();
        }
    }

    /// 只用后台方式。做不到时把原因告诉 agent，不自动改成前台，免得抢走用户的焦点。
    async fn act(&self, tool: &'static str, extra: Value) -> Result<String, String> {
        let window = self.target().await?;
        if self.state.borrow().read != Some(window.id) {
            return Err(format!(
                "当前窗口是「{}」，还没有读取过。为免改错地方，没有执行，请先用 read_window 确认",
                window.label()
            ));
        }
        let mut args = self.address(&window);
        let by_element = extra["x"].is_null();
        if let (Some(args), Value::Object(extra)) = (args.as_object_mut(), extra) {
            args.extend(extra);
        }
        let reply = self.driver.act(tool, args).await?;
        // 按元素点击时坐标由驱动算出，从结果里取出来，好在画面上标出位置
        if by_element && let Some((x, y)) = window_point(&reply.text) {
            self.point_at(x, y);
        }
        Ok(reply.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_REPLY).collect())
    }

    /// `pause` 让界面有时间反应，再做下一步
    pub async fn run(&self, name: &str, args: &Value, vision: bool, pause: impl AsyncFn(Duration)) -> Result<Output, String> {
        let token = || text_arg(args, "element_token");
        let text = match name {
            "read_window" => {
                let (text, picture) = self.read(true, args["query"].as_str()).await?;
                let text = if text.is_empty() { "（没有可读取的界面元素）".into() } else { text };
                return Ok(Output { text, image: vision.then_some(picture) });
            }
            "screenshot" => {
                let (_, picture) = self.read(false, None).await?;
                return Ok(Output { text: String::new(), image: Some(picture) });
            }
            "list_windows" => {
                let View { current, windows } = self.refresh(false).await?;
                return Ok(json!({ "current": current.map(|window| window.id), "windows": windows }).to_string().into());
            }
            "switch_window" => {
                self.request_switch(int_arg(args, "window_id", -1, 0..=i64::MAX)? as u64).await?;
                return Ok("已切换，请重新读取窗口".to_string().into());
            }
            "click_element" => self.act("click", json!({ "element_token": token()? })).await?,
            "type_into_element" => {
                self.act("type_text", json!({ "text": text_arg(args, "text")?, "element_token": token()? })).await?
            }
            "set_element_value" => {
                self.act("set_value", json!({ "value": text_arg(args, "value")?, "element_token": token()? })).await?
            }
            "invoke_menu" => {
                let path = args["path"].as_array().filter(|path| (1..=16).contains(&path.len()) && path.iter().all(Value::is_string));
                self.act("invoke_menu", json!({ "path": path.ok_or("path 要写 1 到 16 个菜单名")? })).await?
            }
            "type_text" => self.act("type_text", json!({ "text": text_arg(args, "text")? })).await?,
            "press_key" => {
                let (chords, repeat) = (parse_keys(text_arg(args, "keys")?)?, int_arg(args, "repeat", 1, 1..=100)?);
                let mut last = String::new();
                for _ in 0..repeat {
                    for chord in &chords {
                        last = self.act("press_key", driver_key(chord, cfg!(target_os = "macos"))).await?;
                        pause(SETTLE).await;
                    }
                }
                return Ok(last.into());
            }
            "click_at" => {
                let (x, y) = self.point(args, "x", "y")?;
                let button = if args["button"] == "right" { "right" } else { "left" };
                let count = int_arg(args, "count", 1, 1..=2)?;
                self.act("click", json!({ "x": x, "y": y, "button": button, "count": count })).await?
            }
            "scroll_at" => {
                let (x, y) = self.point(args, "x", "y")?;
                let amount = int_arg(args, "amount", 3, 1..=50)?;
                self.act("scroll", json!({ "x": x, "y": y, "direction": text_arg(args, "direction")?, "amount": amount })).await?
            }
            "drag" => {
                let (from, to) = (self.point(args, "from_x", "from_y")?, self.point(args, "to_x", "to_y")?);
                self.act("drag", json!({ "from_x": from.0, "from_y": from.1, "to_x": to.0, "to_y": to.1 })).await?
            }
            _ => return Err(format!("没有这个工具：{name}")),
        };
        pause(SETTLE).await;
        Ok(text.into())
    }
}

const SETTLE: Duration = Duration::from_millis(200);

/// 只是看，不改动窗口的工具。其余的都要用户先允许操作这个应用。
pub fn only_looks(name: &str) -> bool {
    ["read_window", "screenshot", "list_windows", "switch_window"].contains(&name)
}

/// 从 `window_point=(12.0, 34.5)` 里取出坐标
fn window_point(text: &str) -> Option<(f64, f64)> {
    let (inside, _) = text.split_once("window_point=(")?.1.split_once(')')?;
    let (x, y) = inside.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Cua Driver 在 Mac 上按系统的叫法：delete 是退格，forwarddelete 才是向后删。
fn driver_key(chord: &Chord, mac: bool) -> Value {
    let lower = chord.key.to_lowercase();
    let key = match lower.as_str() {
        "enter" => "return",
        "esc" => "escape",
        "page_up" => "pageup",
        "page_down" => "pagedown",
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        "backspace" if mac => "delete",
        "delete" if mac => "forwarddelete",
        key => key,
    };
    let modifiers: Vec<_> = chord
        .modifiers
        .iter()
        .map(|modifier| match modifier {
            Modifier::Alt => "alt",
            Modifier::Ctrl => "ctrl",
            Modifier::Cmd => "cmd",
            Modifier::Shift => "shift",
        })
        .collect();
    json!({ "key": key, "modifiers": modifiers })
}

/// 按界面元素操作比坐标可靠，后台也最稳，所以放在前面。
pub fn definitions() -> Vec<ToolDef> {
    let token = json!({ "type": "string", "description": "snapshot_id:N" });
    let x = json!({ "type": "number", "description": "截图里的横坐标，像素" });
    let y = json!({ "type": "number", "description": "截图里的纵坐标，像素" });
    vec![
        ToolDef::new(
            "read_window",
            "读取当前窗口的界面元素树。树里第 [N] 行的 element_token 是「snapshot_id:N」。每次读取后旧的 token 失效。元素很多时用 query 只看匹配的部分。",
            json!({ "query": { "type": "string", "description": "只返回匹配这段文字的元素" } }),
            &[],
        ),
        ToolDef::new(
            "click_element",
            "在后台点击 read_window 返回的一个元素。",
            json!({ "element_token": token }),
            &["element_token"],
        ),
        ToolDef::new(
            "type_into_element",
            "让一个文本框获得焦点并输入文字。",
            json!({ "element_token": token, "text": { "type": "string" } }),
            &["element_token", "text"],
        ),
        ToolDef::new(
            "set_element_value",
            "直接设置一个元素的值，适合下拉菜单、滑块，或要整段替换的文本框。",
            json!({ "element_token": token, "value": { "type": "string" } }),
            &["element_token", "value"],
        ),
        ToolDef::new(
            "invoke_menu",
            "在后台执行应用菜单栏里的一项，例如 [\"File\", \"New\"]。菜单文字要和应用当前语言一致。",
            json!({ "path": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": 16 } }),
            &["path"],
        ),
        ToolDef::new("type_text", "在窗口里当前有焦点的地方输入文字。", json!({ "text": { "type": "string" } }), &["text"]),
        ToolDef::new(
            "press_key",
            "按键或快捷键，例如 Enter、cmd+a。多个按键用空格隔开。",
            json!({
                "keys": { "type": "string" },
                "repeat": { "type": "integer", "minimum": 1, "maximum": 100, "default": 1 },
            }),
            &["keys"],
        ),
        ToolDef::new("list_windows", "列出这个应用打开的窗口。", json!({}), &[]),
        ToolDef::new(
            "switch_window",
            "换成这个应用的另一个窗口，会先问用户同不同意。只在任务确实需要那个窗口时用，不要为了找东西逐个查看。",
            json!({ "window_id": { "type": "integer" } }),
            &["window_id"],
        ),
        wait(),
        ToolDef::new("screenshot", "截取当前窗口。", json!({}), &[]).with_vision(),
        ToolDef::new(
            "click_at",
            "按最近一次截图里的坐标点击。优先用 click_element。",
            json!({
                "x": x,
                "y": y,
                "button": { "type": "string", "enum": ["left", "right"], "default": "left" },
                "count": { "type": "integer", "minimum": 1, "maximum": 2, "default": 1, "description": "2 是双击" },
            }),
            &["x", "y"],
        )
        .with_vision(),
        ToolDef::new(
            "scroll_at",
            "在最近一次截图里的某个坐标上滚动。",
            json!({
                "x": x,
                "y": y,
                "direction": { "type": "string", "enum": ["up", "down", "left", "right"] },
                "amount": { "type": "integer", "minimum": 1, "maximum": 50, "default": 3 },
            }),
            &["x", "y", "direction"],
        )
        .with_vision(),
        ToolDef::new(
            "drag",
            "在最近一次截图里从一个坐标拖到另一个坐标。",
            json!({ "from_x": x, "from_y": y, "to_x": x, "to_y": y }),
            &["from_x", "from_y", "to_x", "to_y"],
        )
        .with_vision(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{FutureExt as _, executor::block_on};
    use std::cell::Cell;

    #[derive(Clone, Default)]
    struct Fake {
        windows: Rc<RefCell<Vec<DesktopWindow>>>,
        acts: Rc<RefCell<Vec<(&'static str, Value)>>>,
        reads: Rc<Cell<usize>>,
    }

    #[async_trait::async_trait(?Send)]
    impl Driver for Fake {
        async fn windows(&self, _: &str, _: &DesktopApp) -> Result<Vec<DesktopWindow>, String> {
            Ok(self.windows.borrow().clone())
        }

        async fn launch(&self, _: &str, _: &DesktopApp) -> Result<Vec<DesktopWindow>, String> {
            Ok(self.windows.borrow().clone())
        }

        async fn call(&self, _: &'static str, _: Value) -> Result<Reply, String> {
            self.reads.set(self.reads.get() + 1);
            let data = json!({ "screenshot_width": 600, "screenshot_height": 400 });
            Ok(Reply { text: "内容".into(), image: Some(("AA".into(), "image/png".into())), data })
        }

        async fn act(&self, tool: &'static str, args: Value) -> Result<Reply, String> {
            self.acts.borrow_mut().push((tool, args));
            Ok(Reply { text: "ok window_point=(300, 100.0)".into(), ..Reply::default() })
        }
    }

    fn open(id: u64, title: &str) -> DesktopWindow {
        DesktopWindow { id, pid: 7, title: title.into(), width: 600., height: 400. }
    }

    fn session(windows: &[DesktopWindow]) -> (WindowSession, Fake, Receiver<()>) {
        let fake = Fake::default();
        *fake.windows.borrow_mut() = windows.to_vec();
        let (session, changes) = WindowSession::new(fake.clone(), "12345678-9", "文本编辑", DesktopApp::default());
        (session, fake, changes)
    }

    fn answer(allow: bool, asked: &Rc<Cell<usize>>) -> Confirm {
        let asked = asked.clone();
        Rc::new(move |_| {
            asked.set(asked.get() + 1);
            async move { allow }.boxed_local()
        })
    }

    fn run(session: &WindowSession, name: &str, args: Value) -> Result<Output, String> {
        block_on(session.run(name, &args, true, async |_| {}))
    }

    #[test]
    fn acts_only_on_a_window_it_has_read() {
        let (session, fake, _changes) = session(&[open(1, "甲"), open(2, "乙")]);
        block_on(session.begin(answer(false, &Rc::default()))).unwrap();
        let typed = json!({ "text": "x" });
        assert!(run(&session, "type_text", typed.clone()).unwrap_err().contains("还没有读取过"));
        assert!(run(&session, "read_window", json!({})).unwrap().text.contains("当前是「甲」"));
        run(&session, "type_text", typed.clone()).unwrap();
        block_on(session.choose(2)).unwrap();
        assert!(run(&session, "type_text", typed).unwrap_err().contains("当前窗口是「乙」"));
        assert_eq!(fake.acts.borrow().len(), 1);
        assert_eq!(fake.acts.borrow()[0].1["session"], "grimaud-12345678");
    }

    #[test]
    fn a_closed_window_is_never_swapped_for_another() {
        let (session, fake, _changes) = session(&[open(1, "甲"), open(2, "乙")]);
        block_on(session.begin(answer(true, &Rc::default()))).unwrap();
        run(&session, "read_window", json!({})).unwrap();
        *fake.windows.borrow_mut() = vec![open(2, "乙")];
        let result = run(&session, "set_element_value", json!({ "element_token": "s:1", "value": "x" }));
        assert!(result.unwrap_err().contains("没有执行"));
        assert!(fake.acts.borrow().is_empty());
    }

    #[test]
    fn other_windows_need_a_yes() {
        let (session, fake, _changes) = session(&[open(1, "甲"), open(2, "乙")]);
        let asked = Rc::default();
        block_on(session.begin(answer(false, &asked))).unwrap();
        run(&session, "read_window", json!({})).unwrap();
        assert!(run(&session, "switch_window", json!({ "window_id": 2 })).unwrap_err().contains("没有允许"));
        assert_eq!(session.view().current.unwrap().id, 1);
        // 原窗口关掉后自动换到的那个，也不能直接读
        *fake.windows.borrow_mut() = vec![open(2, "乙")];
        assert!(run(&session, "read_window", json!({})).unwrap_err().contains("没有允许"));
        assert_eq!((fake.reads.get(), asked.get()), (1, 2));
        session.end();
        assert!(run(&session, "read_window", json!({})).is_err());
        session.state.borrow_mut().confirm = Some(answer(true, &asked));
        run(&session, "switch_window", json!({ "window_id": 2 })).unwrap();
        run(&session, "read_window", json!({})).unwrap();
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn tells_the_panel_only_about_changes() {
        let (session, fake, changes) = session(&[open(1, ""), open(2, "乙")]);
        block_on(session.refresh(false)).unwrap();
        assert!(changes.try_recv().is_ok());
        block_on(session.refresh(false)).unwrap();
        assert!(changes.try_recv().is_err());
        *fake.windows.borrow_mut() = vec![open(2, "乙"), open(1, "note.txt")];
        block_on(session.refresh(false)).unwrap();
        assert!(changes.try_recv().is_ok());
        assert_eq!(session.view().current.unwrap().title, "note.txt");
    }

    #[test]
    fn coordinates_stay_inside_the_last_screenshot() {
        let (session, _, _changes) = session(&[open(1, "甲")]);
        block_on(session.begin(answer(false, &Rc::default()))).unwrap();
        assert!(run(&session, "click_at", json!({ "x": 1, "y": 1 })).unwrap_err().contains("先截图"));
        run(&session, "screenshot", json!({})).unwrap();
        assert!(run(&session, "click_at", json!({ "x": 600, "y": 1 })).unwrap_err().contains("之外"));
        run(&session, "click_at", json!({ "x": 150, "y": 100 })).unwrap();
        assert_eq!(session.pointer().map(|pointer| (pointer.x, pointer.y)), Some((0.25, 0.25)));
        run(&session, "click_element", json!({ "element_token": "s:1" })).unwrap();
        assert_eq!(session.pointer().map(|pointer| (pointer.x, pointer.y)), Some((0.5, 0.25)));
    }

    #[test]
    fn names_keys_the_way_the_driver_does() {
        let key = |text: &str, mac| driver_key(&parse_keys(text).unwrap()[0], mac);
        assert_eq!(key("Backspace", true)["key"], "delete");
        assert_eq!(key("Delete", true)["key"], "forwarddelete");
        assert_eq!(key("Backspace", false)["key"], "backspace");
        assert_eq!(key("cmd+shift+Enter", true), json!({ "key": "return", "modifiers": ["cmd", "shift"] }));
    }
}

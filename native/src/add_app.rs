//! “添加应用”对话框的内容。

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::desktop::{Desktop, InstalledApp};
use crate::store::DesktopApp;
use crate::theme::app_icon;

const SUGGESTED: [(&str, &str); 4] = [
    ("Gmail", "https://mail.google.com/"),
    ("Google 日历", "https://calendar.google.com/"),
    ("Notion", "https://www.notion.so/"),
    ("GitHub", "https://github.com/"),
];

/// 列表里最多显示这么多，再多就让用户搜索
const MAX_SHOWN: usize = 60;

/// 用户要加的应用
pub enum Submit {
    Web { url: String, name: String },
    Desktop { name: String, target: DesktopApp },
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Web,
    Desktop,
}

pub struct AddApp {
    url: Entity<InputState>,
    name: Entity<InputState>,
    kind: Kind,
    desktop: Desktop,
    search: Entity<InputState>,
    /// 第一次点开“Mac 软件”时才读
    installed: Option<Vec<InstalledApp>>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Submit> for AddApp {}

impl Focusable for AddApp {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.url.focus_handle(cx)
    }
}

impl AddApp {
    pub fn new(desktop: Desktop, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let url = cx.new(|cx| InputState::new(window, cx).placeholder("mail.google.com"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("可不填"));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索软件"));
        let mut subscriptions: Vec<_> = [&url, &name]
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit(cx);
                    }
                })
            })
            .into();
        subscriptions.push(cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()));
        Self { url, name, kind: Kind::Web, desktop, search, installed: None, error: None, _subscriptions: subscriptions }
    }

    fn turn_to(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = kind;
        self.error = None;
        let field = if kind == Kind::Web { &self.url } else { &self.search };
        field.focus_handle(cx).focus(window, cx);
        cx.notify();
        if kind == Kind::Web || self.installed.is_some() {
            return;
        }
        let desktop = self.desktop.clone();
        cx.spawn(async move |this, cx| {
            let result = desktop.installed_apps().await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(apps) => this.installed = Some(apps),
                    Err(error) => {
                        tracing::warn!("读不到已安装的软件：{error}");
                        this.error = Some("读不到已安装的软件列表".into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let url = self.url.read(cx).value().to_string();
        let name = self.name.read(cx).value().to_string();
        cx.emit(Submit::Web { url, name });
    }

    fn web(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let field = |label: &'static str, input: &Entity<InputState>| {
            v_flex()
                .gap_1p5()
                .child(div().text_size(px(12.)).text_color(theme.muted_foreground).child(label))
                .child(Input::new(input))
        };
        v_flex()
            .gap_4()
            .child(field("网址", &self.url))
            .child(field("名称", &self.name))
            .child(
                h_flex()
                    .justify_end()
                    .child(Button::new("add").primary().label("添加").on_click(cx.listener(|this, _, _, cx| this.submit(cx)))),
            )
            .child(
                h_flex().flex_wrap().gap_2().pt_4().border_t_1().border_color(theme.border).children(SUGGESTED.map(|(name, url)| {
                    h_flex()
                        .id(name)
                        .gap_2()
                        .p_1p5()
                        .pr_3()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(theme.border)
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(app_icon(name, 24.))
                        .child(name)
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(Submit::Web { url: url.into(), name: name.into() })))
                })),
            )
    }
}

impl AddApp {
    fn installed(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let wanted = self.search.read(cx).value().trim().to_lowercase();
        let apps = self.installed.iter().flatten().filter(|app| app.name.to_lowercase().contains(&wanted)).take(MAX_SHOWN);
        v_flex().gap_3().child(Input::new(&self.search)).child(
            v_flex()
                .id("installed")
                .h(px(320.))
                .overflow_y_scroll()
                .when(self.installed.is_none() && self.error.is_none(), |this| {
                    this.child(div().text_color(theme.muted_foreground).child("正在读取软件列表"))
                })
                .children(apps.enumerate().map(|(index, app)| {
                    let (name, target) = (app.name.clone(), app.target.clone());
                    h_flex()
                        .id(index)
                        .flex_shrink_0()
                        .gap_2p5()
                        .p_1p5()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|this| this.bg(theme.accent))
                        .child(app_icon(&app.name, 28.))
                        .child(div().flex_1().min_w_0().truncate().child(app.name.clone()))
                        .when(app.running, |this| {
                            this.child(div().text_size(px(12.)).text_color(theme.muted_foreground).child("已打开"))
                        })
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(Submit::Desktop { name: name.clone(), target: target.clone() });
                        }))
                })),
        )
    }
}

impl Render for AddApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tab = |id: &'static str, label: &'static str, kind: Kind| {
            div()
                .id(id)
                .flex_1()
                .py_1()
                .text_center()
                .rounded(px(7.))
                .cursor_pointer()
                .when(self.kind == kind, |this| this.bg(theme.background).font_weight(FontWeight::MEDIUM).shadow_sm())
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.turn_to(kind, window, cx)))
        };
        let tabs = h_flex()
            .p_0p5()
            .rounded(px(9.))
            .bg(theme.muted)
            .child(tab("web", "网页", Kind::Web))
            .child(tab("desktop", "Mac 软件", Kind::Desktop));
        let content = match self.kind {
            Kind::Web => self.web(cx),
            Kind::Desktop => self.installed(cx),
        };
        v_flex()
            .gap_4()
            .child(tabs)
            .child(content)
            .when_some(self.error.clone(), |this, error| this.child(div().text_color(theme.danger).child(error)))
    }
}

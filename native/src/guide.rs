//! 授权用的悬浮窗：打开对应的系统设置页，停在它旁边，把里面的图标拖进列表就完成授权。
//! 授权好一项自动换下一项。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use ::gpui::{ExternalDragPayload, FileDragPaths};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::desktop::{Desktop, Permissions};
use crate::store::{read_json, write_json};

const WIDTH: f32 = 460.;
const HEIGHT: f32 = 132.;
const GAP: f32 = 12.;
const CHECK_EVERY: Duration = Duration::from_millis(700);
/// 一直找不到系统设置的窗口，就先放在屏幕下方
const GIVE_UP_AFTER: Duration = Duration::from_secs(4);
/// 拖完这么久还没重启，多半是系统没弹提示，才给出我们自己的重开按钮
const RELAUNCH_AFTER: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Accessibility,
    ScreenRecording,
}

impl Step {
    fn next(status: Permissions) -> Option<Self> {
        match status {
            Permissions { accessibility: false, .. } => Some(Self::Accessibility),
            Permissions { screen_recording: false, .. } => Some(Self::ScreenRecording),
            _ => None,
        }
    }

    fn settings_url(self) -> &'static str {
        match self {
            Self::Accessibility => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
            Self::ScreenRecording => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
        }
    }
}

/// 正在进行的授权，同时只有一个
#[derive(Default)]
pub struct PermissionGuide {
    task: Option<Task<()>>,
    data: PathBuf,
}

impl Global for PermissionGuide {}

impl PermissionGuide {
    pub fn init(data: &Path, cx: &mut App) {
        cx.set_global(Self { task: None, data: data.into() });
    }

    pub fn start(desktop: Desktop, cx: &mut App) {
        // 再点一次就重来，会重新打开系统设置；旧的悬浮窗随任务一起关掉
        let data = cx.global::<Self>().data.clone();
        let task = cx.spawn(async move |cx| run(desktop, data, cx).await);
        cx.global_mut::<Self>().task = Some(task);
    }
}

/// 任务不管怎么结束，悬浮窗都要关掉
struct Card {
    window: WindowHandle<Guide>,
    cx: AsyncApp,
}

impl Drop for Card {
    fn drop(&mut self) {
        let window = self.window;
        self.cx.spawn(async move |cx| window.update(cx, |_, window, _| window.remove_window()).ok()).detach();
    }
}

async fn run(desktop: Desktop, data: PathBuf, cx: &mut AsyncApp) {
    let bundle = bundle_path();
    if Step::next(Permissions::current()).is_none() {
        return;
    }
    if let Some(bundle) = &bundle {
        clear_stale(bundle, &data, cx).await;
    }
    let Ok(card) = open(bundle, cx) else { return };
    let (started, mut step, mut shown_at) = (Instant::now(), None, None);
    while let Some(next) = Step::next(Permissions::current()) {
        // 用户点了“以后再说”，窗口已经没了
        let Ok(()) = card.window.update(cx, |guide, _, cx| guide.advance(next, cx)) else { return };
        if step != Some(next) {
            step = Some(next);
            cx.update(|cx| cx.open_url(next.settings_url()));
        }
        // 跟着系统设置窗口走。先找到它再显示，免得悬浮窗出来后又跳位置
        let target = desktop.system_settings().await.ok().map(|bounds| Rect {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        });
        let place = match target {
            Some(target) => platform::work_area(Some(target)).map(|area| beside(target, area)),
            None if shown_at.is_none() && started.elapsed() > GIVE_UP_AFTER => platform::work_area(None).map(fallback),
            None => None,
        };
        if let Some(place) = place.filter(|place| shown_at != Some(*place)) {
            card.window.update(cx, |_, window, _| platform::show_at(window, place)).ok();
            shown_at = Some(place);
        }
        cx.background_executor().timer(CHECK_EVERY).await;
    }
    drop(card);
    cx.update(|cx| cx.activate(true));
}

fn open(bundle: Option<PathBuf>, cx: &mut AsyncApp) -> anyhow::Result<Card> {
    let bounds = Bounds::new(Point::default(), size(px(WIDTH), px(HEIGHT)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        show: false,
        // 点它、从它里面拖东西，都不会让系统设置失去焦点
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let window = cx.open_window(options, |_, cx| {
        cx.new(|_| Guide { bundle, step: Step::Accessibility, dragged: None, offer_relaunch: false })
    })?;
    Ok(Card { window, cx: cx.clone() })
}

/// Grimaud.app 本身的路径；没有打包时没有
fn bundle_path() -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.ancestors().nth(3)?.to_path_buf();
    (path.extension()? == "app").then_some(path)
}

/// 重新打包后签名变了的话，列表里的旧条目看着是开的，其实已经失效，还会挡住新的授权。
/// 只清 Grimaud 自己的、还没生效的条目，而且每次打包后只清一次，免得把刚给的授权又清掉。
async fn clear_stale(bundle: &Path, data: &Path, cx: &AsyncApp) {
    let file = data.join("permission-reset.json");
    let changed = std::env::current_exe().and_then(|path| path.metadata()?.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let time = changed.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_millis();
    let build = format!("{}@{time}", bundle.display());
    if read_json::<String>(&file).is_ok_and(|last| last == build) {
        return;
    }
    let status = Permissions::current();
    let services = [(status.accessibility, "Accessibility"), (status.screen_recording, "ScreenCapture")];
    cx.background_spawn(async move {
        for (_, service) in services.iter().filter(|(granted, _)| !granted) {
            let result = std::process::Command::new("/usr/bin/tccutil").args(["reset", service, crate::DATA_NAME]).status();
            if !result.as_ref().is_ok_and(|status| status.success()) {
                tracing::warn!("没能清掉旧的授权 {service}：{result:?}");
            }
        }
        write_json(&file, &build).ok();
    })
    .await;
}

/// 屏幕上的一块，左上角是主屏幕的左上角
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// 固定放在系统设置右边；放不下放左边；两边都不够才压在窗口底部。
fn beside(target: Rect, area: Rect) -> (f64, f64) {
    let (width, height, gap) = (f64::from(WIDTH), f64::from(HEIGHT), f64::from(GAP));
    let y = (target.y + 120.).min(area.y + area.height - height).max(area.y).round();
    let right = target.x + target.width + gap;
    if right + width <= area.x + area.width {
        return (right.round(), y);
    }
    let left = target.x - gap - width;
    if left >= area.x {
        return (left.round(), y);
    }
    let bottom = (target.y + target.height).min(area.y + area.height) - height - gap;
    ((target.x + (target.width - width) / 2.).round(), bottom.round())
}

fn fallback(area: Rect) -> (f64, f64) {
    let x = area.x + (area.width - f64::from(WIDTH)) / 2.;
    (x.round(), area.y + area.height - f64::from(HEIGHT) - 40.)
}

struct Guide {
    bundle: Option<PathBuf>,
    step: Step,
    dragged: Option<Instant>,
    offer_relaunch: bool,
}

/// 被拖着走的图标
struct Dragged;

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        img("logo.png").size(px(48.))
    }
}

impl Guide {
    fn advance(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.step != step {
            self.step = step;
            self.dragged = None;
        }
        self.offer_relaunch = step == Step::ScreenRecording && self.dragged.is_some_and(|at| at.elapsed() > RELAUNCH_AFTER);
        cx.notify();
    }
}

impl Render for Guide {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (title, hint) = match self.step {
            Step::Accessibility => ("1/2　辅助功能", "拖好后会自动到下一步。"),
            Step::ScreenRecording => ("2/2　屏幕录制", "系统提示“退出并重新打开”时，点它就完成了。"),
        };
        let (guide, bundle) = (cx.weak_entity(), self.bundle.clone());
        h_flex()
            .size_full()
            .gap_4()
            .px_4()
            .bg(theme.background)
            .text_color(theme.foreground)
            .text_size(px(13.))
            .border_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .id("app-icon")
                    .flex_shrink_0()
                    .w(px(92.))
                    .py_2p5()
                    .gap_1()
                    .items_center()
                    .rounded(px(10.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme.primary)
                    .cursor_grab()
                    .text_size(px(12.))
                    .child(img("logo.png").size(px(48.)))
                    .child("Grimaud")
                    .on_drag(Dragged, |_, _, _, cx| cx.new(|_| Dragged))
                    // 光标离开悬浮窗后，换成系统的文件拖拽
                    .external_drag_payload(move |_: &Dragged, _, cx| {
                        guide.update(cx, |guide, _| guide.dragged = Some(Instant::now())).ok();
                        // 不标成文件夹，否则拖着的图标会是文件夹的样子
                        Some(ExternalDragPayload::Files(FileDragPaths::new([(bundle.clone()?, false)])))
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(
                        div().text_color(theme.muted_foreground).child(format!("把左边的图标拖进系统设置的列表里。{hint}")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .when(self.offer_relaunch, |this| {
                                this.child(
                                    Button::new("relaunch")
                                        .small()
                                        .label("系统没提示？重新打开")
                                        .on_click(|_, _, cx| cx.restart()),
                                )
                            })
                            .child(Button::new("later").small().label("以后再说").on_click(|_, window, _| window.remove_window())),
                    ),
            )
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use gpui_kit::Window;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSScreen, NSView};
    use objc2_foundation::{NSPoint, NSRect};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    use super::Rect;

    /// AppKit 的纵坐标从主屏幕的左下角往上数
    fn primary_height(main: MainThreadMarker) -> Option<f64> {
        Some(NSScreen::screens(main).firstObject()?.frame().size.height)
    }

    /// 窗口所在屏幕去掉菜单栏和 Dock 后的范围；没给窗口时用主屏幕
    pub fn work_area(target: Option<Rect>) -> Option<Rect> {
        let main = MainThreadMarker::new()?;
        let height = primary_height(main)?;
        let convert = |rect: NSRect| Rect {
            x: rect.origin.x,
            y: height - rect.origin.y - rect.size.height,
            width: rect.size.width,
            height: rect.size.height,
        };
        let overlap = |screen: &Retained<NSScreen>| {
            let Some(target) = target else { return 0. };
            let screen = convert(screen.frame());
            let side = |a: f64, a_size: f64, b: f64, b_size: f64| ((a + a_size).min(b + b_size) - a.max(b)).max(0.);
            side(screen.x, screen.width, target.x, target.width) * side(screen.y, screen.height, target.y, target.height)
        };
        let screens = NSScreen::screens(main);
        let best = screens.iter().max_by(|a, b| overlap(a).total_cmp(&overlap(b))).filter(|screen| overlap(screen) > 0.);
        Some(convert(best.or_else(|| screens.firstObject())?.visibleFrame()))
    }

    /// 移到这里并显示出来，不抢焦点
    pub fn show_at(window: &Window, (x, y): (f64, f64)) {
        let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
        // SAFETY: GPUI 给的是它自己的视图，这时还活着；retain 后可以留到下一轮用
        let Some(view) = (unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }) else { return };
        let view = objc2::MainThreadMarker::new().map(|main| dispatch2::MainThreadBound::new(view, main));
        let Some(view) = view else { return };
        // 移动窗口会立刻通知 GPUI，这时它正占着自己的状态，所以排到下一轮
        dispatch2::DispatchQueue::main().exec_async(move || {
            let Some(main) = MainThreadMarker::new() else { return };
            let (Some(window), Some(height)) = (view.get(main).window(), primary_height(main)) else { return };
            window.setFrameOrigin(NSPoint::new(x, height - y - window.frame().size.height));
            window.orderFrontRegardless();
        });
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use gpui_kit::Window;

    use super::Rect;

    pub fn work_area(_: Option<Rect>) -> Option<Rect> {
        None
    }

    pub fn show_at(_: &Window, _: (f64, f64)) {}
}

#[cfg(test)]
mod tests {
    use super::{Permissions, Rect, Step, beside};

    const SCREEN: Rect = Rect { x: 0., y: 33., width: 1512., height: 900. };

    #[test]
    fn stays_beside_the_settings_window() {
        let settings = |x| Rect { x, y: 33., width: 723., height: 887. };
        assert_eq!(beside(settings(21.), SCREEN), (756., 153.));
        assert_eq!(beside(settings(780.), SCREEN), (308., 153.));
        assert_eq!(beside(settings(100.), Rect { width: 900., ..SCREEN }).1, 776.);
    }

    #[test]
    fn asks_for_one_permission_at_a_time() {
        let next = |accessibility, screen_recording| Step::next(Permissions { accessibility, screen_recording });
        assert_eq!(next(false, false), Some(Step::Accessibility));
        assert_eq!(next(true, false), Some(Step::ScreenRecording));
        assert_eq!(next(true, true), None);
    }
}

//! The [`WebView`] entity: one page, its state and its events.

use std::ops::Range;
use std::path::PathBuf;

use cef::*;
use gpui::{
    AnyWindowHandle, App, AppContext as _, Bounds, Context, DragMoveEvent, EntityInputHandler,
    EventEmitter, ExternalPaths, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, ParentElement as _, Pixels, Render, Styled as _, Task,
    UTF16Selection, Window, div, px,
};

use crate::browser::{self, Drag, PageEvent, PageRef};
use crate::element::WebViewElement;
use crate::runtime::Profile;
use crate::types::{LoadFailure, WebViewEvent};

/// On Linux the page's own clipboard can't reach the system's (off-screen,
/// Chromium has no window of its own to hold it), so copy and paste go
/// through GPUI, which has the user's key press.
const CLIPBOARD_THROUGH_GPUI: bool = cfg!(target_os = "linux");

/// Reads the selection, in a text field or the page.
const SELECTION_JS: &str = "(() => { const e = document.activeElement; \
if (e && (e.tagName === 'INPUT' || e.tagName === 'TEXTAREA') && typeof e.selectionStart === 'number') \
return e.value.substring(e.selectionStart, e.selectionEnd); return String(getSelection()); })()";

/// A web page. Render it as a child element to show it; pages that aren't
/// drawn keep running off screen.
pub struct WebView {
    pub(crate) page: PageRef,
    focus: FocusHandle,
    /// Whether CEF was last told the page has focus.
    pub(crate) focused: bool,
    pub(crate) pressed: Vec<MouseButton>,
    pub(crate) hovered: bool,
    pub(crate) modifiers: Modifiers,
    pub(crate) window: Option<AnyWindowHandle>,
    /// Files dragged in from other apps, while they are over the page.
    files: Option<Drag>,
    files_at: Option<MouseEvent>,
    /// A URL to load once the browser exists.
    pending_url: Option<String>,
    error: Option<String>,
    _wake: Task<()>,
}

impl EventEmitter<WebViewEvent> for WebView {}

impl Focusable for WebView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl WebView {
    /// A page in `profile` showing `url`. Starts the browser engine with the
    /// first page.
    pub fn new(profile: &Profile, url: &str, cx: &mut Context<Self>) -> Self {
        let page = browser::new_page(profile.clone());
        page.borrow_mut().url = url.to_string();
        let mut view = Self::adopt(page, cx);
        if let Err(err) = browser::create_browser(&view.page, url) {
            tracing::warn!("web view: {err}");
            view.error = Some(err);
        }
        view
    }

    /// A web view for a page Chromium already created (a popup).
    fn adopt(page: PageRef, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        {
            let mut p = page.borrow_mut();
            p.notify = Some(tx);
            p.notify_pending = false;
        }
        let wake = cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.flush(cx)).is_err() {
                    return;
                }
            }
        });
        let view = Self {
            page,
            focus: cx.focus_handle(),
            focused: false,
            pressed: Vec::new(),
            hovered: false,
            modifiers: Modifiers::default(),
            window: None,
            files: None,
            files_at: None,
            pending_url: None,
            error: None,
            _wake: wake,
        };
        // Events may have queued before there was anyone to tell.
        view.page.borrow_mut().wake();
        view
    }

    /// Turns what the page reported into events, and redraws.
    fn flush(&mut self, cx: &mut Context<Self>) {
        browser::run_deferred();
        let events = {
            let mut page = self.page.borrow_mut();
            page.notify_pending = false;
            std::mem::take(&mut page.events)
        };
        if let Some(url) = self.pending_url.take() {
            self.load_url(&url);
        }
        for event in events {
            let event = match event {
                PageEvent::Title => WebViewEvent::TitleChanged,
                PageEvent::Url => {
                    self.refocus();
                    WebViewEvent::UrlChanged
                }
                PageEvent::Loading => {
                    self.refocus();
                    WebViewEvent::LoadingChanged
                }
                PageEvent::Favicon => WebViewEvent::FaviconChanged,
                PageEvent::LoadFailed => WebViewEvent::LoadFailed,
                PageEvent::NavigationBlocked(url) => WebViewEvent::NavigationBlocked { url },
                PageEvent::Popup {
                    page,
                    url,
                    disposition,
                    user_gesture,
                } => {
                    let popup = cx.new(|cx| WebView::adopt(page, cx));
                    WebViewEvent::NewWindow {
                        popup,
                        url,
                        disposition,
                        user_gesture,
                    }
                }
                PageEvent::JsDialog(dialog) => WebViewEvent::JsDialog(dialog),
                PageEvent::JsDialogClosed => WebViewEvent::JsDialogClosed,
                PageEvent::FileChooser(chooser) => WebViewEvent::FileChooser(chooser),
                PageEvent::ContextMenu(menu) => WebViewEvent::ContextMenu(menu),
                PageEvent::DownloadStarted { name, path } => {
                    WebViewEvent::DownloadStarted { name, path }
                }
                PageEvent::DownloadFinished { name, path, ok } => {
                    WebViewEvent::DownloadFinished { name, path, ok }
                }
                PageEvent::Crashed => WebViewEvent::Crashed,
                PageEvent::Ready => WebViewEvent::Ready,
                PageEvent::Closed => WebViewEvent::Closed,
                PageEvent::Keystroke(keystroke) => {
                    if let Some(window) = self.window {
                        cx.defer(move |cx| {
                            window
                                .update(cx, |_, window, cx| {
                                    window.dispatch_keystroke(keystroke, cx);
                                })
                                .ok();
                        });
                    }
                    continue;
                }
            };
            cx.emit(event);
        }
        cx.notify();
    }

    fn host(&self) -> Option<BrowserHost> {
        self.page.borrow().host()
    }

    fn browser(&self) -> Option<Browser> {
        self.page.borrow().browser.clone()
    }

    fn main_frame(&self) -> Option<Frame> {
        self.browser()?.main_frame()
    }

    /// Going to another site gives the page a new renderer, which doesn't
    /// know that it has focus: typing would go nowhere.
    fn refocus(&self) {
        if self.focused
            && let Some(host) = self.host()
        {
            host.set_focus(1);
        }
    }

    fn focused_frame(&self) -> Option<Frame> {
        let browser = self.browser()?;
        browser.focused_frame().or_else(|| browser.main_frame())
    }

    /// Why the page couldn't open, if it couldn't.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Tries again to open a page that couldn't ([`Self::error`]), once
    /// [`crate::retry_engine`] lets a failed engine start again. True when
    /// the page is open, or on its way.
    pub fn retry(&mut self, cx: &mut Context<Self>) -> bool {
        if self.error.is_none() {
            return true;
        }
        let url = self.page.borrow().url.clone();
        let result = browser::create_browser(&self.page, &url);
        self.error = result.err();
        cx.notify();
        self.error.is_none()
    }

    pub fn url(&self) -> String {
        self.page.borrow().url.clone()
    }

    pub fn title(&self) -> String {
        self.page.borrow().title.clone()
    }

    pub fn favicon_url(&self) -> Option<String> {
        self.page.borrow().favicon.clone()
    }

    /// Fetches an image (any format the page could show) the way the page
    /// fetches its favicon, without cookies, and returns it as a PNG of its
    /// largest size up to `max_side` pixels.
    pub fn download_image(&self, url: &str, max_side: u32, cx: &App) -> Task<Option<Vec<u8>>> {
        let Some(host) = self.page.borrow().host() else {
            return Task::ready(None);
        };
        let (tx, rx) = futures::channel::oneshot::channel();
        let mut callback = browser::image_callback(tx);
        host.download_image(Some(&url.into()), 1, max_side, 0, Some(&mut callback));
        crate::runtime::schedule_pump(0);
        cx.background_spawn(async move { rx.await.ok().flatten() })
    }

    /// A preloaded document can finish before it has a visible frame.
    pub fn has_frame(&self) -> bool {
        self.page.borrow().presenter.as_ref().is_some_and(|p| p.has_content())
    }

    /// Only persist a successful navigation that can be replayed as a GET.
    pub fn can_restore(&self) -> bool {
        !self.is_loading() && self.failure().is_none()
            && self.host().and_then(|host| host.visible_navigation_entry()).is_some_and(|entry| {
                entry.is_valid() != 0 && entry.has_post_data() == 0 && entry.http_status_code() < 400
            })
    }

    /// Set geometry before the asynchronous browser creation finishes.
    pub fn preload(&self, width: f32, height: f32, scale: f32, zoom: f32) {
        let mut page = self.page.borrow_mut();
        page.preloading = true;
        page.offscreen = true;
        page.geometry.width = width;
        page.geometry.height = height;
        page.geometry.scale = scale;
        page.geometry.zoom = zoom;
    }

    pub fn finish_preload(&self) {
        self.page.borrow_mut().preloading = false;
        if let Some(host) = self.host() {
            host.set_audio_muted(0);
        }
    }

    pub fn is_loading(&self) -> bool {
        self.page.borrow().loading
    }

    pub fn can_go_back(&self) -> bool {
        self.page.borrow().can_go_back
    }

    pub fn can_go_forward(&self) -> bool {
        self.page.borrow().can_go_forward
    }

    /// Whether the page tells its documents they are automated
    /// (`navigator.webdriver`): set it for pages a DevTools client drives.
    /// Pages it opens inherit it. With remote debugging on, Chromium would
    /// otherwise say so on every page, and bot checks turn people away.
    pub fn set_automated(&self, automated: bool) {
        let host = {
            let mut page = self.page.borrow_mut();
            if page.automated == automated {
                return;
            }
            page.automated = automated;
            page.host()
        };
        // Before the browser exists, `on_after_created` sends it.
        if let Some(host) = host {
            crate::browser::send_automation_override(&self.page, &host, automated);
        }
    }

    /// The page's DevTools target id, once [`WebViewEvent::Ready`] came.
    pub fn target_id(&self) -> Option<String> {
        self.page.borrow().target_id.clone()
    }

    /// Why the main document didn't load, until one does.
    pub fn failure(&self) -> Option<LoadFailure> {
        self.page.borrow().failure.clone()
    }

    /// Asks `guard` before the main frame goes anywhere, whoever sends it:
    /// a link, a form, a script, a redirect or [`Self::load_url`]. Pages this
    /// one opens inherit the guard. It must not touch the web view.
    pub fn set_navigation_guard(&self, guard: impl Fn(&str) -> bool + 'static) {
        self.page.borrow_mut().guard = Some(std::rc::Rc::new(guard));
    }

    /// The size the page is laid out for, in logical pixels.
    pub fn size(&self) -> (f32, f32) {
        let geometry = self.page.borrow().geometry;
        (geometry.width, geometry.height)
    }

    pub fn zoom(&self) -> f32 {
        self.page.borrow().geometry.zoom
    }

    /// Makes the page `zoom` times its normal size. Chromium keeps one zoom
    /// per host, so other pages of the same host follow until they navigate.
    pub fn set_zoom(&self, zoom: f32) {
        let (host, level) = {
            let mut page = self.page.borrow_mut();
            page.geometry.zoom = zoom;
            (page.host(), page.geometry.zoom_level())
        };
        if let Some(host) = host {
            browser::apply_zoom(&host, level);
        }
    }

    /// Pages off screen stop drawing, and can't be captured. This keeps the
    /// page drawing, slowly, while something works on it out of sight.
    pub fn set_keep_drawing(&self, keep: bool) {
        self.page.borrow_mut().keep_drawing = keep;
        browser::update_visibility(&self.page);
    }

    pub fn is_closed(&self) -> bool {
        self.page.borrow().closed
    }

    /// Whether a JavaScript dialog waits for an answer.
    pub fn has_dialog(&self) -> bool {
        self.page.borrow().js_dialog.is_some()
    }

    pub fn load_url(&mut self, url: &str) {
        match self.main_frame() {
            Some(frame) => frame.load_url(Some(&url.into())),
            None => self.pending_url = Some(url.to_string()),
        }
    }

    pub fn go_back(&self) {
        if let Some(browser) = self.browser() {
            browser.go_back();
        }
    }

    pub fn go_forward(&self) {
        if let Some(browser) = self.browser() {
            browser.go_forward();
        }
    }

    pub fn reload(&self) {
        if let Some(browser) = self.browser() {
            browser.reload();
        }
    }

    pub fn stop(&self) {
        if let Some(browser) = self.browser() {
            browser.stop_load();
        }
    }

    /// Copies the selection to the clipboard.
    pub fn copy(&self, cx: &mut App) {
        self.copy_or_cut(false, cx);
    }

    /// Cuts the selection to the clipboard.
    pub fn cut(&self, cx: &mut App) {
        self.copy_or_cut(true, cx);
    }

    /// Pastes the clipboard's text.
    pub fn paste_from_clipboard(&self, cx: &mut App) {
        if !CLIPBOARD_THROUGH_GPUI {
            if let Some(frame) = self.focused_frame() {
                frame.paste();
            }
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.insert_text(&text, cx);
        }
    }

    fn copy_or_cut(&self, cut: bool, cx: &mut App) {
        if !CLIPBOARD_THROUGH_GPUI {
            if let Some(frame) = self.focused_frame() {
                if cut { frame.cut() } else { frame.copy() }
            }
            return;
        }
        let read = self.evaluate(SELECTION_JS, cx);
        let frame = self.focused_frame();
        cx.spawn(async move |cx| {
            let Ok(serde_json::Value::String(text)) = read.await else {
                return;
            };
            if text.is_empty() {
                return;
            }
            cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text)));
            if cut && let Some(frame) = frame {
                frame.execute_java_script(
                    Some(&"document.execCommand('delete')".into()),
                    Some(&"".into()),
                    0,
                );
            }
        })
        .detach();
    }

    pub fn select_all(&self) {
        if let Some(frame) = self.focused_frame() {
            frame.select_all();
        }
    }

    pub fn undo(&self) {
        if let Some(frame) = self.focused_frame() {
            frame.undo();
        }
    }

    pub fn redo(&self) {
        if let Some(frame) = self.focused_frame() {
            frame.redo();
        }
    }

    /// Types `text` into the focused element, as if pasted.
    pub fn insert_text(&self, text: &str, cx: &App) {
        self.devtools_call("Input.insertText", serde_json::json!({ "text": text }), cx)
            .detach();
    }

    /// Runs `code` in the page's main frame.
    pub fn execute_javascript(&self, code: &str) {
        if let Some(frame) = self.main_frame() {
            frame.execute_java_script(Some(&code.into()), Some(&"".into()), 0);
        }
    }

    /// Subscribe to page events. A new subscriber replaces the previous one.
    pub fn devtools_events(&self) -> async_channel::Receiver<String> {
        let (tx, rx) = async_channel::bounded(512);
        self.page.borrow_mut().devtools_events = Some(tx);
        rx
    }

    /// Calls a DevTools method on the page; resolves to the JSON result.
    pub fn devtools_call(
        &self,
        method: &str,
        params: serde_json::Value,
        cx: &App,
    ) -> Task<Result<serde_json::Value, String>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        let sent = {
            let mut page = self.page.borrow_mut();
            let id = page.next_devtools_id;
            page.next_devtools_id += 1;
            page.devtools_calls.push((id, tx));
            let message =
                serde_json::json!({ "id": id, "method": method, "params": params }).to_string();
            page.host().map(|host| (host, message))
        };
        let Some((host, message)) = sent else {
            return Task::ready(Err("the page isn't open".into()));
        };
        if host.send_dev_tools_message(Some(message.as_bytes())) == 0 {
            return Task::ready(Err("the page didn't take the call".into()));
        }
        crate::runtime::schedule_pump(0);
        cx.background_spawn(async move {
            let text = rx.await.map_err(|_| "the page closed".to_string())??;
            serde_json::from_str(&text).map_err(|e| e.to_string())
        })
    }

    /// Evaluates a JavaScript expression in the page and returns its value,
    /// once settled when it is a promise. A thrown exception is an error.
    pub fn evaluate(&self, expression: &str, cx: &App) -> Task<Result<serde_json::Value, String>> {
        let call = self.devtools_call(
            "Runtime.evaluate",
            serde_json::json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true,
            }),
            cx,
        );
        cx.background_spawn(async move { evaluation_value(call.await?) })
    }

    /// Answers the open JavaScript dialog.
    pub fn answer_dialog(&mut self, accept: bool, text: Option<&str>) {
        let callback = self.page.borrow_mut().js_dialog.take();
        if let Some(callback) = callback {
            callback.cont(accept as i32, text.map(CefString::from).as_ref());
        }
    }

    /// Answers the open file chooser: the chosen paths, or `None` to cancel.
    pub fn choose_files(&mut self, paths: Option<Vec<PathBuf>>) {
        let callback = self.page.borrow_mut().file_dialog.take();
        let Some(callback) = callback else { return };
        match paths {
            Some(paths) if !paths.is_empty() => {
                let mut list = CefStringList::new();
                for path in paths {
                    list.append(&path.to_string_lossy());
                }
                callback.cont(Some(&mut list));
            }
            _ => callback.cancel(),
        }
    }

    /// Closes the page. [`WebViewEvent::Closed`] follows.
    pub fn close(&self) {
        if let Some(host) = self.host() {
            host.close_browser(1);
        }
    }

    /// Keystrokes the app binds, given back to it when the page has
    /// keyboard focus of its own (Windows).
    pub fn set_app_keystrokes(&self, keystrokes: Vec<Keystroke>) {
        self.page.borrow_mut().app_keystrokes = keystrokes;
    }

    pub(crate) fn send_key(&self, keystroke: &Keystroke, down: bool, held: bool) {
        let Some(event) = crate::input::key_down_up(keystroke, down, held) else {
            return;
        };
        if let Some(host) = self.host() {
            host.send_key_event(Some(&event));
        }
    }

    /// Tells the page about files dragged over it from other apps.
    fn drag_files(&mut self, event: &DragMoveEvent<ExternalPaths>, cx: &App) {
        let Some(host) = self.host() else { return };
        let position = event.event.position;
        if !event.bounds.contains(&position) {
            if self.files.take().is_some() {
                host.drag_target_drag_leave();
            }
            return;
        }
        let at = self.mouse_event(position, event.bounds);
        if self.files.is_none() {
            let Some(data) = drag_data_create() else { return };
            for path in event.drag(cx).paths() {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                data.add_file(
                    Some(&path.to_string_lossy().as_ref().into()),
                    Some(&name.as_ref().into()),
                );
            }
            let copy = browser::operations(cef::sys::cef_drag_operations_mask_t::DRAG_OPERATION_COPY);
            let mut drag = Drag {
                data,
                allowed: copy,
                operation: copy,
                entered: true,
            };
            host.drag_target_drag_enter(Some(&mut drag.data), Some(&at), copy);
            self.files = Some(drag);
        }
        if let Some(files) = &self.files {
            host.drag_target_drag_over(Some(&at), files.allowed);
        }
        self.files_at = Some(at);
    }

    fn drop_files(&mut self) {
        let (Some(_), Some(at), Some(host)) = (self.files.take(), self.files_at.take(), self.host())
        else {
            return;
        };
        host.drag_target_drop(Some(&at));
    }

    fn mouse_event(&self, position: gpui::Point<Pixels>, bounds: Bounds<Pixels>) -> MouseEvent {
        let (x, y) = self.page.borrow().geometry.view_point(
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        );
        MouseEvent { x, y, modifiers: 0 }
    }

    fn type_text(&self, text: &str) {
        let Some(host) = self.host() else { return };
        for event in crate::input::char_events(text, &self.modifiers) {
            host.send_key_event(Some(&event));
        }
    }
}

impl Drop for WebView {
    fn drop(&mut self) {
        // The page goes with its last view.
        if let Ok(page) = self.page.try_borrow()
            && let Some(host) = page.host()
        {
            drop(page);
            host.close_browser(1);
        }
    }
}

impl Render for WebView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("web-view")
            .track_focus(&self.focus)
            .size_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, _| {
                this.modifiers = event.keystroke.modifiers;
                this.send_key(&event.keystroke, true, event.is_held);
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
                this.modifiers = event.keystroke.modifiers;
                this.send_key(&event.keystroke, false, false);
            }))
            .on_drag_move(cx.listener(|this, event, _, cx| this.drag_files(event, cx)))
            .on_drop(cx.listener(|this, _: &ExternalPaths, _, _| this.drop_files()))
            .child(WebViewElement::new(
                cx.entity(),
                self.page.clone(),
                self.focus.clone(),
            ))
    }
}

/// `CefRange::InvalidRange()`: replace nothing. The range is not optional: given
/// a null one, CEF silently drops the whole call.
const NO_REPLACEMENT: cef::Range = cef::Range {
    from: u32::MAX,
    to: u32::MAX,
};

impl EntityInputHandler for WebView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self
            .page
            .borrow()
            .ime
            .composing
            .as_ref()
            .map_or(0, |r| r.end);
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.page.borrow().ime.composing.clone()
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        let composing = self.page.borrow_mut().ime.composing.take();
        if composing.is_some()
            && let Some(host) = self.host()
        {
            host.ime_finish_composing_text(0);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let composing = self.page.borrow_mut().ime.composing.take();
        if composing.is_some() {
            if let Some(host) = self.host() {
                host.ime_commit_text(Some(&text.into()), Some(&NO_REPLACEMENT), 0);
            }
        } else {
            self.type_text(text);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host() else { return };
        let len = new_text.encode_utf16().count();
        if len == 0 {
            self.page.borrow_mut().ime.composing = None;
            host.ime_cancel_composition();
            return;
        }
        self.page.borrow_mut().ime.composing = Some(0..len);
        let underline = CompositionUnderline {
            range: cef::Range {
                from: 0,
                to: len as u32,
            },
            color: 0xff00_0000,
            background_color: 0,
            thick: 0,
            ..Default::default()
        };
        let selection = new_selected_range.unwrap_or(len..len);
        let selection = cef::Range {
            from: selection.start as u32,
            to: selection.end as u32,
        };
        host.ime_set_composition(
            Some(&new_text.into()),
            Some(&[underline]),
            Some(&NO_REPLACEMENT),
            Some(&selection),
        );
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let page = self.page.borrow();
        let bounds = &page.ime.character_bounds;
        let rect = bounds
            .get(range_utf16.start)
            .or_else(|| bounds.last())?
            .clone();
        let (x, y) = page.geometry.logical_point(rect.x, rect.y);
        let (right, bottom) = page
            .geometry
            .logical_point(rect.x + rect.width, rect.y + rect.height);
        Some(Bounds::from_corners(
            element_bounds.origin + gpui::point(px(x), px(y)),
            element_bounds.origin + gpui::point(px(right), px(bottom)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The value of a `Runtime.evaluate` result, or its exception.
fn evaluation_value(result: serde_json::Value) -> Result<serde_json::Value, String> {
    if let Some(exception) = result.get("exceptionDetails") {
        let text = exception
            .pointer("/exception/description")
            .or_else(|| exception.get("text"))
            .and_then(|t| t.as_str())
            .unwrap_or("the expression threw");
        return Err(text.to_string());
    }
    Ok(result.pointer("/result/value").cloned().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::evaluation_value;
    use serde_json::json;

    #[test]
    fn evaluations_give_values_or_exceptions() {
        let value = |v| evaluation_value(json!({ "result": { "type": "x", "value": v } }));
        assert_eq!(value(json!(true)), Ok(json!(true)));
        assert_eq!(value(json!({ "a": [1] })), Ok(json!({ "a": [1] })));
        // `undefined` has no value.
        assert_eq!(
            evaluation_value(json!({ "result": { "type": "undefined" } })),
            Ok(json!(null))
        );
        assert_eq!(
            evaluation_value(json!({
                "result": { "type": "object" },
                "exceptionDetails": {
                    "text": "Uncaught",
                    "exception": { "description": "Error: no\n    at <anonymous>:1:7" },
                },
            })),
            Err("Error: no\n    at <anonymous>:1:7".into())
        );
        assert_eq!(
            evaluation_value(json!({ "result": {}, "exceptionDetails": { "text": "Uncaught" } })),
            Err("Uncaught".into())
        );
    }
}

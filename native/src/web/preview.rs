//! Keep the old image above the live renderer until it can take input.

use std::io::Write;
use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui_kit::component::spinner::Spinner;
use serde_json::json;

use super::*;

#[derive(Default)]
pub(super) struct Preview {
    image: Option<Arc<Image>>,
    frame: Option<Subscription>,
    timeout: Option<Task<()>>,
    slow: bool,
    attempted: bool,
    generation: u64,
}

impl WebPanel {
    pub fn preview_enabled(&self) -> bool {
        self.session.preview_enabled()
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.dismiss_preview();
        self.session.toggle_preview();
        cx.notify();
    }

    pub fn showing_preview(&self) -> bool {
        self.preview.image.is_some()
    }

    pub(super) fn dismiss_preview(&mut self) {
        self.preview.generation += 1;
        self.preview.image = None;
        self.preview.frame = None;
        self.preview.timeout = None;
    }

    pub(super) fn restore_preview(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.preview.attempted, true) {
            return;
        }
        let view = self.view.read(cx);
        if view.error().is_some() || view.failure().is_some() || self.popup.is_some() || view.has_frame() && !view.is_loading() {
            return;
        }
        let Some(path) = self.session.preview_path(&view.url()) else { return };
        let Ok(bytes) = std::fs::read(path) else { return };
        if !bytes.starts_with(&[0xff, 0xd8]) || !bytes.ends_with(&[0xff, 0xd9]) {
            return;
        }
        self.preview.image = Some(Arc::new(Image::from_bytes(ImageFormat::Jpeg, bytes)));
        // Hidden preloads may finish loading before their first visible paint.
        self.preview.frame = Some(cx.observe(&self.view, |panel, _, cx| panel.reveal_if_ready(cx)));
        self.preview.timeout = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(15)).await;
            this.update(cx, |panel, cx| {
                panel.preview.slow = true;
                cx.notify();
            })
            .ok();
        }));
    }

    pub(super) fn reveal_if_ready(&mut self, cx: &mut Context<Self>) {
        if self.showing_preview() && self.loaded && self.view.read(cx).has_frame() {
            self.dismiss_preview();
            cx.notify();
        }
    }

    pub fn capture_preview(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let view = self.view.read(cx);
        let url = view.url();
        let Some(path) = self.session.preview_path(&url) else { return Task::ready(()) };
        if self.preloading || self.showing_preview() || self.popup.is_some() || !view.has_frame() || !view.can_restore() {
            return Task::ready(());
        }
        self.preview.generation += 1;
        let generation = self.preview.generation;
        let shot = view.devtools_call("Page.captureScreenshot", json!({"format":"jpeg", "quality":78}), cx);
        cx.spawn(async move |this, cx| {
            let Ok(result) = shot.await else { return };
            let Some(dir) = path.parent().map(PathBuf::from) else { return };
            let draft = cx
                .background_spawn(async move {
                    let bytes = STANDARD.decode(result["data"].as_str()?).ok()?;
                    let mut draft = tempfile::NamedTempFile::new_in(dir).ok()?;
                    draft.write_all(&bytes).ok()?;
                    Some(draft)
                })
                .await;
            let Some(draft) = draft else { return };
            this.read_with(cx, |panel, cx| {
                let view = panel.view.read(cx);
                if panel.preview.generation == generation
                    && view.url() == url
                    && view.can_restore()
                    && panel.session.preview_path(&url).is_some()
                    && let Err(error) = draft.persist(path)
                {
                    tracing::warn!("没能保存网页快照：{error}");
                }
            })
            .ok();
        })
    }

    pub(super) fn preview_layer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .id("web-preview")
            .occlude()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .flex()
            .justify_center()
            .items_center()
            .bg(theme.background)
            .when_some(self.preview.image.clone(), |layer, image| {
                layer.child(img(ImageSource::Image(image)).absolute().inset_0().size_full().object_fit(ObjectFit::Cover))
            })
            .child(div().absolute().inset_0().bg(theme.background.opacity(0.25)))
            .child(
                h_flex()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .rounded_full()
                    .shadow_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .text_color(theme.foreground)
                    .text_size(px(13.))
                    .child(Spinner::new().small().color(theme.primary))
                    .child("正在更新页面")
                    .when(self.preview.slow, |row| {
                        row.child(
                            Button::new("retry-preview")
                                .small()
                                .label("重新加载")
                                .on_click(cx.listener(|this, _, window, cx| this.run(Command::Reload, window, cx))),
                        )
                        .child(
                            Button::new("home-preview")
                                .small()
                                .label("回到首页")
                                .on_click(cx.listener(|this, _, window, cx| this.run(Command::Home, window, cx))),
                        )
                    }),
            )
    }
}

//! One entry per brand. Regions and plans share a card but never a credential.
use super::*;
use std::sync::{Arc, LazyLock};

pub(super) struct Brand {
    pub id: &'static str,
    light: Arc<Image>,
    dark: Option<Arc<Image>>,
}

impl Brand {
    pub fn title(&self) -> &'static str {
        catalog::family(self.id).map_or_else(|| catalog::find(self.id).label, |family| family.name)
    }

    pub fn logo(&self, cx: &App) -> impl IntoElement {
        let icon = self.dark.as_ref().filter(|_| cx.theme().is_dark()).unwrap_or(&self.light);
        img(ImageSource::Image(icon.clone())).size(px(30.)).flex_shrink_0()
    }
}

macro_rules! logo {
    ($file:literal) => {
        Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!(concat!("../../../vendor/lobe-icons/", $file, ".png")).to_vec()))
    };
}

static BRANDS: LazyLock<[Brand; 9]> = LazyLock::new(|| {
    [
        Brand { id: "openai", light: logo!("openai"), dark: Some(logo!("openai-dark")) },
        Brand { id: "anthropic", light: logo!("claude-color"), dark: None },
        Brand { id: "google", light: logo!("gemini-color"), dark: None },
        Brand { id: "deepseek", light: logo!("deepseek-color"), dark: None },
        Brand { id: "kimi-code-plan-cn", light: logo!("kimi-color"), dark: Some(logo!("kimi-color-dark")) },
        Brand { id: "moonshotai-cn", light: logo!("moonshot"), dark: Some(logo!("moonshot-dark")) },
        Brand { id: "zhipuai", light: logo!("zhipu-color"), dark: None },
        Brand { id: "minimax-cn", light: logo!("minimax-color"), dark: None },
        Brand { id: "openrouter", light: logo!("openrouter"), dark: Some(logo!("openrouter-dark")) },
    ]
});

pub(super) fn brand(preset: &str) -> Option<&'static Brand> {
    let id = catalog::family(preset).map_or(preset, |f| f.mainland);
    let id = if id == "zhipuai-coding-plan" { "zhipuai" } else { id };
    BRANDS.iter().find(|b| b.id == id)
}

fn tile(id: &str, label: &str, compact: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme().clone();
    v_flex()
        .id(ElementId::Name(format!("provider-{id}").into()))
        .role(Role::Button)
        .aria_label(label.to_owned())
        .tab_index(0)
        .min_w_0()
        .h(px(if compact { 86. } else { 108. }))
        .justify_between()
        .p(px(if compact { 12. } else { 16. }))
        .rounded(px(13.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .cursor_pointer()
        .hover(|s| s.bg(theme.primary.opacity(0.055)).border_color(theme.primary.opacity(0.55)))
        .focus_visible(|s| s.border_color(theme.primary))
}

impl ModelForm {
    pub(super) fn cards(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let providers = self.models.snapshot().providers;
        let theme = cx.theme().clone();
        let compact = super::super::compact(window);
        let grid = || div().grid().grid_cols(3).gap_3().w_full();
        let title = |name: SharedString| div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).truncate().child(name);
        let arrow = || Icon::default().path("icons/chevron-right.svg").size(px(16.)).text_color(theme.muted_foreground);
        let builtins = grid().children(BRANDS.iter().map(|b| {
            let mut matches = providers.iter().filter(|p| brand(&p.preset).is_some_and(|item| item.id == b.id));
            let first = matches.next().cloned();
            let count = matches.count() + usize::from(first.is_some());
            let status = match count {
                0 => arrow().into_any_element(),
                n => h_flex()
                    .gap_1()
                    .text_color(theme.primary)
                    .text_size(px(12.))
                    .child(Icon::default().path("icons/circle-check.svg").size(px(14.)))
                    .child(if n == 1 { "已配置".to_string() } else { format!("{n} 个账号") })
                    .into_any_element(),
            };
            tile(b.id, b.title(), compact, cx)
                .child(h_flex().justify_between().child(b.logo(cx)).child(status))
                .child(title(b.title().into()))
                .on_click(cx.listener(move |this, _, window, cx| match &first {
                    Some(p) => this.edit(Some(p.clone()), true, window, cx),
                    None => this.add(b.id, window, cx),
                }))
        }));
        let custom = grid()
            .children(providers.into_iter().filter(|p| brand(&p.preset).is_none()).map(|p| {
                tile(&p.id, &p.name, compact, cx)
                    .when(compact, |s| s.py_2())
                    .child(
                        h_flex().justify_between().child(crate::theme::app_icon(&p.name, if compact { 22. } else { 28. })).child(arrow()),
                    )
                    .child(v_flex().min_w_0().child(title(p.name.clone().into())).child(note(p.base_url.clone(), cx).truncate()))
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(Some(p.clone()), true, window, cx)))
            }))
            .child(
                tile("custom", "添加自定义服务商", compact, cx)
                    .bg(theme.primary.opacity(0.045))
                    .border_color(theme.primary.opacity(0.24))
                    .text_color(theme.primary)
                    .child(Icon::default().path("icons/plus.svg").size(px(26.)))
                    .child(div().font_weight(FontWeight::MEDIUM).child("添加自定义服务商"))
                    .on_click(cx.listener(|this, _, window, cx| this.add("custom", window, cx))),
            );
        v_flex()
            .track_focus(&self.focus)
            .gap_3()
            .child(note("选择服务商，填写 API Key 并获取可用模型。", cx).when(!compact, |s| s.mb_2()))
            .child(builtins)
            .child(div().mt(px(if compact { 6. } else { 16. })).font_weight(FontWeight::SEMIBOLD).text_size(px(17.)).child("自定义服务商"))
            .child(custom)
    }
}

#[cfg(test)]
mod tests {
    use super::{BRANDS, brand, catalog};

    #[test]
    fn each_preset_resolves_to_its_card() {
        for p in catalog::PRESETS {
            assert_eq!(brand(p.id).is_none(), p.id == "custom", "{}", p.id);
        }
        for b in BRANDS.iter() {
            assert_eq!(catalog::find(b.id).id, b.id);
            assert_eq!(brand(b.id).unwrap().id, b.id);
        }
        for f in catalog::REGIONAL {
            assert_eq!(brand(f.mainland).unwrap().id, brand(f.international).unwrap().id);
        }
        assert_eq!(brand("zai-coding-plan").unwrap().id, "zhipuai");
    }
}

//! 配色取自图标：深绿、薄荷、奶白。跟随系统的浅色和深色。

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::{Theme, ThemeSet};
use gpui_kit::*;

const THEME: &str = include_str!("../assets/theme.json");

pub fn init(cx: &mut App) {
    let themes: ThemeSet = serde_json::from_str(THEME).expect("theme.json");
    let theme = Theme::global_mut(cx);
    for config in themes.themes {
        if config.mode.is_dark() {
            theme.dark_theme = Rc::new(config);
        } else {
            theme.light_theme = Rc::new(config);
        }
    }
    Theme::sync_system_appearance(None, cx);
}

const HUES: [f32; 8] = [12., 38., 88., 152., 192., 222., 262., 322.];

/// 应用图标的颜色由名字决定，每次都一样。
pub fn app_color(name: &str) -> Hsla {
    let hash = name.chars().fold(0u32, |hash, c| hash.wrapping_mul(31).wrapping_add(c as u32));
    hsla(HUES[hash as usize % HUES.len()] / 360., 0.36, 0.38, 1.)
}

/// 有网站自己的图标就用它，没有才用名字的第一个字
pub fn app_tile(name: &str, icon: Option<Arc<Image>>, side: f32) -> Div {
    let Some(icon) = icon else { return app_icon(name, side) };
    let corner = px(side * 0.26);
    div()
        .size(px(side))
        .flex_shrink_0()
        .rounded(corner)
        .shadow_xs()
        .child(img(ImageSource::Image(icon)).size_full().rounded(corner))
}

pub fn app_icon(name: &str, side: f32) -> Div {
    div()
        .size(px(side))
        .flex_shrink_0()
        .rounded(px(side * 0.26))
        .bg(app_color(name))
        .text_color(white())
        .text_size(px(side * 0.45))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .child(name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default())
}

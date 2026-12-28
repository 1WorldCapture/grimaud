//! 取网站的图标，做成应用栏里大小一致的方块。

use std::io::Cursor;
use std::time::{Duration, Instant};

use futures::future::{Either, select};
use gpui_kit::{App, AppContext as _, AsyncApp, Entity, Task, WeakEntity};
use gpui_web::{Profile, WebView, WebViewEvent};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage, imageops};

use crate::policy::{host_of, is_host_allowed, parse_web_url};

const SIDE: u32 = 128;
/// 够大就不再试别的图标
const GOOD: u32 = 96;
/// 隔一会儿看一次页面好了没有
const TICK: Duration = Duration::from_millis(400);
/// 有的网站一直在加载，过了这么久就不等了
const LOADING: Duration = Duration::from_secs(6);
/// 跳到别的网站要稳定这么多次，才当作真的要登录
const AWAY_TRIES: usize = 6;
/// 打开了却没有图标时，多看几次，有的网站载入后才写上
const EMPTY_TRIES: usize = 5;
/// 添加应用时用户在等，不能太久
const DEADLINE: Duration = Duration::from_secs(20);

/// 在页面里运行，返回图标地址，按该试的先后排
const CANDIDATES: &str = r#"(() => {
  const big = [], vector = [], small = [];
  for (const link of document.querySelectorAll("link[rel][href]")) {
    const kinds = link.rel.toLowerCase().split(/\s+/);
    const touch = kinds.some((kind) => kind.startsWith("apple-touch-icon"));
    if (!touch && !kinds.includes("icon")) continue;
    if (link.media && !matchMedia(link.media).matches) continue;
    if (!/^(https?:|data:image\/)/.test(link.href)) continue;
    const size = Math.max(0, ...[...link.sizes].map((size) => parseInt(size) || 0)) || (touch ? 180 : 0);
    const svg = link.type === "image/svg+xml" || /^data:image\/svg|\.svg([?#]|$)/i.test(link.href);
    (svg ? vector : size >= 96 ? big : small).push({ url: link.href, size });
  }
  const urls = (list) => list.sort((a, b) => b.size - a.size).slice(0, 3).map(({ url }) => url);
  // 有的网站放了大图标，却没在页面里写
  const usual = (path) => new URL(path, location.origin).href;
  // SVG 总能画得很大，里面却可能只嵌了一张小图，所以排在大图标后面
  return [...urls(big), usual("/apple-touch-icon.png"), ...urls(vector), ...urls(small), usual("/favicon.ico")];
})()"#;

/// 在后台打开网站，取到图标就关掉，用户看不到。登录状态和应用共用。
/// Chromium 按网站记缩放，`zoom` 要和已经打开的同网站页面一致，免得把它也改了
pub fn fetch(profile: &Profile, home: String, zoom: f32, cx: &mut App) -> Task<Option<Vec<u8>>> {
    let view = cx.new(|cx| WebView::new(profile, &home, cx));
    view.read(cx).set_navigation_guard(|url| parse_web_url(url).is_some());
    view.read(cx).set_zoom(zoom);
    // 没有人看着，弹窗和对话框都关掉，不然页面会停在那里
    let on_event = cx.subscribe(&view, |view, event, cx| match event {
        WebViewEvent::NewWindow { popup, .. } => popup.read(cx).close(),
        WebViewEvent::JsDialog(_) => cx.defer(move |cx| view.update(cx, |view, _| view.answer_dialog(false, None))),
        _ => {}
    });
    cx.spawn(async move |cx| {
        let _on_event = on_event;
        let deadline = cx.background_executor().timer(DEADLINE);
        let found = watch(&view, &home, cx);
        futures::pin_mut!(found);
        match select(found, deadline).await {
            Either::Left((found, _)) => found,
            Either::Right(_) => None,
        }
    })
}

async fn watch(view: &Entity<WebView>, home: &str, cx: &AsyncApp) -> Option<Vec<u8>> {
    let started = Instant::now();
    let page = view.downgrade();
    let (mut away, mut empty) = (0, 0);
    loop {
        cx.background_executor().timer(TICK).await;
        let (url, loading, failed) =
            view.read_with(cx, |view, _| (view.url(), view.is_loading(), view.error().is_some() || view.failure().is_some()));
        if failed {
            return None;
        }
        if loading && started.elapsed() < LOADING {
            continue;
        }
        if host_of(&url).is_some_and(|host| is_host_allowed(&host, home, &[])) {
            // 页面还没开始打开时问不到，不算没有图标
            let Some(urls) = candidates(&page, cx).await else { continue };
            if let Some(tile) = best(&page, urls, cx).await {
                return Some(tile);
            }
            empty += 1;
            if empty == EMPTY_TRIES {
                return None;
            }
            continue;
        }
        // 要先登录的网站会跳到登录页。那里的图标不是它的，改取它自己网站上的
        away += 1;
        if away == AWAY_TRIES {
            let home = parse_web_url(home)?;
            let own = ["/apple-touch-icon.png", "/favicon.ico"].iter().filter_map(|path| home.join(path).ok());
            return best(&page, own.map(String::from).collect(), cx).await;
        }
    }
}

/// 从打开着的页面里取图标
pub async fn find(view: &WeakEntity<WebView>, cx: &AsyncApp) -> Option<Vec<u8>> {
    best(view, candidates(view, cx).await?, cx).await
}

async fn candidates(view: &WeakEntity<WebView>, cx: &AsyncApp) -> Option<Vec<String>> {
    let urls = view.read_with(cx, |view, cx| view.evaluate(CANDIDATES, cx)).ok()?.await.ok()?;
    serde_json::from_value(urls).ok()
}

async fn best(view: &WeakEntity<WebView>, urls: Vec<String>, cx: &AsyncApp) -> Option<Vec<u8>> {
    let mut best = vec![];
    for url in urls {
        let Some(png) = view.read_with(cx, |view, cx| view.download_image(&url, 256, cx)).ok()?.await else { continue };
        if side(&png) > side(&best) {
            best = png;
        }
        if side(&best) >= GOOD {
            break;
        }
    }
    cx.background_spawn(async move { tile(&best) }).await
}

/// 图标自带底色就铺满；四角透明的放在白底中间，深色外观下也看得清
fn tile(png: &[u8]) -> Option<Vec<u8>> {
    let icon = image::load_from_memory_with_format(png, ImageFormat::Png).ok()?.to_rgba8();
    let (width, height) = icon.dimensions();
    if width.min(height) < 8 {
        return None;
    }
    let middle = [(width / 2, 0), (width - 1, height / 2), (width / 2, height - 1), (0, height / 2)];
    let full = width == height && middle.iter().all(|(x, y)| icon.get_pixel(*x, *y).0[3] > 250);
    let room = if full { SIDE } else { SIDE * 5 / 8 };
    let scale = room as f32 / width.max(height) as f32;
    let fit = |side: u32| ((side as f32 * scale).round() as u32).max(1);
    let icon = imageops::resize(&icon, fit(width), fit(height), imageops::FilterType::CatmullRom);
    let mut tile = RgbaImage::from_pixel(SIDE, SIDE, Rgba([255; 4]));
    let at = |side: u32| ((SIDE - side) / 2) as i64;
    imageops::overlay(&mut tile, &icon, at(icon.width()), at(icon.height()));
    let mut bytes = vec![];
    DynamicImage::from(tile).write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).ok()?;
    Some(bytes)
}

/// PNG 的边长，不解码
fn side(png: &[u8]) -> u32 {
    let size = image::ImageReader::with_format(Cursor::new(png), ImageFormat::Png).into_dimensions();
    size.map_or(0, |(width, height)| width.min(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(image: RgbaImage) -> Vec<u8> {
        let mut bytes = vec![];
        DynamicImage::from(image).write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png).unwrap();
        bytes
    }

    fn pixel(tile: &[u8], x: u32, y: u32) -> [u8; 4] {
        image::load_from_memory(tile).unwrap().to_rgba8().get_pixel(x, y).0
    }

    #[test]
    fn an_icon_with_its_own_background_fills_the_tile() {
        let icon = png(RgbaImage::from_pixel(180, 180, Rgba([200, 0, 0, 255])));
        assert_eq!(side(&icon), 180);
        let tile = tile(&icon).unwrap();
        assert_eq!(side(&tile), SIDE);
        assert_eq!(pixel(&tile, 1, 1), [200, 0, 0, 255]);
    }

    #[test]
    fn a_transparent_icon_sits_on_white() {
        let icon = RgbaImage::from_fn(32, 32, |x, y| {
            let inside = (8..24).contains(&x) && (8..24).contains(&y);
            Rgba([0, 0, 200, if inside { 255 } else { 0 }])
        });
        let tile = tile(&png(icon)).unwrap();
        assert_eq!(pixel(&tile, 1, 1), [255; 4]);
        assert_eq!(pixel(&tile, 64, 64), [0, 0, 200, 255]);
    }

    #[test]
    fn rubbish_is_not_an_icon() {
        assert_eq!(tile(b"<html>"), None);
        assert_eq!(tile(&png(RgbaImage::new(1, 1))), None);
    }
}

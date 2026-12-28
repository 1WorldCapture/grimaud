//! 把网站的图标做成应用栏里大小一致的方块。

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, Rgba, RgbaImage, imageops};

const SIDE: u32 = 128;

/// 在页面里运行，返回图标地址，大的在前
pub const CANDIDATES: &str = r#"(() => {
  const found = [];
  for (const link of document.querySelectorAll("link[rel][href]")) {
    const kinds = link.rel.toLowerCase().split(/\s+/);
    const touch = kinds.some((kind) => kind.startsWith("apple-touch-icon"));
    if (!touch && !kinds.includes("icon")) continue;
    if (link.media && !matchMedia(link.media).matches) continue;
    const sizes = [...link.sizes].map((size) => size === "any" ? 512 : parseInt(size) || 0);
    found.push({ url: link.href, size: Math.max(0, ...sizes) || (touch ? 180 : 0) });
  }
  found.sort((a, b) => b.size - a.size);
  const urls = [...found.map(({ url }) => url), new URL("/favicon.ico", location.href).href];
  return urls.filter((url) => /^(https?:|data:image\/)/.test(url)).slice(0, 5);
})()"#;

/// 图标自带底色就铺满；四角透明的放在白底中间，深色外观下也看得清
pub fn tile(png: &[u8]) -> Option<Vec<u8>> {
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
pub fn side(png: &[u8]) -> u32 {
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

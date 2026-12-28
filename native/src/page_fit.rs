//! 网页比面板稍宽时，算出缩小到多少能刚好放下。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::{read_json, write_json};

/// 再小字就看不清了。需要缩得更小的页面本来就是要横向滚动的，不去动它
const MIN_ZOOM: f32 = 0.7;

#[derive(Debug, Deserialize)]
pub struct Measured {
    pub inner: f32,
    pub need: f32,
}

/// Chromium 按主机记缩放比例，所以这里也按主机记：页面需要多宽，用户自己调成了多大。
/// 存在本机，下次打开直接用对的大小，不会先溢出再缩回来。
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Fits {
    needs: HashMap<String, f32>,
    manual: HashMap<String, f32>,
    /// 这次运行里仔细量过、放得下的网站
    #[serde(skip)]
    checked: HashSet<String>,
    #[serde(skip)]
    file: Option<PathBuf>,
}

impl Fits {
    pub fn open(root: &Path) -> Self {
        let file = root.join("page-fit.json");
        // 坏了就重新量，不值得拦住启动
        let fits: Self = read_json(&file).unwrap_or_default();
        Self { file: Some(file), ..fits }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        if let Err(error) = write_json(file, self) {
            tracing::warn!("没能保存网页大小：{error:#}");
        }
    }

    /// 量过这个网站，或者用户自己定过大小
    pub fn knows(&self, host: &str) -> bool {
        self.needs.contains_key(host) || self.manual.contains_key(host) || self.checked.contains(host)
    }

    pub fn checked(&mut self, host: &str) {
        self.checked.insert(host.into());
    }

    /// 不用量就知道的大小；没量过的先按原样
    pub fn zoom(&self, host: &str, panel: f32) -> f32 {
        let fitted = || self.needs.get(host).map_or(1., |need| fit_zoom(panel, *need));
        self.manual.get(host).copied().unwrap_or_else(fitted)
    }

    /// 记下量到的宽度，返回页面该用的大小；用户自己调过的不动。
    pub fn update(&mut self, host: &str, panel: f32, measured: &Measured) -> Option<f32> {
        if self.manual.contains_key(host) {
            return None;
        }
        if measured.need > measured.inner + 1. && self.needs.insert(host.into(), measured.need) != Some(measured.need) {
            self.save();
        }
        Some(self.zoom(host, panel))
    }

    /// 用户自己调了大小，之后这个网站不再自动调
    pub fn set_manual(&mut self, host: &str, zoom: f32) {
        self.manual.insert(host.into(), zoom);
        self.save();
    }

    /// 忘掉这个网站的大小，重新量
    pub fn forget(&mut self, host: &str) {
        self.manual.remove(host);
        self.needs.remove(host);
        self.checked.remove(host);
        self.save();
    }
}

fn fit_zoom(panel: f32, need: f32) -> f32 {
    let zoom = (panel / need * 100.).floor() / 100.;
    if zoom >= MIN_ZOOM { zoom.min(1.) } else { 1. }
}

/// 在页面里运行，返回放下全部内容需要的宽度。
///
/// 有的网页（例如 Google 日历）整页不能横向滚动，放不下的部分直接切掉，所以要看三样：
/// - 整页能横向滚多远；
/// - 有没有按钮和链接被右边切掉。切掉它的可能是窗口，也可能是一个贴着右边、又滚不动的容器。
///   整个在外面的，要它所在的一排是从画面里伸出去的才算，否则通常是收起来的侧栏；
/// - 占了大半个画面、自己能横向滚一点的主区域。
pub const MEASURE: &str = r#"(() => {
  const root = document.documentElement;
  const inner = innerWidth;
  const overflow = (item) => getComputedStyle(item).overflowX;
  const hidden = [root, document.body].some((item) => item && /hidden|clip/.test(overflow(item)));
  let need = hidden ? 0 : root.scrollWidth;
  const cut = (item) => {
    const box = item.getBoundingClientRect();
    if (box.right <= inner + 1 || box.width === 0 || box.height === 0) return 0;
    let reachable = box.left < inner;
    for (let parent = item.parentElement; parent && parent !== document.body && parent !== root; parent = parent.parentElement) {
      const outer = parent.getBoundingClientRect();
      const flow = overflow(parent);
      if (flow !== "visible" && outer.right <= inner + 1) {
        if (/auto|scroll/.test(flow) || outer.right < inner - 1) return 0;
      }
      if (outer.left < inner / 2 && outer.right >= box.right - 1) reachable = true;
    }
    return reachable ? box.right + 8 : 0;
  };
  const items = document.querySelectorAll("a, button, input, select, [role=button]");
  for (let i = 0; i < Math.min(items.length, 3000); i++) need = Math.max(need, cut(items[i]));
  const areas = document.querySelectorAll("main, section, div, [role=main]");
  for (let i = 0; i < Math.min(areas.length, 5000); i++) {
    const extra = areas[i].scrollWidth - areas[i].clientWidth;
    if (extra < 2 || areas[i].clientWidth < inner * 0.4 || areas[i].clientHeight < innerHeight * 0.4) continue;
    if (/auto|scroll/.test(overflow(areas[i]))) need = Math.max(need, inner + extra);
  }
  return { inner, need: Math.ceil(need) };
})()"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_only_pages_that_are_a_little_too_wide() {
        assert_eq!(fit_zoom(900., 1000.), 0.9);
        assert_eq!(fit_zoom(900., 899.), 1.);
        assert_eq!(fit_zoom(600., 1000.), 1.);
        assert_eq!(fit_zoom(700., 1000.), 0.7);
    }

    #[test]
    fn grows_back_when_the_panel_does() {
        let mut fits = Fits::default();
        assert_eq!(fits.update("a.test", 900., &Measured { inner: 900., need: 1000. }), Some(0.9));
        // 缩小后量到的就放得下了，但还记得原来要多宽
        assert_eq!(fits.update("a.test", 950., &Measured { inner: 1055., need: 1000. }), Some(0.95));
        assert_eq!(fits.update("a.test", 1200., &Measured { inner: 1263., need: 1000. }), Some(1.));
        assert_eq!(fits.update("b.test", 900., &Measured { inner: 900., need: 900. }), Some(1.));
    }

    #[test]
    fn leaves_the_size_alone_once_the_user_picked_one() {
        let mut fits = Fits::default();
        let wide = Measured { inner: 900., need: 1000. };
        fits.set_manual("a.test", 1.3);
        assert_eq!(fits.update("a.test", 900., &wide), None);
        assert_eq!(fits.zoom("a.test", 900.), 1.3);
        fits.forget("a.test");
        assert_eq!(fits.update("a.test", 900., &wide), Some(0.9));
    }

    #[test]
    fn remembers_sizes_after_a_restart() {
        let root = std::env::temp_dir().join(format!("grimaud-fit-{}", uuid::Uuid::new_v4()));
        let mut fits = Fits::open(&root);
        fits.update("a.test", 900., &Measured { inner: 900., need: 1000. });
        fits.set_manual("b.test", 1.21);
        let fits = Fits::open(&root);
        assert!(fits.knows("a.test") && !fits.knows("c.test"));
        assert_eq!([fits.zoom("a.test", 900.), fits.zoom("b.test", 900.), fits.zoom("c.test", 900.)], [0.9, 1.21, 1.]);
        std::fs::remove_dir_all(root).unwrap();
    }
}

//! 地址栏什么时候浮出来。规则和 Electron 版一样：
//! 光标在顶端停半秒才出来，路过不算；离开一小会儿才收起。

use std::time::{Duration, Instant};

pub const BAR_HEIGHT: f32 = 58.;
const EDGE: f32 = 8.;
const SHOW_AFTER: Duration = Duration::from_millis(500);
const HIDE_AFTER: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Reveal {
    open: bool,
    since: Option<Instant>,
}

impl Reveal {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// 正在计时，过一会儿可能要变
    pub fn is_pending(&self) -> bool {
        self.since.is_some()
    }

    /// 离面板顶端够近，值得开始计时
    pub fn is_near(y: f32) -> bool {
        (0. ..EDGE).contains(&y)
    }

    pub fn set(&mut self, open: bool) {
        self.open = open;
        self.since = None;
    }

    /// `point` 是光标相对面板左上角的位置，不在窗口里时为 None。返回显示状态有没有变。
    pub fn update(&mut self, point: Option<(f32, f32)>, width: f32, now: Instant) -> bool {
        let depth = if self.open { BAR_HEIGHT } else { EDGE };
        let inside = point.is_some_and(|(x, y)| (0. ..width).contains(&x) && (0. ..depth).contains(&y));
        if inside == self.open {
            self.since = None;
            return false;
        }
        let since = *self.since.get_or_insert(now);
        if now - since < if self.open { HIDE_AFTER } else { SHOW_AFTER } {
            return false;
        }
        self.set(!self.open);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_hidden_when_the_pointer_only_passes_by() {
        let (mut reveal, start) = (Reveal::default(), Instant::now());
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!reveal.update(Some((100., 3.)), 800., at(0)));
        assert!(!reveal.update(Some((100., 40.)), 800., at(300)));
        assert!(!reveal.update(Some((100., 3.)), 800., at(600)));
        assert!(!reveal.is_open());
        assert!(reveal.update(Some((100., 3.)), 800., at(1100)));
        assert!(reveal.is_open());
    }

    #[test]
    fn hides_a_moment_after_the_pointer_leaves() {
        let (mut reveal, start) = (Reveal::default(), Instant::now());
        reveal.set(true);
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!reveal.update(Some((100., 50.)), 800., at(0)));
        assert!(!reveal.update(Some((100., 90.)), 800., at(100)));
        assert!(reveal.update(None, 800., at(600)));
        assert!(!reveal.is_open());
    }
}

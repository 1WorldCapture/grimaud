# 性能：测到哪一步，以后怎么接着做

2026-12-27 Jane 决定先放下性能，先做功能。正式版的网页部分按现有接法做（Chromium 离屏渲染，每帧复制进窗口）。

机器：Apple M5，120Hz 屏幕，接电源。测试时机器上还有别的程序在跑，数值当作大概。CPU 的 100% 是占满一个核。

## 启动（各 7 次的中位数，test/perf.mjs）

| | GPUI | Electron |
|---|---|---|
| 窗口出现 | 1.5 秒 | 3.2 秒 |
| 网页画出来 | 2.1 秒 | 3.5 秒 |

## 网页（test/compare.mjs，两轮各自的值）

| 场景 | Electron | GPUI，120 帧 | GPUI，60 帧 |
|---|---|---|---|
| 苹果开发者网站，CPU | 22.7%（只有一次） | 61.7 / 71% | 39.3 / 39.8% |
| 苹果开发者网站，内存 | 555 MB | 779 / 742 MB | 694 / 699 MB |
| 画布动画，CPU | 42.8 / 36.6% | 82.8 / 78.9% | 51.3 / 46% |
| 画布动画，内存 | 458 / 466 MB | 548 / 573 MB | 538 / 513 MB |
| 三页停在 MDN，CPU | 1.2 / 3.2% | 4.4 / 3.7% | 4.1 / 3.9% |
| 三页停在 MDN，内存 | 764 / 782 MB | 949 / 963 MB | 947 / 935 MB |

网页在动时，主进程占 17% 到 32%，Electron 不到 2%。推断是每帧复制画面的开销，没有用性能分析工具确认。

test/perf.mjs 第一轮的“三页 CPU 36% 对 1.6%”作废：当时没确认网页在 Electron 里真的在动。

## 已修好（patches/gpui-web-rendering.patch，Mac 上 13 项检查通过）

- 切走的网页停止绘制。agent 要在后台截图时得先恢复绘制，没做。
- 帧率跟随屏幕，上游在 Mac 上固定 60。`GPUI_WEB_FPS=60` 可以限制，更省 CPU。

## 没做完：Chromium 直接画进窗口（patches/gpui-web-windowed.patch）

设 `GPUI_WEB_MODE=windowed` 启用，默认不启用。**在 Mac 上编译通过（包在 dist/e 和 dist/f），但从来没有运行过。** 思路是把 Chromium 自己的视图放在 GPUI 视图下面，和 gpui-web 在 Windows 上的做法一样，不再复制画面。

接着做的步骤：
1. 用 `node test/guard.mjs` 演习，确认真的有人用电脑时测试会停（代码测试已通过，真人操作还没验证；演习超过 1 小时要重开）。
2. `GPUI_WEB_MODE=windowed node test/check.mjs …`，重点看中文输入、Command + L、网页弹窗关闭时会不会连应用窗口一起关掉。
3. `node test/compare.mjs …`，里面已经有“GPUI 直接显示”这一组。

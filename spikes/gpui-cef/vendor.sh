#!/bin/sh
# 取 gpui-web 的固定版本，打上 patches/ 里的补丁：
# - sandbox：打开 Chromium 沙盒（上游写死为关闭）
# - rendering：切走的网页停止绘制；帧率跟随屏幕（上游在 Mac 上固定 60）
# - windowed：加一种接法，GPUI_WEB_MODE=windowed 时 Chromium 直接画进窗口，不再逐帧搬画面
# - ime：修好网页里的中文输入（上游少传一个参数，CEF 会直接忽略）
set -eu
cd "$(dirname "$0")"
revision=246009e
target=vendor/gpui-web
stamp="$revision $(cat patches/*.patch | git hash-object --stdin)"
[ "$(cat "$target/.stamp" 2>/dev/null)" = "$stamp" ] && exit 0
rm -rf "$target"
git clone --quiet https://github.com/uxsoft/gpui-web "$target"
git -C "$target" checkout --quiet "$revision"
for patch in patches/*.patch; do git -C "$target" apply "../../$patch"; done
echo "$stamp" > "$target/.stamp"

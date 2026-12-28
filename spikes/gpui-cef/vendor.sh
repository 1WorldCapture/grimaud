#!/bin/sh
# 取 gpui-web 的固定版本，打上我们的补丁：打开 Chromium 沙盒（上游写死为关闭）
set -eu
cd "$(dirname "$0")"
revision=246009e
target=vendor/gpui-web
stamp="$revision $(git hash-object patches/gpui-web-sandbox.patch)"
[ "$(cat "$target/.stamp" 2>/dev/null)" = "$stamp" ] && exit 0
rm -rf "$target"
git clone --quiet https://github.com/uxsoft/gpui-web "$target"
git -C "$target" checkout --quiet "$revision"
git -C "$target" apply ../../patches/gpui-web-sandbox.patch
echo "$stamp" > "$target/.stamp"

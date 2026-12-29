#!/bin/sh
# 编译、打包、签名：./pack.sh [输出目录]
# 签名身份默认取钥匙串里第一张 Apple Development 证书，可用 SIGN_IDENTITY 指定；SIGN_IDENTITY=- 是临时签名。
# 要用固定的证书：登录信息的密钥和系统授权都认签名，临时签名每次打包都会变。
set -eu
cd "$(dirname "$0")"
output=${1:-dist}
identity=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning | awk '/Apple Development/ { print $2; exit }')}
[ -n "$identity" ] || { echo "没有找到 Apple Development 证书" >&2; exit 1; }
export SDKROOT="${SDKROOT:-$(xcrun --sdk macosx --show-sdk-path)}"

codex_bin=${GRIMAUD_CODEX_BIN:-$(command -v codex || true)}
[ -x "$codex_bin" ] && [ "$("$codex_bin" --version)" = "codex-cli 0.177.4" ] || {
    echo "请安装 Codex CLI 0.177.4 或用 GRIMAUD_CODEX_BIN 指定该版本的可执行文件" >&2
    exit 1
}

npm ci --prefix mcp-apps --ignore-scripts --no-audit --no-fund
cargo build --release --locked --bins
fresh="$output/new"
rm -rf "$fresh"
cargo run --release --locked --quiet --bin bundle -- "$fresh"
# 从里到外签名
app="$fresh/Grimaud.app"
sh agent-browser.sh "$app"
codesign --force --sign "$identity" "$app/Contents/MacOS/agent-browser"
cp -L "$codex_bin" "$app/Contents/MacOS/codex"
cp vendor/codex/LICENSE "$app/Contents/Resources/codex-LICENSE.txt"
cp vendor/codex/NOTICE "$app/Contents/Resources/codex-NOTICE.txt"
cp vendor/lobe-icons/LICENSE "$app/Contents/Resources/lobe-icons-LICENSE.txt"
codesign --force --sign "$identity" "$app/Contents/MacOS/codex"
for helper in "$app"/Contents/Frameworks/*.app; do codesign --force --sign "$identity" "$helper"; done
codesign --force --sign "$identity" "$app/Contents/Frameworks/Chromium Embedded Framework.framework"
codesign --force --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
# 都成功了才换掉旧的
rm -rf "$output/Grimaud.app"
mv "$app" "$output/Grimaud.app"
rmdir "$fresh"
echo "$output/Grimaud.app"

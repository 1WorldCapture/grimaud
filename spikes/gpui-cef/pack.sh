#!/bin/sh
# 编译并打包：./pack.sh <版本号> <输出目录>
# 第一次会下载约 500MB 的 Chromium。编译输出位置可用 CARGO_TARGET_DIR 改。
set -eu
cd "$(dirname "$0")"
./vendor.sh
version=${1:-0.0.1}
output=${2:-dist}
export SDKROOT="${SDKROOT:-$(xcrun --sdk macosx --show-sdk-path)}"
cargo build --release --locked --bins
app="$output/grimaud-spike.app"
rm -rf "$app"
cargo run --release --locked --quiet --bin bundle -- "$version" "$output"
# 从里到外用本机临时签名
for helper in "$app"/Contents/Frameworks/*.app; do codesign --force --sign - "$helper"; done
codesign --force --sign - "$app/Contents/Frameworks/Chromium Embedded Framework.framework"
codesign --force --sign - "$app"

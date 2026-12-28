#!/bin/sh
# Replace only the staged runtime. Keep the official SDK and wrapper for compilation.
set -eu
app=${1:?缺少待打包的应用路径}
framework="Chromium Embedded Framework.framework"
original="$app/Contents/Frameworks/$framework"
version=154.0.34
name="cef_binary_${version}+g14c5a08+chromium-154.0.8037.98_macosarm64_minimal"
sha256=c81e0ad863984d5f7e48705400e39bc3af52d272c3cc3c83a72a9307e5bd3b8a
url="https://github.com/psmux/godwinmix-cef/releases/download/cef-$version/$name.tar.bz2"
cache="$HOME/Library/Caches/grimaud/cef-codecs"
archive="$cache/$name.tar.bz2"

[ "$(lipo -archs "$app/Contents/MacOS/grimaud")" = arm64 ] || {
    echo "当前视频解码包仅适用于 macOS arm64" >&2
    exit 1
}
test "$(plutil -extract CFBundleShortVersionString raw "$original/Resources/Info.plist")" = "$version.0" || {
    echo "CEF 版本已变更，请重新核对视频解码包" >&2
    exit 1
}

mkdir -p "$cache"
tmp=$(mktemp -d "$cache/stage.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
if [ ! -f "$archive" ]; then
    curl --fail --silent --show-error --location --retry 3 --proto '=https' "$url" -o "$tmp/download"
    source_file="$tmp/download"
else
    source_file="$archive"
fi
printf '%s  %s\n' "$sha256" "$source_file" | shasum -a 256 -c - || {
    echo "视频解码包校验失败，请移除 $archive 后重试" >&2
    exit 1
}
if [ "$source_file" != "$archive" ]; then
    mv "$source_file" "$archive"
fi
tar -xjf "$archive" -C "$tmp" "$name/Release/$framework" "$name/LICENSE.txt" "$name/CREDITS.html"
replacement="$tmp/$name/Release/$framework"
for key in CFBundleShortVersionString SCMRevision; do
    expected=$(plutil -extract "$key" raw "$original/Resources/Info.plist")
    actual=$(plutil -extract "$key" raw "$replacement/Resources/Info.plist")
    [ "$actual" = "$expected" ] || { echo "CEF 的 $key 不匹配" >&2; exit 1; }
done
lipo "$replacement/Chromium Embedded Framework" -verify_arch arm64
cp "$tmp/$name/LICENSE.txt" "$tmp/$name/CREDITS.html" "$app/Contents/Resources/"
rm -rf "$original"
mv "$replacement" "$original"

#!/bin/sh
# Pin the CLI and the official discovery skill to the same npm release. No JS runtime is needed.
set -eu
cd "$(dirname "$0")"
app=$1
version=0.45.1
case "$(uname -m)" in
    arm64) arch=arm64; sha=3b7c1c18aaef89fb0f4c0753a175357e7eec76a0b825db81ba573392095a931d ;;
    x86_64) arch=x64; sha=31d7a4e26ff66ca5a88ae8ae524cc96d707f32cfc9cbf8a990523f5666cb2cae ;;
    *) echo "不支持的 Agent Browser 架构" >&2; exit 1 ;;
esac
cache="$HOME/Library/Caches/grimaud/agent-browser"
mkdir -p "$cache"
package="cli-darwin-$arch"
fetch_package() {
    archive="$cache/$1-$version.tgz"
    if [ -f "$archive" ] && [ "$(shasum -a 256 "$archive" | cut -d' ' -f1)" = "$3" ]; then return; fi
    tmp=$(mktemp "$cache/download.XXXXXX")
    trap 'rm -f "$tmp"' EXIT
    curl -fLSs --retry 3 "https://registry.npmjs.org/$2/-/$1-$version.tgz" -o "$tmp"
    [ "$(shasum -a 256 "$tmp" | cut -d' ' -f1)" = "$3" ] || { echo "Agent Browser 校验失败" >&2; exit 1; }
    mv "$tmp" "$archive"
}
fetch_package "$package" "@agent-browser/$package" "$sha"
bin="$app/Contents/MacOS/agent-browser"
tar -xOf "$archive" package/bin/agent-browser > "$bin"
chmod 755 "$bin"
[ "$("$bin" --version)" = "agent-browser $version" ]
resources="$app/Contents/Resources/agent-browser"
fetch_package agent-browser agent-browser a53242fcac9709ea795726da14d622a2dcdd11a7aa7c82749ce16511ce430526
tar -xOf "$archive" package/skills/agent-browser/SKILL.md | cmp - vendor/agent-browser/SKILL.md
mkdir -p "$resources"
cp vendor/agent-browser/* "$resources/"
tar -xzf "$archive" --strip-components 1 -C "$resources" package/skill-data
AGENT_BROWSER_SKILLS_DIR="$resources/skill-data" "$bin" skills get core >/dev/null

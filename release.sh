#!/bin/sh
# Releases a version: ./release.sh 0.7.0
# Sets the version everywhere, runs every check, then commits and tags. It asks before it
# pushes. GitHub then builds the installer and attaches it to a draft release.
set -e
cd "$(dirname "$0")"
PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
V=$1
echo "$V" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "Give a version, such as: ./release.sh 0.7.0"; exit 1; }
[ "$(git branch --show-current)" = main ] || { echo "Switch to the main branch first."; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "Commit or set aside your changes first."; exit 1; }
git fetch -q --tags origin
[ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] || { echo "Your main branch and GitHub's differ. Pull or push first."; exit 1; }
git rev-parse -q --verify "refs/tags/v$V" >/dev/null && { echo "v$V already exists."; exit 1; }
OLD=$(plutil -extract CFBundleShortVersionString raw app/Info.plist)
[ "$OLD" != "$V" ] && [ "$(printf '%s\n%s\n' "$OLD" "$V" | sort -V | tail -1)" = "$V" ] || { echo "$V must be higher than $OLD."; exit 1; }
grep -q '^## Unreleased$' CHANGELOG.md || { echo "CHANGELOG.md has no Unreleased section."; exit 1; }

undo() { git checkout -q -- . ; echo "Stopped. Your files are as they were."; }
trap undo EXIT
sed -i '' "s/^version = \"$OLD\"/version = \"$V\"/" app/Cargo.toml engine/Cargo.toml
sed -i '' "s/\"version\": \"$OLD\"/\"version\": \"$V\"/" app/tauri.conf.json
for p in app/Info.plist driver/Info.plist; do
  n=$(plutil -extract CFBundleVersion raw "$p")
  sed -i '' -e "/CFBundleShortVersionString/s/$OLD/$V/" -e "/CFBundleVersion/s/>$n</>$((n+1))</" "$p"
done
sed -i '' "s/^## Unreleased$/## $V/" CHANGELOG.md
cargo update --workspace --offline --quiet
./check.sh
git commit -qam "Patchbay $V"
trap - EXIT
git tag "v$V"

printf "Ready. Push Patchbay %s to GitHub and build its installer? [y/N] " "$V"
read -r yes
case "$yes" in
  [yY]*) git push --atomic origin main "v$V"
    echo "GitHub is building it. The draft appears in about 20 minutes, for you to try and publish:"
    echo "https://github.com/irving-caamal/patchbay/releases" ;;
  *) echo "Nothing was pushed. To undo: git tag -d v$V && git reset --hard HEAD~1" ;;
esac

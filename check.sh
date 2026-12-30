#!/bin/sh
# Every check that needs no sound hardware. The same ones run on GitHub.
set -e
cd "$(dirname "$0")"
# Terminals opened before Rust was installed do not know where it is.
PATH="$PATH:${CARGO_HOME:-$HOME/.cargo}/bin"
want=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml)
for got in "$(sed -n 's/^version = "\(.*\)"/\1/p' engine/Cargo.toml)" \
  "$(sed -n 's/.*"version": "\(.*\)".*/\1/p' app/tauri.conf.json)" \
  "$(plutil -extract CFBundleShortVersionString raw app/Info.plist)" \
  "$(plutil -extract CFBundleShortVersionString raw driver/Info.plist)"; do
  [ "$got" = "$want" ] || { echo "Versions differ: $got and $want"; exit 1; }
done
# Links between documents.
for f in *.md docs/*.md; do
  for l in $(grep -oE '\]\([^)#:]+' "$f" | cut -c3- | grep -vE '^https?$'); do
    [ -e "$(dirname "$f")/$l" ] || { echo "$f links to $l, which does not exist."; exit 1; }
  done
done
for f in *.sh driver/*.sh tests/window/*.sh installer/*/*install; do sh -n "$f"; done
# The lower layers of the engine must not use the ones above them.
if grep -rnE 'crate::(control|devices|server|settings|state)' engine/src/audio engine/src/macos || grep -rn 'crate::audio' engine/src/macos; then
  echo "These lines use a layer above their own. See docs/ARCHITECTURE.md."; exit 1
fi
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
tests/window/run.sh
driver/build.sh
driver/build.sh address
driver/build.sh thread
for s in "" -address -thread; do
  i=0
  while [ $i -lt "${ROUNDS:-5}" ]; do "target/driver-$(uname -m)$s/host-test" >/dev/null || { echo "driver test failed$s"; exit 1; }; i=$((i+1)); done
  echo "driver tests passed $i times${s:+ ($s)}"
done

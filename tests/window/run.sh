#!/bin/sh
# Tests the window's page. Needs no engine, driver or sound.
set -e
cd "$(dirname "$0")"
OUT=../../target/window-test
mkdir -p "$OUT"
[ "$OUT/run" -nt run.swift ] || swiftc run.swift -o "$OUT/run"
exec "$OUT/run" "$PWD"

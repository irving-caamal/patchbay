#!/bin/sh
# Records what the stuck audio service is waiting for, then removes
# the Patchbay driver and restarts audio. Run with sudo.
[ "$(id -u)" = 0 ] || { echo "Run this with sudo."; exit 1; }
cd "$(dirname "$0")" || exit 1
OUT=$PWD/diagnostics
case "$PWD" in *.app/*) OUT="/Users/Shared/Patchbay diagnostics" ;; esac
mkdir -p "$OUT"
record() {
  sample "$2" 1 -file "$OUT/$1.txt" >/dev/null 2>&1 &
  S=$!; N=0
  while kill -0 $S 2>/dev/null && [ $N -lt 10 ]; do sleep 1; N=$((N+1)); done
  kill -9 $S 2>/dev/null
}
echo "Recording what the audio service is doing..."
for p in $(pgrep -x coreaudiod); do record coreaudiod "$p"; done
for p in $(ps -axo pid=,command= | awk '/Core Audio Driver \(Patchbay.driver\)/ && !/awk/ {print $1}'); do record patchbay-driver "$p"; done
chown -R "${SUDO_USER:-root}" "$OUT"
echo "Saved in $OUT"
exec ./uninstall.sh

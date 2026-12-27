#!/bin/sh
# Closes Patchbay's window and its audio process, if they are running.
pkill -x patchbay 2>/dev/null
SOCK="$HOME/Library/Application Support/Patchbay/engine.sock"
[ -S "$SOCK" ] && printf '{"quit":true}\n' | nc -w 2 -U "$SOCK" >/dev/null 2>&1
for _ in 1 2 3 4 5 6 7 8 9 10; do
  pgrep -x patchbay-engine >/dev/null || exit 0
  sleep 0.3
done
pkill -x patchbay-engine
exit 0

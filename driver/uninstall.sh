#!/bin/sh
# Removes the Patchbay audio driver and its devices. Run with sudo.
set -e
DST=/Library/Audio/Plug-Ins/HAL/Patchbay.driver
[ "$(id -u)" = 0 ] || { echo "Run this with sudo."; exit 1; }
[ -e "$DST" ] || { echo "The Patchbay driver is not installed."; exit 0; }
case "$(defaults read "$DST/Contents/Info" CFBundleIdentifier 2>/dev/null)" in
  io.github.irving-caamal.patchbay.driver|local.patchbay.driver) ;;
  *) echo "$DST belongs to something else. Nothing was changed."; exit 1 ;;
esac
rm -rf "$DST"
OLD=$(pgrep -x coreaudiod || true)
killall coreaudiod 2>/dev/null || true
sleep 2
# A stuck audio service ignores a polite request.
if [ -n "$OLD" ] && kill -0 $OLD 2>/dev/null; then kill -9 $OLD; sleep 2; fi
echo "Removed. Sound will return in a few seconds."

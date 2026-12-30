#!/bin/sh
# Removes Patchbay: the app, the audio driver and its devices. Your settings stay
# unless you add --settings.
set -e
cd "$(dirname "$0")"
[ "$(id -u)" != 0 ] || { echo "Run this without sudo. It asks for your password when it needs it."; exit 1; }
echo "Save your work and quit apps that are playing or recording."
echo "Removing the driver stops all sound on this Mac for a few seconds."
printf "Remove Patchbay? [y/N] "
read -r yes
case "$yes" in [yY]*) ;; *) echo "Nothing was removed."; exit 1 ;; esac
./stop.sh
rm -f "$HOME/Library/LaunchAgents/io.github.irving-caamal.patchbay.login.plist"
sudo driver/uninstall.sh
# Last, because this script may be running from inside the app.
cd /
APP=/Applications/Patchbay.app
if [ "$(defaults read "$APP/Contents/Info" CFBundleIdentifier 2>/dev/null)" = io.github.irving-caamal.patchbay ]; then
  rm -rf "$APP" 2>/dev/null || sudo rm -rf "$APP"
fi
for p in app driver; do
  id=io.github.irving-caamal.patchbay.pkg.$p
  if pkgutil --pkg-info "$id" >/dev/null 2>&1; then sudo pkgutil --forget "$id" >/dev/null; fi
done
if [ "$1" = --settings ]; then
  rm -rf "$HOME/Library/Application Support/Patchbay"
  echo "Settings removed too."
else
  echo "Your settings are still in ~/Library/Application Support/Patchbay"
fi

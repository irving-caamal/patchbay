#!/bin/sh
# Builds Patchbay and installs or updates it: the app in /Applications and the
# audio driver. Asks for your password only for the driver.
set -e
cd "$(dirname "$0")"
[ "$(id -u)" != 0 ] || { echo "Run this without sudo. It asks for your password when it needs it."; exit 1; }
[ "$(uname -s)" = Darwin ] || { echo "Patchbay is for macOS."; exit 1; }
V=$(sw_vers -productVersion)
if [ "$(printf '14.2\n%s\n' "$V" | sort -V | head -1)" != 14.2 ]; then
  echo "Patchbay needs macOS 14.2 or later. This Mac has $V."; exit 1
fi
APP=/Applications/Patchbay.app
DRV=/Library/Audio/Plug-Ins/HAL/Patchbay.driver
if [ -e "$APP" ] && [ "$(defaults read "$APP/Contents/Info" CFBundleIdentifier 2>/dev/null)" != io.github.irving-caamal.patchbay ]; then
  echo "$APP is a different app. Nothing was changed."; exit 1
fi
./build.sh
echo
echo "Save your work and quit apps that are playing or recording."
echo "Installing the driver stops all sound on this Mac for a few seconds."
printf "Continue? [y/N] "
read -r yes
case "$yes" in [yY]*) ;; *) echo "Nothing was installed."; exit 1 ;; esac
./stop.sh
# The downloaded installer leaves the app owned by the system.
rm -rf "$APP" 2>/dev/null || sudo rm -rf "$APP"
cp -R dist/Patchbay.app "$APP"
if cmp -s dist/Patchbay.driver/Contents/MacOS/Patchbay "$DRV/Contents/MacOS/Patchbay" && cmp -s dist/Patchbay.driver/Contents/Info.plist "$DRV/Contents/Info.plist"; then
  echo "The driver is already up to date."
else
  sudo driver/install.sh
fi
echo "Done. Open Patchbay from your Applications folder."

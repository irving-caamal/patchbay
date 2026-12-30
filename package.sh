#!/bin/sh
# Builds dist/Patchbay-<version>.pkg, an installer for Macs with Apple Silicon and Intel.
# Installs nothing. The result isn't signed, so macOS asks people to allow it by hand.
set -e
cd "$(dirname "$0")"
ARCHS=${ARCHS:-arm64 x86_64}
export ARCHS
./build.sh
V=$(plutil -extract CFBundleShortVersionString raw app/Info.plist)
W=target/installer
ID=io.github.irving-caamal.patchbay
rm -rf "$W"
mkdir -p "$W/root/app" "$W/root/driver" "$W/pages"
part() { # name, bundle, folder it goes to
  # Without extended attributes, which would become stray ._ files.
  ditto --norsrc --noextattr --noqtn "dist/$2" "$W/root/$1/$2"
  chmod -R u=rwX,go=rX "$W/root/$1"
  pkgbuild --analyze --root "$W/root/$1" "$W/$1.plist" >/dev/null
  # Always to this folder, even if there is a copy elsewhere, and also over the same version.
  plutil -replace 0.BundleIsRelocatable -bool NO "$W/$1.plist"
  plutil -replace 0.BundleIsVersionChecked -bool NO "$W/$1.plist"
  pkgbuild --root "$W/root/$1" --component-plist "$W/$1.plist" --scripts "installer/$1" \
    --identifier "$ID.pkg.$1" --version "$V" --install-location "$3" --ownership recommended "$W/$1.pkg" >/dev/null
}
part app Patchbay.app /Applications
part driver Patchbay.driver /Library/Audio/Plug-Ins/HAL
cp installer/*.html "$W/pages/"
cat > "$W/distribution.xml" <<XML
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
  <title>Patchbay $V</title>
  <welcome file="welcome.html" mime-type="text/html"/>
  <conclusion file="conclusion.html" mime-type="text/html"/>
  <options customize="never" require-scripts="false" hostArchitectures="$(echo "$ARCHS" | tr ' ' ',')"/>
  <domains enable_anywhere="false" enable_currentUserHome="false" enable_localSystem="true"/>
  <volume-check><allowed-os-versions><os-version min="14.2"/></allowed-os-versions></volume-check>
  <choices-outline><line choice="all"/></choices-outline>
  <choice id="all" title="Patchbay"><pkg-ref id="$ID.pkg.app"/><pkg-ref id="$ID.pkg.driver"/></choice>
  <pkg-ref id="$ID.pkg.app" version="$V">app.pkg</pkg-ref>
  <pkg-ref id="$ID.pkg.driver" version="$V">driver.pkg</pkg-ref>
</installer-gui-script>
XML
productbuild --distribution "$W/distribution.xml" --package-path "$W" --resources "$W/pages" "dist/Patchbay-$V.pkg" >/dev/null
echo "Built dist/Patchbay-$V.pkg"

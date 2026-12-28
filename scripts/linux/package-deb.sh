#!/bin/bash
# Makes the .deb (Debian, Ubuntu, Raspberry Pi OS) from the folder the .tar.gz is made of.
# Usage: scripts/linux/package-deb.sh <the packed Phosphor folder> <out.deb>
# Phosphor goes to /opt/phosphor as one folder (its FFmpeg stays with it), with a menu entry, an icon, the project file
# type and a `phosphor-vj` command. An update installs the next .deb (update.rs, `in_deb`).
set -euo pipefail
FOLDER=$1 OUT=$2
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
VER=$(grep -m1 '^version' "$ROOT/crates/phosphor/Cargo.toml" | sed 's/.*"\(.*\)"/\1/')
ARCH=$(dpkg --print-architecture)
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
chmod 755 "$W"
mkdir -p "$W/DEBIAN" "$W/opt" "$W/usr/bin" "$W/usr/share/applications" "$W/usr/share/mime/packages" "$W/usr/share/doc/phosphor-vj"
cp -a "$FOLDER" "$W/opt/phosphor"
ln -s /opt/phosphor/Phosphor.sh "$W/usr/bin/phosphor-vj"
mkdir -p "$W/usr/share/polkit-1/actions"
install -m 755 "$HERE/install-update" "$W/opt/phosphor/install-update"
cp "$HERE/com.phosphorfx.update.policy" "$W/usr/share/polkit-1/actions/"
cp "$HERE/Phosphor.desktop" "$W/usr/share/applications/"
cp "$HERE/phosphor-vj.xml" "$W/usr/share/mime/packages/"
cp "$ROOT/LICENSE" "$W/usr/share/doc/phosphor-vj/copyright"
for s in 192 512; do
  mkdir -p "$W/usr/share/icons/hicolor/${s}x$s/apps"
  cp "$ROOT/assets/icon-pc-$s.png" "$W/usr/share/icons/hicolor/${s}x$s/apps/phosphor-vj.png"
done
cat > "$W/DEBIAN/control" <<C
Package: phosphor-vj
Version: $VER
Architecture: $ARCH
Maintainer: GWorkshop Team <support@gworkshop.app>
Installed-Size: $(du -sk "$W/opt" | cut -f1)
Section: video
Priority: optional
Homepage: https://phosphorvj.com
Depends: libc6 (>= 2.35), libstdc++6, libasound2t64 | libasound2, libudev1, libusb-1.0-0, libvulkan1, libxkbcommon0, libxkbcommon-x11-0, libegl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxrandr2, curl, pkexec | policykit-1
Recommends: mesa-vulkan-drivers, xdg-utils, xdg-desktop-portal-gtk | xdg-desktop-portal-backend | zenity
Description: VJ and live visuals
 Real-time visuals that follow the music: clips, effects, projection mapping
 on many outputs, LED and laser output, MIDI and OSC control.
C
find "$W" -type d -exec chmod 755 {} +
dpkg-deb --root-owner-group --build "$W" "$OUT"

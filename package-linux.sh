#!/bin/sh
# Builds the Linux program for the kind of processor this computer has, and wraps it as a .deb and a .tar.gz. With cargo-zigbuild and zig installed it runs on any
# 64-bit distribution from about 2020 on; without them, only on systems as new as this one.
set -e
cd "$(dirname "$0")"; V=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1); O=target/linux; M=$(uname -m); if [ "$M" = aarch64 ]; then DEB=arm64; S=-arm64; else DEB=amd64; S=; fi; A="--release -p rustyaudiobooks-app --features desktop --bin RustyAudiobooks"
if command -v cargo-zigbuild >/dev/null; then cargo zigbuild $A --target $M-unknown-linux-gnu.2.31; B=target/$M-unknown-linux-gnu/release; else cargo build $A; B=target/release; fi
rm -rf $O; N=RustyAudiobooks-$V; mkdir -p $O/$N $O/deb/DEBIAN $O/deb/usr/bin $O/deb/usr/share/applications $O/deb/usr/share/doc/rustyaudiobooks $O/deb/usr/share/icons/hicolor/256x256/apps
cp $B/RustyAudiobooks $O/$N/rustyaudiobooks; cp app/ui/icon.png $O/$N/rustyaudiobooks.png; cp desktop/RustyAudiobooks.desktop desktop/install.sh LICENSE $O/$N/
tar -C $O --owner=0 --group=0 -czf $O/RustyAudiobooks-Linux$S.tar.gz $N
D=$O/deb; cp $O/$N/rustyaudiobooks $D/usr/bin/; cp app/ui/icon.png $D/usr/share/icons/hicolor/256x256/apps/rustyaudiobooks.png; cp desktop/RustyAudiobooks.desktop $D/usr/share/applications/; cp LICENSE $D/usr/share/doc/rustyaudiobooks/copyright
chmod 755 $D/usr/bin/rustyaudiobooks; find $D -type d -exec chmod 755 {} +
cat > $D/DEBIAN/control <<C
Package: rustyaudiobooks
Version: $V
Architecture: $DEB
Maintainer: Fantastic-Dave <Fantastic-Dave@users.noreply.github.com>
Installed-Size: $(du -sk $D/usr | cut -f1)
Depends: libc6 (>= 2.31), libasound2 | libasound2t64, libgl1, libfontconfig1, libxkbcommon0, xdg-utils
Recommends: libxkbcommon-x11-0, xdg-desktop-portal, pipewire-alsa | libasound2-plugins
Section: sound
Priority: optional
Homepage: https://github.com/Fantastic-Dave/RustyAudiobooks
Description: Listen to your Audiobookshelf library
 A player for audiobooks and podcasts kept on an Audiobookshelf server.
C
dpkg-deb --root-owner-group --build $D $O/RustyAudiobooks-Linux$S.deb >/dev/null
ls -la $O/*.deb $O/*.gz

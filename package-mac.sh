#!/bin/bash
# Builds the Mac app for Apple and Intel processors in one, and puts it in a .dmg. Runs on a Mac with Xcode's command line
# tools. It is signed without an Apple account, so the first time macOS asks people to allow it in Privacy & Security.
set -euo pipefail
cd "$(dirname "$0")"; V=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1); O=target/mac; N=RustyAudiobooks; export MACOSX_DEPLOYMENT_TARGET=11.0
rustup target add aarch64-apple-darwin x86_64-apple-darwin
for t in aarch64 x86_64; do cargo build --release -p rustyaudiobooks-app --features desktop --bin $N --target $t-apple-darwin; done
rm -rf $O; A=$O/disk/$N.app/Contents; mkdir -p $A/MacOS $A/Resources $O/icon.iconset
lipo -create -output $A/MacOS/$N target/{aarch64,x86_64}-apple-darwin/release/$N
sed "s/VERSION/$V/" desktop/Info.plist > $A/Info.plist; plutil -lint $A/Info.plist; cp LICENSE $A/Resources/
for s in 16 32 128 256 512; do sips -z $s $s desktop/icon.png --out $O/icon.iconset/icon_${s}x$s.png >/dev/null; sips -z $((s*2)) $((s*2)) desktop/icon.png --out $O/icon.iconset/icon_${s}x$s@2x.png >/dev/null; done
iconutil -c icns -o $A/Resources/icon.icns $O/icon.iconset
codesign --force --sign - $O/disk/$N.app; codesign --verify --strict $O/disk/$N.app
ln -s /Applications $O/disk/Applications
for i in 1 2 3 4 5; do hdiutil create -volname $N -srcfolder $O/disk -fs HFS+ -format UDZO -ov $O/$N-Mac.dmg && break; sleep 5; done
ls -la $O/$N-Mac.dmg; lipo -archs $A/MacOS/$N

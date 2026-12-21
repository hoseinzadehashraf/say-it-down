#!/usr/bin/env bash
# Makes "Say It Down.app" for Intel and Apple Macs, and a .dmg with it. Run on a Mac; result in target/dist.
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
version="$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)"
for target in aarch64-apple-darwin x86_64-apple-darwin; do
    rustup target add "$target"
    cargo build --release --locked -p say-it-down --target "$target"
done

rm -rf target/dist
app="target/dist/image/Say It Down.app/Contents"
mkdir -p "$app/MacOS" "$app/Resources" target/dist/AppIcon.iconset
lipo -create -output "$app/MacOS/say-it-down" target/{aarch64,x86_64}-apple-darwin/release/say-it-down
sed "s/VERSION/$version/" packaging/Info.plist > "$app/Info.plist"
for size in 16 32 128 256; do
    sips -z $size $size app/ui/icon-256.png --out "target/dist/AppIcon.iconset/icon_${size}x${size}.png" > /dev/null
done
iconutil -c icns target/dist/AppIcon.iconset -o "$app/Resources/AppIcon.icns"
cp engine/tinyasr/LICENSE "$app/Resources/"

# Without an Apple developer certificate: the Mac asks before the first start, and for permissions again after an update
codesign --force --sign - "target/dist/image/Say It Down.app"
codesign --verify --strict "target/dist/image/Say It Down.app"
ln -s /Applications target/dist/image/Applications
hdiutil create -quiet -volname "Say It Down" -srcfolder target/dist/image -ov -format UDZO "target/dist/say-it-down-$version-mac.dmg"

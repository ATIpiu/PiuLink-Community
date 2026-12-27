#!/usr/bin/env bash
# Build and verify an unsigned arm64 iOS IPA locally on macOS (Xcode + Rust iOS targets).
# Usage: bash apps/ios-client/build-local-ipa.sh [output_dir]
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="${1:-$REPO_ROOT/work/ios-out}"
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"

WORK_IPHONE="$OUT_DIR/iphone"
WORK_DERIVED="$OUT_DIR/derived"
rm -rf "$WORK_IPHONE" "$WORK_DERIVED"
mkdir -p "$WORK_DERIVED"

cd "$REPO_ROOT"
python3 apps/ios-client/prepare.py "$WORK_IPHONE"

cd "$WORK_IPHONE"
xcodebuild -quiet -project Moonlight.xcodeproj -scheme Moonlight \
  -configuration Release -sdk iphoneos -destination 'generic/platform=iOS' \
  -derivedDataPath "$WORK_DERIVED" \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO \
  COPY_PHASE_STRIP=NO STRIP_INSTALLED_PRODUCT=NO ARCHS=arm64 build

cd "$REPO_ROOT"
apps=("$WORK_DERIVED"/Build/Products/Release-iphoneos/*.app)
[[ ${#apps[@]} -eq 1 && -d "${apps[0]}" ]]
app="${apps[0]}"
plist="$app/Info.plist"
value() { /usr/libexec/PlistBuddy -c "Print :$1" "$plist"; }

[[ "$(value CFBundleIdentifier)" = labs.atipiu.piulink.ios ]]
[[ "$(value DTPlatformName)" = iphoneos ]]
[[ -n "$(value NSCameraUsageDescription)" ]]
[[ -n "$(value NSLocalNetworkUsageDescription)" ]]
[[ "$(value NSBonjourServices)" = *"_nvstream._tcp"* ]]

version="$(value CFBundleShortVersionString)"
binary="$app/$(value CFBundleExecutable)"
lipo "$binary" -verify_arch arm64
xcrun strip -S "$binary"
bash apps/ios-client/verify-rust-link.sh "$app"
test -s "$app/PiuLinkMatte.html"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/Payload"
cp -R "$app" "$stage/Payload/"
resources="$stage/Payload/$(basename "$app")"
cp "$WORK_IPHONE/LICENSE.txt" "$resources/PiuLink-GPL.txt"
cp -R "$WORK_IPHONE/PiuLink-Transport-Licenses" "$resources/"
echo "Source, build recipe and pinned dependencies: https://github.com/ATIpiu/PiuLink-Community/tree/v$version/apps/ios-client" > "$resources/PiuLink-Source.txt"

IPA_OUT="$OUT_DIR/PiuLink-iOS-$version-arm64-unsigned.ipa"
rm -f "$IPA_OUT"
(cd "$stage" && /usr/bin/zip -9qry "$IPA_OUT" Payload)

shasum -a 256 "$IPA_OUT"
ls -lh "$IPA_OUT"

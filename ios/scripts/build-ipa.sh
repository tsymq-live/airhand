#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

CLEAN="${CLEAN:-0}"
if [ "${1:-}" = "--clean" ]; then
  CLEAN=1
fi

XCODEGEN="$(command -v xcodegen || echo "$HOME/airhand-ios-setup/xcodegen/bin/xcodegen")"
if [ "$CLEAN" = "1" ]; then
  "$XCODEGEN" generate >/dev/null
else
  "$XCODEGEN" generate --use-cache >/dev/null
fi

SERVER="${AIRHAND_SERVER:-}"
FP="${AIRHAND_SERVER_FP:-}"
UPDATE_REPO="${AIRHAND_UPDATE_REPO:-}"
[ -z "$SERVER" ] && echo "提示：没有设置 AIRHAND_SERVER，安装后要在“设置”里填服务器地址" >&2

filter_xcodebuild() {
  awk '
    /Build Timing Summary/ { timing=1 }
    timing { print }
    /\*\* (BUILD|ARCHIVE|EXPORT) (SUCCEEDED|FAILED) \*\*/ { if (!timing) print; timing=0; next }
    !timing && /error:/ { print }
  '
}

scripts/build-rust.sh iphoneos release
export AIRHAND_SKIP_RUST_BUILD=1

if [ -n "${TEAM_ID:-}" ]; then
  METHOD="${EXPORT_METHOD:-development}"
  rm -rf build/Airhand.xcarchive build/export
  xcodebuild -project Airhand.xcodeproj -scheme Airhand -configuration Release -sdk iphoneos \
    -destination 'generic/platform=iOS' -archivePath build/Airhand.xcarchive \
    DEVELOPMENT_TEAM="$TEAM_ID" CODE_SIGN_STYLE=Automatic CODE_SIGN_IDENTITY="Apple Development" \
    AIRHAND_SERVER="$SERVER" AIRHAND_SERVER_FP="$FP" AIRHAND_UPDATE_REPO="$UPDATE_REPO" \
    AIRHAND_SKIP_RUST_BUILD=1 COMPILER_INDEX_STORE_ENABLE=NO -showBuildTimingSummary -allowProvisioningUpdates archive 2>&1 | filter_xcodebuild
  cat > build/ExportOptions.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>method</key><string>$METHOD</string>
  <key>teamID</key><string>$TEAM_ID</string>
  <key>signingStyle</key><string>automatic</string>
</dict></plist>
EOF
  xcodebuild -exportArchive -archivePath build/Airhand.xcarchive -exportPath build/export \
    -exportOptionsPlist build/ExportOptions.plist -allowProvisioningUpdates 2>&1 | filter_xcodebuild
  echo "已生成：$(pwd)/build/export/Airhand.ipa"
  exit 0
fi

if [ "$CLEAN" = "1" ]; then
  rm -rf build/dd-release
fi
rm -rf build/Payload build/Airhand.ipa
xcodebuild -project Airhand.xcodeproj -scheme Airhand -configuration Release -sdk iphoneos \
  -destination 'generic/platform=iOS' -derivedDataPath build/dd-release \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY="" \
  AIRHAND_SERVER="$SERVER" AIRHAND_SERVER_FP="$FP" AIRHAND_UPDATE_REPO="$UPDATE_REPO" \
  AIRHAND_SKIP_RUST_BUILD=1 COMPILER_INDEX_STORE_ENABLE=NO DEBUG_INFORMATION_FORMAT=dwarf -showBuildTimingSummary build 2>&1 | filter_xcodebuild

APP=build/dd-release/Build/Products/Release-iphoneos/Airhand.app
mkdir -p build/Payload
cp -R "$APP" build/Payload/
APP=build/Payload/Airhand.app
codesign --force --sign - --entitlements Broadcast/Broadcast.entitlements "$APP/PlugIns/AirhandBroadcast.appex"
codesign --force --sign - --entitlements Airhand/Airhand.entitlements "$APP"
(cd build && zip -qry Airhand.ipa Payload)
rm -rf build/Payload
echo "已生成：$(pwd)/build/Airhand.ipa（未正式签名）"

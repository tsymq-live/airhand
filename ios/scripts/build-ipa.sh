#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

XCODEGEN="$(command -v xcodegen || echo "$HOME/airhand-ios-setup/xcodegen/bin/xcodegen")"
"$XCODEGEN" generate >/dev/null

SERVER="${AIRHAND_SERVER:-}"
FP="${AIRHAND_SERVER_FP:-}"
UPDATE_REPO="${AIRHAND_UPDATE_REPO:-}"
[ -z "$SERVER" ] && echo "提示：没有设置 AIRHAND_SERVER，安装后要在“设置”里填服务器地址" >&2

scripts/build-rust.sh iphoneos release

if [ -n "${TEAM_ID:-}" ]; then
  METHOD="${EXPORT_METHOD:-development}"
  rm -rf build/Airhand.xcarchive build/export
  xcodebuild -project Airhand.xcodeproj -scheme Airhand -configuration Release -sdk iphoneos \
    -destination 'generic/platform=iOS' -archivePath build/Airhand.xcarchive \
    DEVELOPMENT_TEAM="$TEAM_ID" CODE_SIGN_STYLE=Automatic CODE_SIGN_IDENTITY="Apple Development" \
    AIRHAND_SERVER="$SERVER" AIRHAND_SERVER_FP="$FP" AIRHAND_UPDATE_REPO="$UPDATE_REPO" -allowProvisioningUpdates archive 2>&1 | grep -E "error:|ARCHIVE (SUCCEEDED|FAILED)"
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
    -exportOptionsPlist build/ExportOptions.plist -allowProvisioningUpdates 2>&1 | grep -E "error:|EXPORT (SUCCEEDED|FAILED)"
  echo "已生成：$(pwd)/build/export/Airhand.ipa"
  exit 0
fi

rm -rf build/dd-release build/Payload build/Airhand.ipa
xcodebuild -project Airhand.xcodeproj -scheme Airhand -configuration Release -sdk iphoneos \
  -destination 'generic/platform=iOS' -derivedDataPath build/dd-release \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY="" \
  AIRHAND_SERVER="$SERVER" AIRHAND_SERVER_FP="$FP" AIRHAND_UPDATE_REPO="$UPDATE_REPO" build 2>&1 | grep -E "error:|BUILD (SUCCEEDED|FAILED)"

APP=build/dd-release/Build/Products/Release-iphoneos/Airhand.app
mkdir -p build/Payload
cp -R "$APP" build/Payload/
APP=build/Payload/Airhand.app
codesign --force --sign - --entitlements Broadcast/Broadcast.entitlements "$APP/PlugIns/AirhandBroadcast.appex"
codesign --force --sign - --entitlements Airhand/Airhand.entitlements "$APP"
(cd build && zip -qry Airhand.ipa Payload)
rm -rf build/Payload
echo "已生成：$(pwd)/build/Airhand.ipa（未正式签名）"

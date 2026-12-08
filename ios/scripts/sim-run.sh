#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
SIM="${SIM:-iPhone 18 Pro}"
export PATH="$HOME/.cargo/bin:$PATH"
XCODEGEN="$(command -v xcodegen || echo "$HOME/airhand-ios-setup/xcodegen/bin/xcodegen")"
"$XCODEGEN" generate --use-cache >/dev/null
scripts/build-rust.sh iphonesimulator debug
export AIRHAND_SKIP_RUST_BUILD=1
xcodebuild -project Airhand.xcodeproj -scheme Airhand -configuration Debug -sdk iphonesimulator \
  -destination "platform=iOS Simulator,name=$SIM" -derivedDataPath build/dd \
  AIRHAND_SERVER="${AIRHAND_SERVER:-127.0.0.1:4433}" \
  AIRHAND_SKIP_RUST_BUILD=1 COMPILER_INDEX_STORE_ENABLE=NO build 2>&1 | grep -E "error:|BUILD (SUCCEEDED|FAILED)"
xcrun simctl boot "$SIM" 2>/dev/null || true
xcrun simctl terminate "$SIM" app.airhandplus.ios 2>/dev/null || true
xcrun simctl install "$SIM" build/dd/Build/Products/Debug-iphonesimulator/Airhand.app
xcrun simctl launch "$SIM" app.airhandplus.ios "$@"

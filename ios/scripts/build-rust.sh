#!/bin/bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLATFORM="${1:-${PLATFORM_NAME:-all}}"
PROFILE="${2:-release}"

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
unset SDKROOT IPHONEOS_DEPLOYMENT_TARGET MACOSX_DEPLOYMENT_TARGET TARGET_DEVICE_PLATFORM_NAME || true
export IPHONEOS_DEPLOYMENT_TARGET=17.0

build() {
  local target="$1" out="$2"
  local flag=""
  [ "$PROFILE" = "release" ] && flag="--release"
  (cd "$HERE/native" && cargo build $flag --lib --target "$target")
  mkdir -p "$HERE/build/rust/$out"
  cp "$HERE/native/target/$target/$PROFILE/libairhand_ios.a" "$HERE/build/rust/$out/libairhand_ios.a"
}

case "$PLATFORM" in
  iphoneos) build aarch64-apple-ios iphoneos ;;
  iphonesimulator) build aarch64-apple-ios-sim iphonesimulator ;;
  all)
    build aarch64-apple-ios iphoneos
    build aarch64-apple-ios-sim iphonesimulator
    ;;
  *) echo "unknown platform $PLATFORM" >&2; exit 1 ;;
esac

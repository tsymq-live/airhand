#!/bin/bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLATFORM="${1:-${PLATFORM_NAME:-all}}"

check_prebuilt() {
  local path="$HERE/build/rust/$1/libairhand_ios.a"
  if [ ! -f "$path" ]; then
    echo "error: AIRHAND_SKIP_RUST_BUILD=1 but missing $path" >&2
    exit 1
  fi
}

if [ "${AIRHAND_SKIP_RUST_BUILD:-0}" = "1" ]; then
  case "$PLATFORM" in
    iphoneos) check_prebuilt iphoneos ;;
    iphonesimulator) check_prebuilt iphonesimulator ;;
    all)
      check_prebuilt iphoneos
      check_prebuilt iphonesimulator
      ;;
    *) echo "unknown platform $PLATFORM" >&2; exit 1 ;;
  esac
  exit 0
fi

case "${2:-release}" in
  release|Release)
    PROFILE="release"
    CARGO_PROFILE_FLAG="--release"
    ;;
  debug|Debug|dev)
    PROFILE="debug"
    CARGO_PROFILE_FLAG=""
    ;;
  *)
    echo "unknown profile ${2:-}" >&2
    exit 1
    ;;
esac

CARGO_HOME_EFF="${CARGO_HOME:-$HOME/.cargo}"
RUSTUP_HOME_EFF="${RUSTUP_HOME:-$HOME/.rustup}"
BASE_PATH="$CARGO_HOME_EFF/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"

CLEAN_PATH="$BASE_PATH"
if CARGO_PATH="$(PATH="$BASE_PATH:${PATH:-}" command -v cargo 2>/dev/null)"; then
  CARGO_DIR="$(dirname "$CARGO_PATH")"
  case ":$BASE_PATH:" in
    *":$CARGO_DIR:"*) ;;
    *)
      case "$CARGO_DIR" in
        /Applications/*) ;;
        *) CLEAN_PATH="$CARGO_DIR:$BASE_PATH" ;;
      esac
      ;;
  esac
fi

ENV_ARGS=(
  "HOME=$HOME"
  "USER=${USER:-$(id -un)}"
  "TMPDIR=${TMPDIR:-/tmp}"
  "LANG=${LANG:-en_US.UTF-8}"
  "PATH=$CLEAN_PATH"
  "CARGO_HOME=$CARGO_HOME_EFF"
  "RUSTUP_HOME=$RUSTUP_HOME_EFF"
  "IPHONEOS_DEPLOYMENT_TARGET=17.0"
)

for var in CARGO_INCREMENTAL CARGO_TERM_COLOR CARGO_NET_OFFLINE CARGO_HTTP_MULTIPLEXING \
           CARGO_REGISTRIES_CRATES_IO_PROTOCOL RUSTFLAGS RUSTC_WRAPPER \
           HTTP_PROXY HTTPS_PROXY NO_PROXY ALL_PROXY http_proxy https_proxy no_proxy all_proxy \
           SSL_CERT_FILE SSL_CERT_DIR; do
  if val="$(printenv "$var" 2>/dev/null)"; then
    ENV_ARGS+=("$var=$val")
  fi
done

build() {
  local target="$1" out="$2"
  (cd "$HERE/native" && env -i "${ENV_ARGS[@]}" cargo build ${CARGO_PROFILE_FLAG:+"$CARGO_PROFILE_FLAG"} --lib --target "$target")
  local src="$HERE/native/target/$target/$PROFILE/libairhand_ios.a"
  local dst="$HERE/build/rust/$out/libairhand_ios.a"
  mkdir -p "$HERE/build/rust/$out"
  cmp -s "$src" "$dst" 2>/dev/null || cp "$src" "$dst"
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

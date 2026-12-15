#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
CLIENT=$ROOT/client/src-tauri
PIDS=()
cleanup() {
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null || true; done
}
trap cleanup EXIT
step() { printf '\n\033[1;36m==> %s\033[0m\n' "$*"; }

n=99
while [ -e /tmp/.X11-unix/X$n ] || [ -e /tmp/.X$n-lock ]; do n=$((n + 1)); done
Xvfb :$n -screen 0 1920x1080x24 -nolisten tcp >/dev/null 2>&1 &
PIDS+=($!)
export DISPLAY=:$n
export WAYLAND_DISPLAY=
export XDG_SESSION_TYPE=x11
for _ in $(seq 50); do [ -e /tmp/.X11-unix/X$n ] && break; sleep 0.1; done
if command -v xclock >/dev/null; then
  xclock -update 1 -geometry 300x300+100+100 >/dev/null 2>&1 &
  PIDS+=($!)
fi

step "协议 + 链路库 + 服务器"
cd "$ROOT"
cargo test --quiet
cargo build --quiet -p airhand-server

step "网页控制台"
cd "$ROOT/web"
cargo test --quiet

step "客户端单元测试"
cd "$CLIENT"
cargo test --quiet --lib

step "X11 采集与输入注入（虚拟屏幕 $DISPLAY）"
cargo test --quiet --lib x11_ -- --ignored --test-threads=1

if command -v pactl >/dev/null && pactl info >/dev/null 2>&1; then
  step "声音环回采集（-60 dBFS 测试音）"
  cargo test --quiet --lib loopback_captures_tone -- --ignored
else
  step "跳过声音测试：没有 PulseAudio/PipeWire"
fi

step "端到端：真实服务器 + 被控端 + 协议级控制端"
mkdir -p "$ROOT/target/e2e"
AIRHAND_LISTEN=127.0.0.1:4433 AIRHAND_CERT="$ROOT/target/e2e/cert.pem" AIRHAND_KEY="$ROOT/target/e2e/key.pem" \
  RUST_LOG=warn "$ROOT/target/debug/airhand-server" &
SERVER=$!
PIDS+=($SERVER)
sleep 1
cargo test --quiet --lib e2e_roundtrip -- --ignored
if command -v parec >/dev/null && command -v pw-cli >/dev/null && pw-cli info 0 >/dev/null 2>&1 && pactl info >/dev/null 2>&1; then
  step "麦克风转发、断线与卸载清理（PipeWire）"
  cargo test --quiet --lib e2e_mic -- --ignored
  cargo test --quiet --lib native_mic_cleanup -- --ignored
fi
kill $SERVER
wait $SERVER 2>/dev/null || true
cargo test --quiet --lib e2e_reconnect -- --ignored

step "前端"
cd "$ROOT/client"
[ -d node_modules ] || npm ci --no-audit --no-fund
npm run --silent typecheck
npm test

step "全部通过"

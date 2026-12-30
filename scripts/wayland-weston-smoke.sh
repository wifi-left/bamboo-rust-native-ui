#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Run the Linux showcase under an isolated compositor, without XWayland.
set -euo pipefail
cd "$(dirname "$0")/.."
binary="${1:-${CARGO_TARGET_DIR:-target}/debug/showcase}"
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
export WAYLAND_DISPLAY=bamboo-smoke
unset DISPLAY
weston --backend=headless-backend.so --shell=kiosk-shell.so --no-config \
    --socket="$WAYLAND_DISPLAY" --idle-time=0 --scale="${BAMBOO_TEST_SCALE:-1}" &
pid=$!
cleanup() {
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    rmdir "$XDG_RUNTIME_DIR" 2>/dev/null || true
}
trap cleanup EXIT
for _ in {1..100}; do
    [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] && break
    kill -0 "$pid" || exit 1
    sleep 0.05
done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]
timeout 30s "$binary" --self-test

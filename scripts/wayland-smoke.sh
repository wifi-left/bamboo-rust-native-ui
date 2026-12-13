#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Headless Wayland smoke: sway (headless + pixman) plus the showcase's hidden
# `--wayland-inject` tool, which holds one virtual keyboard and pointer for the
# whole session so clicks, typing and press-move-release drags survive between
# commands (`wtype`/`wlrctl` create and destroy their device per invocation).
#
# Prerequisites (Ubuntu): sudo apt install sway wayland-utils grim wlrctl
# Build:  cargo build -p bamboo-native-ui-showcase --features wayland
# Run:    bash scripts/wayland-smoke.sh [path/to/showcase]
#
# The click coordinates assume the 1000x700 headless output and sway's default
# 2 px border + 25 px title bar; the script asserts that each step repainted by
# comparing the grim captures (deterministic PNGs) and that the app survives Esc.
set -euo pipefail

cd "$(dirname "$0")/.."

binary="${1:-${SHOWCASE:-target/debug/showcase}}"
if [[ ! -x "$binary" ]]; then
    echo "build it first: cargo build -p bamboo-native-ui-showcase --features wayland" >&2
    exit 1
fi

run="${TMPDIR:-/tmp}/bamboo-wayland-smoke"
out="target/wayland-smoke"
width=1000
height=700

rm -rf "$run" "$out"
mkdir -p "$run" "$out"
chmod 700 "$run"

export XDG_RUNTIME_DIR="$run"
printf 'output HEADLESS-1 resolution %sx%s\n' "$width" "$height" >"$run/sway.conf"

WLR_BACKENDS=headless WLR_RENDERER=pixman sway -c "$run/sway.conf" \
    >"$run/sway.log" 2>&1 &
sway_pid=$!
app_pid=""
inject_pid=""
cleanup() {
    [[ -n "$app_pid" ]] && kill "$app_pid" 2>/dev/null || true
    [[ -n "$inject_pid" ]] && kill "$inject_pid" 2>/dev/null || true
    kill "$sway_pid" 2>/dev/null || true
}
trap cleanup EXIT

for _ in $(seq 1 50); do
    socket=$(ls "$run" 2>/dev/null | grep '^wayland-' | head -1 || true)
    [[ -n "$socket" ]] && break
    sleep 0.1
done
if [[ -z "${socket:-}" ]]; then
    echo "sway did not create a Wayland socket:" >&2
    cat "$run/sway.log" >&2
    exit 1
fi
export WAYLAND_DISPLAY="$run/$socket"
export SWAYSOCK="$run/$(ls "$run" | grep '^sway-ipc' | head -1)"
export BAMBOO_UI_INJECT_EXTENT="${width}x${height}"

fifo="$run/inject"
mkfifo "$fifo"
"$binary" --wayland-inject <"$fifo" >"$run/inject.log" 2>&1 &
inject_pid=$!
exec 3>"$fifo"
# Let the virtual keyboard/pointer exist before the app binds the seat.
sleep 2
"$binary" >"$run/app.log" 2>&1 &
app_pid=$!

wlrctl toplevel waitfor app_id:bamboo-native-ui >/dev/null
sleep 2
wlrctl toplevel focus app_id:bamboo-native-ui >/dev/null
sleep 1

inject() { printf '%s\n' "$*" >&3; }
shot() { grim "$out/$1.png"; }

fail() {
    echo "wayland smoke: $1" >&2
    echo "--- app ---" >&2
    tail -20 "$run/app.log" >&2 || true
    echo "--- inject ---" >&2
    tail -20 "$run/inject.log" >&2 || true
    exit 1
}

shot before
sleep 0.5

# The greet button: a click must repaint the status label.
inject "abs 114 173"
sleep 0.3
inject "click"
sleep 0.8
shot greet
cmp -s "$out/before.png" "$out/greet.png" \
    && fail "the greet click did not repaint"

# The text field: a click focuses it and real keycodes append text.
inject "abs 502 229"
sleep 0.3
inject "click"
sleep 0.3
inject "key hello"
sleep 0.8
shot typed
cmp -s "$out/greet.png" "$out/typed.png" \
    && fail "typing did not repaint"

# A menu opens on the popup surface; Esc closes it without ending the app.
inject "abs 116 267"
sleep 0.3
inject "click"
sleep 0.8
shot menu
cmp -s "$out/typed.png" "$out/menu.png" \
    && fail "the menu popup did not appear"
inject "keycode 9"
sleep 0.6
kill -0 "$app_pid" 2>/dev/null || fail "the app exited after Esc"

# Tooltip: the greet button has one; the host dwells 450 ms before mapping the
# input-transparent popup, so the frame before the dwell differs from after.
inject "abs 114 173"
sleep 0.1
shot hover
sleep 0.9
shot tooltip
cmp -s "$out/hover.png" "$out/tooltip.png" \
    && fail "the tooltip popup did not appear"
inject "abs 600 400"
sleep 0.3
shot untooltip
cmp -s "$out/tooltip.png" "$out/untooltip.png" \
    && fail "the tooltip did not hide away from the widget"

inject "quit"
exec 3>&-
echo "wayland smoke ok: greet + typing + menu + Esc + tooltip ($out/*.png)"

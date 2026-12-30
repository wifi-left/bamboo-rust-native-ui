#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Run as an ordinary user with sway, grim and wl-clipboard installed.
# cargo build -p bamboo-native-ui-showcase --features wayland
# dbus-run-session -- bash scripts/wayland-smoke.sh [path/to/showcase]
set -euo pipefail
cd "$(dirname "$0")/.."

binary="${1:-${SHOWCASE:-${CARGO_TARGET_DIR:-target}/debug/showcase}}"
if [[ ! -x "$binary" ]]; then
    echo "build it first: cargo build -p bamboo-native-ui-showcase --features wayland" >&2
    exit 1
fi
for tool in sway swaymsg grim wl-copy wl-paste; do
    command -v "$tool" >/dev/null || { echo "missing $tool" >&2; exit 1; }
done

out="${CARGO_TARGET_DIR:-target}/wayland-smoke"
mkdir -p "$out"
run=$(mktemp -d)
export XDG_RUNTIME_DIR="$run" BAMBOO_UI_INJECT_EXTENT=1000x700
unset WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK DISPLAY
# The coordinates below are in client DIPs. Eliminate theme-dependent borders.
printf '%s\n' 'output HEADLESS-1 resolution 1000x700 position 0 0' 'default_border none' 'xwayland disable' >"$run/sway.conf"
WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_HEADLESS_OUTPUTS=1 sway -c "$run/sway.conf" \
    >"$run/sway.log" 2>&1 &
sway_pid=$!
app_pid=""
inject_pid=""
cleanup() {
    local result=$?
    if (( result != 0 )); then
        for log in "$run"/*.log; do
            echo "--- ${log##*/} ---" >&2
            tail -15 "$log" >&2
        done
    fi
    for pid in "$app_pid" "$inject_pid" "$sway_pid"; do
        if [[ -n "$pid" ]]; then
            kill "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    rm -rf -- "$run"
}
trap cleanup EXIT
fail() { echo "wayland smoke: $*" >&2; exit 1; }

for _ in {1..100}; do
    for socket in "$run"/wayland-* "$run"/sway-ipc.*.sock; do
        [[ -S "$socket" ]] || continue
        case "$socket" in
            */wayland-*) export WAYLAND_DISPLAY="$socket" ;;
            *) export SWAYSOCK="$socket" ;;
        esac
    done
    [[ -n "${WAYLAND_DISPLAY:-}" && -n "${SWAYSOCK:-}" ]] && break
    kill -0 "$sway_pid" 2>/dev/null || fail "sway exited during startup"
    sleep 0.1
done
[[ -n "${WAYLAND_DISPLAY:-}" && -n "${SWAYSOCK:-}" ]] || fail "missing compositor sockets"

# Keep a single virtual seat alive through all clicks, shortcuts and drags.
mkfifo "$run/inject"
"$binary" --wayland-inject <"$run/inject" >"$run/inject.log" 2>&1 &
inject_pid=$!
exec 3>"$run/inject"
inject() { printf '%s\n' "$@" >&3; }
shot() { grim -g "$2" "$out/$1.png"; }

"$binary" >"$run/app.log" 2>&1 &
app_pid=$!
for _ in {1..150}; do
    kill -0 "$inject_pid" 2>/dev/null || fail "injector exited"
    kill -0 "$app_pid" 2>/dev/null || fail "showcase exited"
    if swaymsg -q '[app_id="bamboo-native-ui"] focus' 2>/dev/null; then
        break
    fi
    sleep 0.1
done
swaymsg -q '[app_id="bamboo-native-ui"] focus' || fail "no showcase window"
sleep 0.5

# Compare only the status text so a hover or caret blink cannot pass the click.
shot before "32,92 420x28"
inject "abs 112 148" click
sleep 0.4
shot greet "32,92 420x28"
cmp -s "$out/before.png" "$out/greet.png" && fail "greeting did not change"

check_field() {
    inject "ctrl a" "ctrl c"
    for _ in {1..30}; do
        if [[ "$(timeout 2s wl-paste -n 2>/dev/null)" == "$1" ]]; then
            return
        fi
        sleep 0.1
    done
    fail "$2"
}
inject "abs 500 204" click "ctrl a" "key Hello!"
check_field 'Hello!' "wrong typed text or copy failed"
inject "tap 107" "ctrl v"
check_field 'Hello!Hello!' "local paste failed"
printf '竹' | wl-copy
sleep 0.3
inject "ctrl v" "key Z"
check_field '竹Z' "external paste failed"

# Drop onto the same surface that owns the data source.
inject "tap 14" "abs 112 148" down "abs 140 160"
sleep 0.3
inject "abs 500 204"
sleep 0.3
inject up
sleep 0.3
inject "abs 510 204" click
check_field 'Hello' "text drag failed"

# A popup must appear below the menu button, then disappear on Esc.
popup="32,264 180x130"
shot closed "$popup"
inject "abs 112 244" click
sleep 0.5
shot menu "$popup"
cmp -s "$out/closed.png" "$out/menu.png" && fail "menu did not appear"
inject "keycode 9"
sleep 0.5
shot dismissed "$popup"
cmp -s "$out/closed.png" "$out/dismissed.png" || fail "Esc did not dismiss the menu"

# The strip between the button and editor excludes both hover and caret.
tip="0,169 600x14"
inject "abs 112 148"
sleep 0.1
shot hover "$tip"
sleep 0.9
shot tooltip "$tip"
cmp -s "$out/hover.png" "$out/tooltip.png" && fail "tooltip did not appear"
inject "abs 600 400"
sleep 0.3
shot untooltip "$tip"
cmp -s "$out/hover.png" "$out/untooltip.png" || fail "tooltip did not hide"

# Keep the logical size fixed while crossing to a denser output. The virtual
# pointer maps its 1000-unit extent across the two 1000-DIP displays.
swaymsg -q create_output
swaymsg -q output HEADLESS-2 resolution 2000x1400 scale 2 position 1000 0
move_window() {
    swaymsg -q "[app_id=\"bamboo-native-ui\"] move container to output $1"
    swaymsg -q '[app_id="bamboo-native-ui"] focus'
    sleep 1
}
move_window HEADLESS-2
shot dense "1032,92 420x28"
inject "abs 556 148" click
sleep 0.5
shot dense_greet "1032,92 420x28"
cmp -s "$out/dense.png" "$out/dense_greet.png" && fail "click missed at scale 2"
move_window HEADLESS-1
shot restored "32,92 420x28"
inject "abs 56 148" click
sleep 0.5
shot restored_greet "32,92 420x28"
cmp -s "$out/restored.png" "$out/restored_greet.png" && fail "click missed after returning to scale 1"
kill -0 "$app_pid" 2>/dev/null || fail "showcase exited"
inject quit
exec 3>&-
echo "wayland smoke ok: greet + typing + clipboard + drag + menu + Esc + tooltip + output changes ($out/*.png)"

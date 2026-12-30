#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Headless Linux smoke test: Xvfb over TCP (x11rb does not connect to the
# abstract Unix socket that xvfb-run creates in some WSL setups).
set -euo pipefail

cd "$(dirname "$0")/.."

display="${1:-98}"
if (( $# )); then shift; fi
log="${TMPDIR:-/tmp}/bamboo-xvfb-$display.log"

Xvfb ":$display" -screen 0 1280x800x24 -listen tcp "$@" >"$log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT

sleep 1
kill -0 "$pid" 2>/dev/null || { cat "$log" >&2; exit 1; }
export DISPLAY="127.0.0.1:$display"
cargo test -p bamboo-native-ui --lib x11_presents_full_and_partial_frames -- --ignored
cargo run -p bamboo-native-ui-showcase -- --self-test

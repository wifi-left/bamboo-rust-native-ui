#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Headless Linux smoke test: Xvfb over TCP (x11rb does not connect to the
# abstract Unix socket that xvfb-run creates in some WSL setups).
set -euo pipefail

cd "$(dirname "$0")/.."

display="${1:-98}"
log="${TMPDIR:-/tmp}/bamboo-xvfb.log"

Xvfb ":$display" -screen 0 1280x800x24 -listen tcp >"$log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT

sleep 1
DISPLAY="127.0.0.1:$display" cargo run -p bamboo-native-ui-showcase -- --self-test

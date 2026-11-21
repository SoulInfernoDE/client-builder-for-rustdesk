#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
# Takes README screenshots of the app under Xvfb (Linux, needs xvfb,
# xdotool, imagemagick, dbus-x11). Uses neutral example data only.
#
#   scripts/screenshots.sh <app-binary> <out-dir> <server-key>
#
# Expects "rd.example.org" to resolve to a test hbbs (e.g. via /etc/hosts).
set -euo pipefail
APP="$1"; OUT="$2"; KEY="$3"
mkdir -p "$OUT"
export DISPLAY=:98

Xvfb "$DISPLAY" -screen 0 1100x820x24 >/dev/null 2>&1 &
XVFB=$!
trap 'kill $XVFB 2>/dev/null || true' EXIT
sleep 2

click() { xdotool mousemove "$1" "$2" click 1; sleep "${3:-0.5}"; }
typein() { click "$1" "$2"; xdotool key ctrl+a; xdotool type --delay 60 "$3"; sleep 0.5; }

for lang in en de; do
  RDCB_LANG=$lang WEBKIT_DISABLE_COMPOSITING_MODE=1 dbus-launch "$APP" >/dev/null 2>&1 &
  sleep 8
  typein 470 241 "192.0.2.0/24"
  typein 245 383 "rd.example.org"
  typein 700 383 "$KEY"
  click 985 391 5
  import -window root -crop 1040x780+0+0 +repage "$OUT/$lang-server.png"

  click 162 92
  typein 265 186 "TestDesk"
  typein 773 319 "Test Ltd"
  typein 519 630 "enable-lan-discovery=Y"
  import -window root -crop 1040x780+0+0 +repage "$OUT/$lang-client.png"

  click 264 92
  click 68 214 1
  import -window root -crop 1040x780+0+0 +repage "$OUT/$lang-output.png"
  pkill -x "$(basename "$APP")" || true
  sleep 2
done

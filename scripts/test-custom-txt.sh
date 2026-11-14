#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
# Integration check for an installed client built by rdcb (Linux .deb):
# which app name is active without custom.txt, with a custom.txt signed by
# the builder key, and with one signed by a foreign key.
#
#   scripts/test-custom-txt.sh <builder.key> <server-host> <server-key>
set -u
KEYFILE="$1"; HOST="$2"; SKEY="$3"
RD=/usr/share/rustdesk
LOGS="$HOME/.local/share/logs"
TMP="$(mktemp -d)"
export DISPLAY=:97
Xvfb "$DISPLAY" -screen 0 1024x768x24 >/dev/null 2>&1 &
XVFB=$!
trap 'kill $XVFB 2>/dev/null; rm -f "$RD/custom.txt"; rm -rf "$TMP"' EXIT
sleep 2

active_name() {
  rm -rf "$LOGS"
  timeout 10 "$RD/rustdesk" --server >/dev/null 2>&1
  ls "$LOGS" | tr '\n' ' '
}

rm -f "$RD/custom.txt"
echo "no custom.txt:          $(active_name)"

rdcb sign --host "$HOST" --key "$SKEY" --app-name OtherDesk --key-file "$KEYFILE" -o "$RD/custom.txt"
echo "custom.txt, own key:    $(active_name)"

rdcb keygen -o "$TMP/foreign.key" >/dev/null 2>&1
rdcb sign --host "$HOST" --key "$SKEY" --app-name EvilDesk --key-file "$TMP/foreign.key" -o "$RD/custom.txt"
echo "custom.txt, foreign key: $(active_name)"

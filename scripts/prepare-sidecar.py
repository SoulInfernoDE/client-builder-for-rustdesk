#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
"""Builds the rdcb CLI and places it where Tauri expects the sidecar
(app/src-tauri/binaries/rdcb-<target triple>[.exe]).

Called by the Tauri build hooks; can also be run by hand.
"""
import os
import shutil
import subprocess
import sys

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))


def host_triple():
    out = subprocess.run(["rustc", "-vV"], capture_output=True, text=True, check=True).stdout
    for line in out.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    raise SystemExit("cannot determine the Rust host triple")


def main():
    triple = os.environ.get("TAURI_ENV_TARGET_TRIPLE") or host_triple()
    profile = "debug" if os.environ.get("TAURI_ENV_DEBUG") == "true" else "release"
    cmd = ["cargo", "build", "-p", "rdcb-cli", "--target", triple]
    if profile == "release":
        cmd.append("--release")
    subprocess.run(cmd, cwd=ROOT, check=True)
    exe = ".exe" if "windows" in triple else ""
    src = os.path.join(ROOT, "target", triple, profile, "rdcb" + exe)
    dst_dir = os.path.join(ROOT, "app", "src-tauri", "binaries")
    os.makedirs(dst_dir, exist_ok=True)
    dst = os.path.join(dst_dir, f"rdcb-{triple}{exe}")
    shutil.copy2(src, dst)
    print(dst)
    return 0


if __name__ == "__main__":
    sys.exit(main())

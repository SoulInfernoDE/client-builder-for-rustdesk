#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
# Builds a customised RustDesk .deb (Flutter UI, x86_64) from source.
#
# Mirrors the upstream CI jobs "generate-bridge" and "build-rustdesk-linux"
# (.github/workflows/bridge.yml, flutter-build.yml). Tool versions are read
# from the workflows of the checked-out RustDesk tag, so the script follows
# upstream without edits.
#
# Runs as root on Ubuntu 22.04/24.04 (a dedicated build VM or container).
#
# Environment:
#   RDCB_PROFILE   profile JSON (required)
#   RDCB_KEYFILE   private builder signing key (optional; embeds a signed
#                  config and lets the client accept your custom.txt files)
#   RDCB_TAG       RustDesk git tag or branch (default: latest release)
#   RDCB_WORK      work and cache directory (default: /opt/rdcb)
#   RDCB_OUT       output directory (default: $RDCB_WORK/out)
#   RDCB_BIN       path to the rdcb CLI (default: rdcb in PATH)
#   RDCB_REPO      RustDesk git URL (default: upstream on GitHub)
#
# Progress lines start with "RDCB-STEP <name>" so frontends can show them.

set -euo pipefail
trap 'echo "recipe failed at line $LINENO: $BASH_COMMAND" >&2' ERR

: "${RDCB_PROFILE:?RDCB_PROFILE is required}"
RDCB_WORK="${RDCB_WORK:-/opt/rdcb}"
RDCB_OUT="${RDCB_OUT:-$RDCB_WORK/out}"
RDCB_BIN="${RDCB_BIN:-rdcb}"
RDCB_REPO="${RDCB_REPO:-https://github.com/rustdesk/rustdesk.git}"
RDCB_PROFILE="$(realpath "$RDCB_PROFILE")"
RECIPE="$(realpath "$0")"
[[ -n "${RDCB_KEYFILE:-}" ]] && RDCB_KEYFILE="$(realpath "$RDCB_KEYFILE")"

step() { echo "RDCB-STEP $*"; }

mkdir -p "$RDCB_WORK" "$RDCB_OUT"
RDCB_OUT="$(realpath "$RDCB_OUT")"
cd "$RDCB_WORK"
# Jobs share the source tree in the work directory: one at a time.
exec 9>"$RDCB_WORK/.rdcb.lock"
flock 9
export DEBIAN_FRONTEND=noninteractive
export PATH="$HOME/.cargo/bin:$PATH"

step packages
apt-get update -qq
apt-get install -y -qq \
  build-essential clang cmake curl gcc git g++ libayatana-appindicator3-dev \
  libasound2-dev libclang-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  libgtk-3-dev libpulse-dev libva-dev libxcb-randr0-dev libxcb-shape0-dev \
  libxcb-xfixes0-dev libxdo-dev libxfixes-dev llvm-dev nasm ninja-build \
  pkg-config python3 unzip wget xz-utils zip libssl-dev ca-certificates jq \
  autoconf automake autoconf-archive libtool >/dev/null
apt-get remove -y -qq libopus-dev >/dev/null 2>&1 || true

step source
if [[ -z "${RDCB_TAG:-}" ]]; then
  RDCB_TAG="$(curl -fsSL https://api.github.com/repos/rustdesk/rustdesk/releases/latest | jq -r .tag_name)"
fi
echo "RustDesk version: $RDCB_TAG"
SRC="$RDCB_WORK/src-$RDCB_TAG"
if [[ ! -d "$SRC/.git" ]]; then
  git clone --depth 1 --branch "$RDCB_TAG" --recurse-submodules --shallow-submodules "$RDCB_REPO" "$SRC"
else
  # Start from a pristine tree; ignored files (target/) stay as build cache.
  git -C "$SRC" reset -q --hard
  git -C "$SRC" submodule foreach --recursive -q git reset -q --hard
fi
cd "$SRC"

wf_env() { # wf_env <file> <name>: value of a top-level env entry in a workflow
  sed -n "s/^  $2: *\"\{0,1\}\([^\" #]*\)\"\{0,1\}.*/\1/p" ".github/workflows/$1" | head -n1
}
RUST_VERSION="$(wf_env flutter-build.yml RUST_VERSION)"
FLUTTER_VERSION="$(wf_env flutter-build.yml FLUTTER_VERSION)"
VCPKG_COMMIT_ID="$(wf_env flutter-build.yml VCPKG_COMMIT_ID)"
FRB_VERSION="$(wf_env bridge.yml FLUTTER_RUST_BRIDGE_VERSION)"
CARGO_EXPAND_VERSION="$(wf_env bridge.yml CARGO_EXPAND_VERSION)"
# The default bridge is generated with an older Flutter (first matrix entry).
BRIDGE_FLUTTER_VERSION="$(sed -n 's/.*flutter-version: *"\([0-9.]*\)".*/\1/p' .github/workflows/bridge.yml | head -n1)"
BRIDGE_FLUTTER_VERSION="${BRIDGE_FLUTTER_VERSION:-$FLUTTER_VERSION}"
for v in RUST_VERSION FLUTTER_VERSION VCPKG_COMMIT_ID FRB_VERSION CARGO_EXPAND_VERSION; do
  [[ -n "${!v}" ]] || { echo "cannot read $v from upstream workflows" >&2; exit 1; }
  echo "$v=${!v}"
done
echo "BRIDGE_FLUTTER_VERSION=$BRIDGE_FLUTTER_VERSION"

step rust
if ! command -v rustup >/dev/null; then
  # Pinned rustup-init checked against its SHA256 instead of piping the
  # installer script from the internet into a shell.
  RUSTUP_VERSION=1.29.3
  case "$(uname -m)" in
    x86_64) RUSTUP_TARGET=x86_64-unknown-linux-gnu
            RUSTUP_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 ;;
    aarch64) RUSTUP_TARGET=aarch64-unknown-linux-gnu
             RUSTUP_SHA256=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282 ;;
    *) echo "no pinned rustup-init for $(uname -m)" >&2; exit 1 ;;
  esac
  tmp="$(mktemp -d)"
  curl -fsSL -o "$tmp/rustup-init" \
    "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$RUSTUP_TARGET/rustup-init"
  echo "$RUSTUP_SHA256  $tmp/rustup-init" | sha256sum -c -
  chmod 755 "$tmp/rustup-init"
  "$tmp/rustup-init" -y --profile minimal --default-toolchain none
  rm -rf "$tmp"
fi
rustup toolchain install "$RUST_VERSION" --profile minimal -c rustfmt
export RUSTUP_TOOLCHAIN="$RUST_VERSION"

flutter_sha256() { # flutter_sha256 <os> <archive>: SHA256 from Flutter's release index
  curl -fsSL "https://storage.googleapis.com/flutter_infra_release/releases/releases_$1.json" |
    python3 -I -c 'import json, sys
a = sys.argv[1]
print(next(r["sha256"] for r in json.load(sys.stdin)["releases"] if r["archive"] == a))' "$2"
}

install_flutter() { # install_flutter <version> -> prints SDK path
  local dir="$RDCB_WORK/flutter-$1"
  if [[ ! -x "$dir/bin/flutter" ]]; then
    local tmp="$RDCB_WORK/flutter-$1.tar.xz"
    local archive="stable/linux/flutter_linux_$1-stable.tar.xz"
    wget -q -O "$tmp" "https://storage.googleapis.com/flutter_infra_release/releases/$archive"
    echo "$(flutter_sha256 linux "$archive")  $tmp" | sha256sum -c - >&2
    rm -rf "$dir.tmp" && mkdir -p "$dir.tmp"
    tar -xf "$tmp" -C "$dir.tmp" && mv "$dir.tmp/flutter" "$dir" && rm -rf "$dir.tmp" "$tmp"
    git config --global --add safe.directory "$dir"
    "$dir/bin/flutter" --disable-analytics >/dev/null 2>&1 || true
  fi
  echo "$dir"
}

step vcpkg
export VCPKG_ROOT="$RDCB_WORK/vcpkg"
if [[ ! -d "$VCPKG_ROOT/.git" ]]; then
  git clone -q https://github.com/microsoft/vcpkg "$VCPKG_ROOT"
fi
if [[ "$(git -C "$VCPKG_ROOT" rev-parse HEAD)" != "$VCPKG_COMMIT_ID" ]]; then
  git -C "$VCPKG_ROOT" fetch -q origin
  git -C "$VCPKG_ROOT" checkout -q "$VCPKG_COMMIT_ID"
  "$VCPKG_ROOT/bootstrap-vcpkg.sh" -disableMetrics
fi
"$VCPKG_ROOT/vcpkg" install --triplet x64-linux --x-install-root="$VCPKG_ROOT/installed"

step patch
"$RDCB_BIN" patch --profile "$RDCB_PROFILE" --source "$SRC" ${RDCB_KEYFILE:+--key-file "$RDCB_KEYFILE"}

step bridge
FLUTTER_BRIDGE="$(install_flutter "$BRIDGE_FLUTTER_VERSION")"
cargo install --list | grep -q "^cargo-expand v$CARGO_EXPAND_VERSION:" ||
  cargo install cargo-expand --version "$CARGO_EXPAND_VERSION" --locked
cargo install --list | grep -q "^flutter_rust_bridge_codegen v$FRB_VERSION:" ||
  cargo install flutter_rust_bridge_codegen --version "$FRB_VERSION" --features uuid --locked
if [[ "$BRIDGE_FLUTTER_VERSION" == "3.22.3" ]]; then
  sed -i -e 's/extended_text: 14.0.0/extended_text: 13.0.0/g' flutter/pubspec.yaml
fi
(cd flutter && PATH="$FLUTTER_BRIDGE/bin:$PATH" flutter pub get)
PATH="$FLUTTER_BRIDGE/bin:$PATH" flutter_rust_bridge_codegen \
  --rust-input ./src/flutter_ffi.rs \
  --dart-output ./flutter/lib/generated_bridge.dart \
  --c-output ./flutter/macos/Runner/bridge_generated.h
cp ./flutter/macos/Runner/bridge_generated.h ./flutter/ios/Runner/bridge_generated.h
git checkout -q -- flutter/pubspec.yaml flutter/pubspec.lock 2>/dev/null || git checkout -q -- flutter/pubspec.yaml

step cargo
sed -i 's/\["cdylib", "staticlib", "rlib"\]/["cdylib"]/g' Cargo.toml
cargo build --locked --lib --features hwcodec,flutter,unix-file-copy-paste --release

step flutter
FLUTTER="$(install_flutter "$FLUTTER_VERSION")"
FLUTTER_PATCH=".github/patches/flutter_3.24.4_dropdown_menu_enableFilter.diff"
if [[ "$FLUTTER_VERSION" == "3.24.5" && -f "$FLUTTER_PATCH" ]]; then
  git -C "$FLUTTER" apply --check "$SRC/$FLUTTER_PATCH" 2>/dev/null &&
    git -C "$FLUTTER" apply "$SRC/$FLUTTER_PATCH"
fi
export CARGO_INCREMENTAL=0 DEB_ARCH=amd64
PATH="$FLUTTER/bin:$PATH" python3 ./build.py --flutter --skip-cargo

step package
# Package, binary, unit and desktop names must equal the lower-cased app name:
# upstream derives them at runtime (src/platform/linux.rs).
jqs() { jq -r "(.\"$1\" // \"\") | gsub(\"^\\\\s+|\\\\s+$\"; \"\")" "$RDCB_PROFILE"; }
APP="$(jqs app-name)"
COMPANY="$(jqs company)"
HOMEPAGE="$(jqs homepage)"
if [[ -n "$APP" && "$APP" != "RustDesk" ]]; then
  PKG="${APP,,}"
else
  APP="RustDesk"; PKG="rustdesk"
fi

rebrand_deb() { # rebrand_deb <deb>: rename rustdesk -> $PKG inside the package
  local deb="$1" tmp x f
  tmp="$(mktemp -d)"
  x="$tmp/root"
  dpkg-deb -R "$deb" "$x"
  mv "$x/usr/share/rustdesk/rustdesk" "$x/usr/share/rustdesk/$PKG"
  mv "$x/usr/share/rustdesk" "$x/usr/share/$PKG"
  mv "$x/usr/share/$PKG/files/systemd/rustdesk.service" "$x/usr/share/$PKG/files/systemd/$PKG.service"
  while IFS= read -r -d '' f; do
    mv "$f" "$(dirname "$f")/$(basename "$f" | sed "s/^rustdesk/$PKG/")"
  done < <(find "$x/usr/share/applications" "$x/usr/share/icons" -name 'rustdesk*' -print0)
  # Text files: maintainer scripts, unit, desktop entries, polkit policy.
  while IFS= read -r -d '' f; do
    sed -i -e "s/rustdesk/$PKG/g" -e "s/RustDesk/$APP/g" "$f"
  done < <(find "$x/DEBIAN" "$x/usr/share/$PKG/files" "$x/usr/share/applications" \
             -type f ! -name md5sums ! -name control -print0)
  # Values go through the environment, never through sed patterns.
  PKG="$PKG" APP="$APP" COMPANY="$COMPANY" HOMEPAGE="$HOMEPAGE" python3 - "$x/DEBIAN/control" <<'PY'
import os, sys
path = sys.argv[1]
env = os.environ
fields = {
    "Package": env["PKG"],
    "Description": env["APP"] + " remote desktop client (built from RustDesk source)",
    "Maintainer": (env["COMPANY"] or env["APP"]) + " <noreply@invalid>",
    "Homepage": env["HOMEPAGE"],
}
out = []
for line in open(path, encoding="utf-8").read().splitlines():
    key = line.split(":", 1)[0]
    if key in fields:
        if fields[key]:
            out.append(key + ": " + fields[key])
        continue
    out.append(line)
open(path, "w", encoding="utf-8").write("\n".join(out) + "\n")
PY
  (cd "$x" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)
  # md5sums legitimately lists lib/librustdesk.so (loaded by that name).
  if grep -rIl --exclude=md5sums rustdesk "$x/DEBIAN" "$x/usr/share/$PKG/files" "$x/usr/share/applications"; then
    echo "rebranding left references to rustdesk" >&2; exit 1
  fi
  dpkg-deb --root-owner-group -Zxz -b "$x" "$deb" >/dev/null
  rm -rf "$tmp"
}

shopt -s nullglob
debs=(rustdesk*.deb)
[[ ${#debs[@]} -gt 0 ]] || { echo "build.py produced no .deb" >&2; exit 1; }
for d in "${debs[@]}"; do
  [[ "$PKG" != rustdesk ]] && rebrand_deb "$d"
  out="$RDCB_OUT/${PKG}_${RDCB_TAG}_amd64.deb"
  mv "$d" "$out"
  echo "RDCB-ARTIFACT $out"
done
step source_archive
# Corresponding source for the AGPL (sections 4-6): the patched tree, the
# patch set against upstream, upstream commits and this recipe. Note that the
# embedded client configuration is part of src/common.rs.
SRCNAME="${PKG}_${RDCB_TAG}_source"
STAGE="$(mktemp -d)"
{
  echo "Source of $APP $RDCB_TAG, built from RustDesk (AGPL-3.0-only, (c) Purslane Tech Pte. Ltd. and contributors)."
  echo "Upstream: $RDCB_REPO"
  echo "Tag: $RDCB_TAG"
  echo "Commit: $(git -C "$SRC" rev-parse HEAD)"
  echo "Submodules:"
  git -C "$SRC" submodule status --recursive
  echo "Built: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo
  echo "patches.diff lists every change against upstream. build-recipe.sh is the"
  echo "script that produced the package (tool versions are read from upstream workflows)."
} > "$STAGE/SOURCE-INFO.txt"
{
  git -C "$SRC" diff
  git -C "$SRC" submodule foreach --recursive --quiet 'git diff --src-prefix="a/$displaypath/" --dst-prefix="b/$displaypath/"'
} > "$STAGE/patches.diff"
cp "$RECIPE" "$STAGE/build-recipe.sh"
git -C "$SRC" ls-files --recurse-submodules -z |
  tar -C "$SRC" --null -T - --transform "s|^|$SRCNAME/|" -cf "$STAGE/tree.tar"
tar -C "$STAGE" --transform "s|^|$SRCNAME/|" -rf "$STAGE/tree.tar" SOURCE-INFO.txt patches.diff build-recipe.sh
gzip -9 -c "$STAGE/tree.tar" > "$RDCB_OUT/$SRCNAME.tar.gz"
rm -rf "$STAGE"
echo "RDCB-ARTIFACT $RDCB_OUT/$SRCNAME.tar.gz"

step done

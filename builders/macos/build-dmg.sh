#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
# Builds a customised RustDesk for macOS (Flutter UI) as a .dmg for the
# architecture of the build host.
#
# Mirrors the upstream CI jobs "generate-bridge" and "build-for-macOS"
# (.github/workflows/bridge.yml, flutter-build.yml); tool versions are read
# from the workflows of the checked-out RustDesk tag.
#
# Runs as a normal user on macOS with Xcode installed. Homebrew is only
# needed on Apple Silicon (gnu-sed for upstream's Flutter 3.44 patches);
# NASM is downloaded pinned as in the upstream workflow, pkgconf is built from
# pinned source, cmake and ninja come from vcpkg, CocoaPods runs on a Ruby
# from conda-forge. Written for the system bash 3.2 and BSD tools.
# Environment as for build-deb.sh; RDCB_WORK defaults to ~/rdcb. Without
# RDCB_BIN the rdcb CLI is taken from PATH or $RDCB_WORK/tools/bin, or built
# from RDCB_BUILDER_REPO.
#
# The app is signed ad hoc, not with an Apple Developer ID, so Gatekeeper
# asks the user to confirm the first start (right-click > Open).

set -euo pipefail
trap 'echo "recipe failed at line $LINENO: $BASH_COMMAND" >&2' ERR

: "${RDCB_PROFILE:?RDCB_PROFILE is required}"
RDCB_WORK="${RDCB_WORK:-$HOME/rdcb}"
RDCB_OUT="${RDCB_OUT:-$RDCB_WORK/out}"
RDCB_BIN="${RDCB_BIN:-}"
RDCB_REPO="${RDCB_REPO:-https://github.com/rustdesk/rustdesk.git}"
abspath() { (cd "$(dirname "$1")" && printf '%s/%s\n' "$(pwd)" "$(basename "$1")"); }
mkdir -p "$RDCB_WORK" "$RDCB_OUT"
RDCB_WORK="$(cd "$RDCB_WORK" && pwd)"
RDCB_OUT="$(cd "$RDCB_OUT" && pwd)"
RDCB_PROFILE="$(abspath "$RDCB_PROFILE")"
RECIPE="$(abspath "$0")"
[[ -n "${RDCB_KEYFILE:-}" ]] && RDCB_KEYFILE="$(abspath "$RDCB_KEYFILE")"

step() { echo "RDCB-STEP $*"; }

cd "$RDCB_WORK"
# Jobs share the source tree in the work directory: one at a time (macOS has
# no flock; mkdir is atomic).
until mkdir "$RDCB_WORK/.rdcb.lock" 2>/dev/null; do
  echo "waiting for another build in this work directory"; sleep 15
done
trap 'rmdir "$RDCB_WORK/.rdcb.lock" 2>/dev/null || true' EXIT

case "$(uname -m)" in
  arm64) ARCH=aarch64; TARGET=aarch64-apple-darwin; FLUTTER_ZIP_ARCH=_arm64 ;;
  *) ARCH=x86_64; TARGET=x86_64-apple-darwin; FLUTTER_ZIP_ARCH= ;;
esac

step packages
if ! xcodebuild -version >/dev/null 2>&1; then
  echo "Xcode is required: install it (App Store or developer.apple.com), then run" >&2
  echo "  sudo xcode-select -s /Applications/Xcode.app && sudo xcodebuild -license accept" >&2
  exit 1
fi
if [[ -x /opt/homebrew/bin/brew ]]; then eval "$(/opt/homebrew/bin/brew shellenv)"; fi
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1
TOOLS="$RDCB_WORK/tools"
mkdir -p "$TOOLS/bin"
export PATH="$TOOLS/bin:$HOME/.cargo/bin:$PATH"
NASM_VERSION=2.16.03
NASM_SHA256=0d29bcd8a5fc617333f4549c7c1f93d1866a4a0915c40359e0a8585bb1a5aa75
if [[ ! -x "$TOOLS/bin/nasm" ]]; then
  curl -fsSL -o "$TOOLS/nasm.zip" \
    "https://www.nasm.us/pub/nasm/releasebuilds/$NASM_VERSION/macosx/nasm-$NASM_VERSION-macosx.zip"
  echo "$NASM_SHA256  $TOOLS/nasm.zip" | shasum -a 256 -c -
  unzip -q -o -j "$TOOLS/nasm.zip" "nasm-$NASM_VERSION/nasm" -d "$TOOLS/bin"
  rm -f "$TOOLS/nasm.zip"
fi
# vcpkg needs pkg-config to fix up .pc files; built from the pinned source.
PKGCONF_VERSION=3.0.3
PKGCONF_SHA256=f9c5c8bd4185ea140c01fae0c6cae4e4ca2f315c6102d3d47d6d624de8fe382b
if ! command -v pkg-config >/dev/null; then
  PKGCONF_SRC="$TOOLS/pkgconf-$PKGCONF_VERSION"
  curl -fsSL -o "$PKGCONF_SRC.tar.gz" \
    "https://distfiles.ariadne.space/pkgconf/pkgconf-$PKGCONF_VERSION.tar.gz"
  echo "$PKGCONF_SHA256  $PKGCONF_SRC.tar.gz" | shasum -a 256 -c -
  rm -rf "$PKGCONF_SRC" && tar -xzf "$PKGCONF_SRC.tar.gz" -C "$TOOLS"
  (cd "$PKGCONF_SRC" && ./configure -q --prefix="$TOOLS" && make -s -j"$(sysctl -n hw.ncpu)" && make -s install)
  ln -sf pkgconf "$TOOLS/bin/pkg-config"
  rm -rf "$PKGCONF_SRC" "$PKGCONF_SRC.tar.gz"
fi
# CocoaPods for the Flutter plugins (preinstalled on upstream's CI runners):
# Ruby from conda-forge through a pinned micromamba, then the pinned gem.
MICROMAMBA_VERSION=2.10.0-0
COCOAPODS_VERSION=1.16.2
case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
  *UTF-8*|*utf-8*|*UTF8*|*utf8*) ;;
  *) export LANG=en_US.UTF-8 LC_ALL=en_US.UTF-8 ;;
esac
if ! command -v pod >/dev/null; then
  if [[ "$ARCH" == aarch64 ]]; then
    MM_ARCH=osx-arm64; MM_SHA256=c547639f5caf742236641c362746abb4a3505774753ecd08fe341643670c4c01
  else
    MM_ARCH=osx-64; MM_SHA256=8421462a1ef1df9f7acd114f9e2a24c1332ce4f4e29f44465b4acb44e2755172
  fi
  curl -fsSL -o "$TOOLS/micromamba" \
    "https://github.com/mamba-org/micromamba-releases/releases/download/$MICROMAMBA_VERSION/micromamba-$MM_ARCH"
  echo "$MM_SHA256  $TOOLS/micromamba" | shasum -a 256 -c -
  chmod 755 "$TOOLS/micromamba"
  rm -rf "$TOOLS/ruby" "$TOOLS/mamba"
  "$TOOLS/micromamba" create -q -y -r "$TOOLS/mamba" -p "$TOOLS/ruby" \
    -c conda-forge --override-channels ruby=3.4
  rm -rf "$TOOLS/mamba"
  # Native gem extensions call conda's compiler names; send them to Xcode's clang.
  for pair in CC:clang CXX:clang++; do
    name="$("$TOOLS/ruby/bin/ruby" -e "print RbConfig::CONFIG['${pair%%:*}'].split.first")"
    if [[ -n "$name" && "$name" != */* ]] && ! command -v "$name" >/dev/null; then
      printf '#!/bin/sh\nexec /usr/bin/%s "$@"\n' "${pair#*:}" > "$TOOLS/bin/$name"
      chmod 755 "$TOOLS/bin/$name"
    fi
  done
  "$TOOLS/ruby/bin/gem" install --no-document cocoapods -v "$COCOAPODS_VERSION"
  # Plain ruby does not see conda's gem directory without activation.
  GEMS="$("$TOOLS/ruby/bin/gem" env gemdir)"
  printf '#!/bin/sh\nexport GEM_HOME="%s" GEM_PATH="%s"\nexec "%s" "%s" "$@"\n' \
    "$GEMS" "$GEMS" "$TOOLS/ruby/bin/ruby" "$GEMS/bin/pod" > "$TOOLS/bin/pod"
  chmod 755 "$TOOLS/bin/pod"
fi
pod --version
jsonget() { # jsonget <file|-> <key>: trimmed string value of a top-level key
  python3 -I -c 'import json,sys
f = sys.stdin if sys.argv[1] == "-" else open(sys.argv[1], encoding="utf-8")
v = json.load(f).get(sys.argv[2])
print(v.strip() if isinstance(v, str) else "")' "$1" "$2"
}

step source
if [[ -z "${RDCB_TAG:-}" ]]; then
  RDCB_TAG="$(curl -fsSL https://api.github.com/repos/rustdesk/rustdesk/releases/latest | jsonget - tag_name)"
fi
echo "RustDesk version: $RDCB_TAG"
SRC="$RDCB_WORK/src-$RDCB_TAG"
if [[ ! -d "$SRC/.git" ]]; then
  git clone --depth 1 --branch "$RDCB_TAG" --recurse-submodules --shallow-submodules "$RDCB_REPO" "$SRC"
else
  git -C "$SRC" reset -q --hard
  git -C "$SRC" submodule foreach --recursive -q git reset -q --hard
fi
cd "$SRC"

wf_env() { # wf_env <file> <name>: value of a top-level env entry in a workflow
  sed -n "s/^  $2: *\"\{0,1\}\([^\" #]*\)\"\{0,1\}.*/\1/p" ".github/workflows/$1" | head -n1
}
RUST_VERSION="$(wf_env flutter-build.yml MAC_RUST_VERSION)"
if [[ "$ARCH" == aarch64 ]]; then
  FLUTTER_VERSION="$(wf_env flutter-build.yml FLUTTER_MACOS_ARM_VERSION)"
fi
FLUTTER_VERSION="${FLUTTER_VERSION:-$(wf_env flutter-build.yml FLUTTER_VERSION)}"
VCPKG_COMMIT_ID="$(wf_env flutter-build.yml VCPKG_COMMIT_ID)"
FRB_VERSION="$(wf_env bridge.yml FLUTTER_RUST_BRIDGE_VERSION)"
CARGO_EXPAND_VERSION="$(wf_env bridge.yml CARGO_EXPAND_VERSION)"
BRIDGE_FLUTTER_VERSION="$(sed -n 's/.*flutter-version: *"\([0-9.]*\)".*/\1/p' .github/workflows/bridge.yml | head -n1)"
BRIDGE_FLUTTER_VERSION="${BRIDGE_FLUTTER_VERSION:-$FLUTTER_VERSION}"
for v in RUST_VERSION FLUTTER_VERSION VCPKG_COMMIT_ID FRB_VERSION CARGO_EXPAND_VERSION; do
  [[ -n "${!v}" ]] || { echo "cannot read $v from upstream workflows" >&2; exit 1; }
  echo "$v=${!v}"
done

step rust
if ! command -v rustup >/dev/null; then
  # Pinned rustup-init checked against its SHA256 instead of piping the
  # installer script from the internet into a shell.
  RUSTUP_VERSION=1.29.3
  if [[ "$ARCH" == aarch64 ]]; then
    RUSTUP_SHA256=63752a1919a3a4793173ec70f8f212621a7ce38ba6a246095984482f4de20f9f
  else
    RUSTUP_SHA256=bc107f1fb0228de7fa32413c89c1b305cea9cd256e94b01150cd054128145429
  fi
  RUSTUP_TMP="$(mktemp -d)"
  curl -fsSL -o "$RUSTUP_TMP/rustup-init" \
    "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$TARGET/rustup-init"
  echo "$RUSTUP_SHA256  $RUSTUP_TMP/rustup-init" | shasum -a 256 -c -
  chmod 755 "$RUSTUP_TMP/rustup-init"
  "$RUSTUP_TMP/rustup-init" -y --profile minimal --default-toolchain none
  rm -rf "$RUSTUP_TMP"
fi
rustup toolchain install "$RUST_VERSION" --profile minimal -c rustfmt -t "$TARGET"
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
    local zip="$RDCB_WORK/flutter-$1.zip"
    local archive="stable/macos/flutter_macos${FLUTTER_ZIP_ARCH}_$1-stable.zip"
    curl -fsSL -o "$zip" "https://storage.googleapis.com/flutter_infra_release/releases/$archive"
    echo "$(flutter_sha256 macos "$archive")  $zip" | shasum -a 256 -c - >&2
    rm -rf "$dir.tmp" && mkdir -p "$dir.tmp"
    unzip -q "$zip" -d "$dir.tmp" && mv "$dir.tmp/flutter" "$dir" && rm -rf "$dir.tmp" "$zip"
    git config --global --add safe.directory "$dir"
    "$dir/bin/flutter" --disable-analytics >/dev/null 2>&1 || true
  fi
  echo "$dir"
}

# The rdcb CLI for this Mac: given, in PATH, cached, or built from the
# builder repository (RDCB_BUILDER_REPO) with a current toolchain.
if [[ -z "$RDCB_BIN" ]]; then
  if command -v rdcb >/dev/null; then
    RDCB_BIN="$(command -v rdcb)"
  elif [[ -x "$TOOLS/bin/rdcb" ]]; then
    RDCB_BIN="$TOOLS/bin/rdcb"
  else
    [[ -n "${RDCB_BUILDER_REPO:-}" ]] || { echo "rdcb not found: set RDCB_BIN or RDCB_BUILDER_REPO" >&2; exit 1; }
    rustup toolchain install stable --profile minimal
    cargo +stable install --locked --git "$RDCB_BUILDER_REPO" rdcb-cli --root "$TOOLS"
    RDCB_BIN="$TOOLS/bin/rdcb"
  fi
fi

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
for t in cmake ninja; do
  command -v "$t" >/dev/null || ln -sf "$("$VCPKG_ROOT/vcpkg" fetch "$t" | tail -n1)" "$TOOLS/bin/$t"
done
"$VCPKG_ROOT/vcpkg" install --x-install-root="$VCPKG_ROOT/installed"

step patch
"$RDCB_BIN" patch --profile "$RDCB_PROFILE" --source "$SRC" ${RDCB_KEYFILE:+--key-file "$RDCB_KEYFILE"}

step bridge
FLUTTER_BRIDGE="$(install_flutter "$BRIDGE_FLUTTER_VERSION")"
cargo install --list | grep -q "^cargo-expand v$CARGO_EXPAND_VERSION:" ||
  cargo install cargo-expand --version "$CARGO_EXPAND_VERSION" --locked
cargo install --list | grep -q "^flutter_rust_bridge_codegen v$FRB_VERSION:" ||
  cargo install flutter_rust_bridge_codegen --version "$FRB_VERSION" --features uuid --locked
if [[ "$BRIDGE_FLUTTER_VERSION" == "3.22.3" ]]; then
  perl -pi -e 's/extended_text: 14\.0\.0/extended_text: 13.0.0/g' flutter/pubspec.yaml
fi
(cd flutter && PATH="$FLUTTER_BRIDGE/bin:$PATH" flutter pub get)
# ffigen needs libclang: Xcode's toolchain or the Command Line Tools have it.
DEV_DIR="$(xcode-select -p)"
LLVM_DIR=
for d in "$DEV_DIR/Toolchains/XcodeDefault.xctoolchain/usr" "$DEV_DIR/usr"; do
  if [[ -f "$d/lib/libclang.dylib" ]]; then LLVM_DIR="$d"; break; fi
done
[[ -n "$LLVM_DIR" ]] || { echo "libclang.dylib not found below $DEV_DIR" >&2; exit 1; }
PATH="$FLUTTER_BRIDGE/bin:$PATH" flutter_rust_bridge_codegen --llvm-path "$LLVM_DIR" \
  --rust-input ./src/flutter_ffi.rs \
  --dart-output ./flutter/lib/generated_bridge.dart \
  --c-output ./flutter/macos/Runner/bridge_generated.h
cp ./flutter/macos/Runner/bridge_generated.h ./flutter/ios/Runner/bridge_generated.h
git checkout -q -- flutter/pubspec.yaml flutter/pubspec.lock 2>/dev/null || git checkout -q -- flutter/pubspec.yaml

step flutter
FLUTTER="$(install_flutter "$FLUTTER_VERSION")"
FLUTTER_PATCH=".github/patches/flutter_3.24.4_dropdown_menu_enableFilter.diff"
if [[ "$FLUTTER_VERSION" == "3.24.5" && -f "$FLUTTER_PATCH" ]]; then
  git -C "$FLUTTER" apply --check "$SRC/$FLUTTER_PATCH" 2>/dev/null &&
    git -C "$FLUTTER" apply "$SRC/$FLUTTER_PATCH"
fi
# Upstream's workaround for a Flutter issue on macOS.
perl -pi -e 's|(?<!//)_setFramesEnabledState\(false\);|//_setFramesEnabledState(false);|' \
  "$FLUTTER/packages/flutter/lib/src/scheduler/binding.dart"
if [[ "$ARCH" == aarch64 && -f .github/patches/apply_flutter_3.44_source_patches.sh ]]; then
  command -v brew >/dev/null || { echo "Homebrew is required on Apple Silicon (https://brew.sh)" >&2; exit 1; }
  brew list --formula gnu-sed >/dev/null 2>&1 || brew install -q gnu-sed
  PATH="$(brew --prefix gnu-sed)/libexec/gnubin:$PATH" bash .github/patches/apply_flutter_3.44_source_patches.sh
  PATH="$FLUTTER/bin:$PATH" flutter config --no-enable-swift-package-manager
fi

step cargo
export PATH="$FLUTTER/bin:$PATH"
FEATURES="--flutter --hwcodec --unix-file-copy-paste"
if [[ "$ARCH" == aarch64 ]]; then
  FEATURES="$FEATURES --screencapturekit"
  # As upstream: Flutter 3.44 needs a newer minimum macOS on Apple Silicon.
  MIN_MACOS_VERSION=12.3
  perl -pi -e "s/MACOSX_DEPLOYMENT_TARGET=[0-9]+\.[0-9]+/MACOSX_DEPLOYMENT_TARGET=$MIN_MACOS_VERSION/" build.py
  perl -pi -e "s/platform :osx, '.*'/platform :osx, '$MIN_MACOS_VERSION'/" flutter/macos/Podfile
  perl -pi -e "s/osx_minimum_system_version = \"[0-9]+\.[0-9]+\"/osx_minimum_system_version = \"$MIN_MACOS_VERSION\"/" Cargo.toml
  perl -pi -e "s/MACOSX_DEPLOYMENT_TARGET = [0-9]+\.[0-9]+;/MACOSX_DEPLOYMENT_TARGET = $MIN_MACOS_VERSION;/" flutter/macos/Runner.xcodeproj/project.pbxproj
  export MACOSX_DEPLOYMENT_TARGET="$MIN_MACOS_VERSION"
fi
python3 ./build.py $FEATURES

step package
APP="$(jsonget "$RDCB_PROFILE" app-name)"
if [[ -n "$APP" && "$APP" != "RustDesk" ]]; then
  PKG="$(printf '%s' "$APP" | tr '[:upper:]' '[:lower:]')"
else
  APP="RustDesk"; PKG="rustdesk"
fi
BUNDLE="flutter/build/macos/Build/Products/Release/$APP.app"
[[ -d "$BUNDLE" ]] || { echo "flutter produced no $BUNDLE" >&2; exit 1; }
# Ad-hoc signature (no Developer ID); keeps the bundle consistent.
codesign --force --deep --sign - "$BUNDLE"
DMG="$RDCB_OUT/${PKG}_${RDCB_TAG}_${ARCH}.dmg"
rm -f "$DMG"
DMGSTAGE="$(mktemp -d)"
chmod 755 "$DMGSTAGE"
ditto "$BUNDLE" "$DMGSTAGE/$APP.app"
ln -s /Applications "$DMGSTAGE/Applications"
hdiutil create -quiet -ov -volname "$APP Installer" -fs HFS+ -format UDZO \
  -srcfolder "$DMGSTAGE" "$DMG"
rm -rf "$DMGSTAGE"
echo "RDCB-ARTIFACT $DMG"

step source_archive
# Corresponding source for the AGPL (sections 4-6), as in build-deb.sh
# (bsdtar: -s instead of --transform).
SRCNAME="${PKG}_${RDCB_TAG}_macos_source"
STAGE="$(mktemp -d)"
{
  echo "Source of $APP $RDCB_TAG (macOS), built from RustDesk (AGPL-3.0-only, (c) Purslane Tech Pte. Ltd. and contributors)."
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
  tar -C "$SRC" --null -T - -s "|^|$SRCNAME/|" -cf "$STAGE/tree.tar"
tar -C "$STAGE" -s "|^|$SRCNAME/|" -rf "$STAGE/tree.tar" SOURCE-INFO.txt patches.diff build-recipe.sh
gzip -9 -c "$STAGE/tree.tar" > "$RDCB_OUT/$SRCNAME.tar.gz"
rm -rf "$STAGE"
echo "RDCB-ARTIFACT $RDCB_OUT/$SRCNAME.tar.gz"

step done

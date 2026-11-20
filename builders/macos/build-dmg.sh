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
# Runs as a normal user (Homebrew refuses root) on macOS with Xcode and
# Homebrew installed. Written for the system bash 3.2 and BSD tools.
# Environment as for build-deb.sh; RDCB_WORK defaults to ~/rdcb.
#
# The app is signed ad hoc, not with an Apple Developer ID, so Gatekeeper
# asks the user to confirm the first start (right-click > Open).

set -euo pipefail
trap 'echo "recipe failed at line $LINENO: $BASH_COMMAND" >&2' ERR

: "${RDCB_PROFILE:?RDCB_PROFILE is required}"
RDCB_WORK="${RDCB_WORK:-$HOME/rdcb}"
RDCB_OUT="${RDCB_OUT:-$RDCB_WORK/out}"
RDCB_BIN="${RDCB_BIN:-rdcb}"
RDCB_REPO="${RDCB_REPO:-https://github.com/rustdesk/rustdesk.git}"
abspath() { (cd "$(dirname "$1")" && printf '%s/%s\n' "$(pwd)" "$(basename "$1")"); }
mkdir -p "$RDCB_WORK" "$RDCB_OUT"
RDCB_WORK="$(cd "$RDCB_WORK" && pwd)"
RDCB_OUT="$(cd "$RDCB_OUT" && pwd)"
RDCB_PROFILE="$(abspath "$RDCB_PROFILE")"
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
if [[ -x /usr/local/bin/brew ]]; then eval "$(/usr/local/bin/brew shellenv)"; fi
command -v brew >/dev/null || { echo "Homebrew is required (https://brew.sh)" >&2; exit 1; }
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1
for f in llvm create-dmg pkg-config nasm jq cmake ninja; do
  brew list --formula "$f" >/dev/null 2>&1 || brew install -q "$f"
done
export PATH="$HOME/.cargo/bin:$PATH"

step source
if [[ -z "${RDCB_TAG:-}" ]]; then
  RDCB_TAG="$(curl -fsSL https://api.github.com/repos/rustdesk/rustdesk/releases/latest | jq -r .tag_name)"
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
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
fi
rustup toolchain install "$RUST_VERSION" --profile minimal -c rustfmt -t "$TARGET"
export RUSTUP_TOOLCHAIN="$RUST_VERSION"

install_flutter() { # install_flutter <version> -> prints SDK path
  local dir="$RDCB_WORK/flutter-$1"
  if [[ ! -x "$dir/bin/flutter" ]]; then
    local zip="$RDCB_WORK/flutter-$1.zip"
    curl -fsSL -o "$zip" "https://storage.googleapis.com/flutter_infra_release/releases/stable/macos/flutter_macos${FLUTTER_ZIP_ARCH}_$1-stable.zip"
    rm -rf "$dir.tmp" && mkdir -p "$dir.tmp"
    unzip -q "$zip" -d "$dir.tmp" && mv "$dir.tmp/flutter" "$dir" && rm -rf "$dir.tmp" "$zip"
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
PATH="$FLUTTER_BRIDGE/bin:$PATH" flutter_rust_bridge_codegen \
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
  brew list --formula gnu-sed >/dev/null 2>&1 || brew install -q gnu-sed
  PATH="$(brew --prefix gnu-sed)/libexec/gnubin:$PATH" bash .github/patches/apply_flutter_3.44_source_patches.sh
  PATH="$FLUTTER/bin:$PATH" flutter config --no-enable-swift-package-manager
fi

step cargo
export PATH="$FLUTTER/bin:$PATH"
FEATURES="--flutter --hwcodec --unix-file-copy-paste"
[[ "$ARCH" == aarch64 ]] && FEATURES="$FEATURES --screencapturekit"
python3 ./build.py $FEATURES

step package
APP="$(jq -r '(."app-name" // "") | gsub("^\\s+|\\s+$"; "")' "$RDCB_PROFILE")"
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
create-dmg --volname "$APP Installer" --window-pos 200 120 --window-size 800 400 \
  --icon-size 100 --icon "$APP.app" 200 190 --hide-extension "$APP.app" \
  --app-drop-link 600 185 "$DMG" "$BUNDLE"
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
cp "$0" "$STAGE/build-recipe.sh"
git -C "$SRC" ls-files --recurse-submodules -z |
  tar -C "$SRC" --null -T - -s "|^|$SRCNAME/|" -cf "$STAGE/tree.tar"
tar -C "$STAGE" -s "|^|$SRCNAME/|" -rf "$STAGE/tree.tar" SOURCE-INFO.txt patches.diff build-recipe.sh
gzip -9 -c "$STAGE/tree.tar" > "$RDCB_OUT/$SRCNAME.tar.gz"
rm -rf "$STAGE"
echo "RDCB-ARTIFACT $RDCB_OUT/$SRCNAME.tar.gz"

step done

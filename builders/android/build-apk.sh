#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
# Builds a customised RustDesk for Android (arm64-v8a APK, Flutter UI).
#
# Mirrors the upstream CI jobs "generate-bridge" and "build-rustdesk-android"
# (.github/workflows/bridge.yml, flutter-build.yml); tool versions are read
# from the workflows of the checked-out RustDesk tag.
#
# Runs as root on Ubuntu 22.04/24.04 and shares the work directory (vcpkg,
# Flutter, Rust) with the Linux recipe. Environment as for build-deb.sh:
#   RDCB_PROFILE, RDCB_KEYFILE, RDCB_TAG, RDCB_WORK, RDCB_OUT, RDCB_BIN, RDCB_REPO
#
# The APK is signed with the build host's Android debug key
# (~/.android/debug.keystore, created on first use). Keep that file to be able
# to publish updates that install over earlier versions.

set -euo pipefail
trap 'echo "recipe failed at line $LINENO: $BASH_COMMAND" >&2' ERR

: "${RDCB_PROFILE:?RDCB_PROFILE is required}"
RDCB_WORK="${RDCB_WORK:-/opt/rdcb}"
RDCB_OUT="${RDCB_OUT:-$RDCB_WORK/out}"
RDCB_BIN="${RDCB_BIN:-rdcb}"
RDCB_REPO="${RDCB_REPO:-https://github.com/rustdesk/rustdesk.git}"
RDCB_PROFILE="$(realpath "$RDCB_PROFILE")"
[[ -n "${RDCB_KEYFILE:-}" ]] && RDCB_KEYFILE="$(realpath "$RDCB_KEYFILE")"
ABI=arm64-v8a
RUST_TARGET=aarch64-linux-android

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
  build-essential clang cmake curl gcc git g++ gcc-multilib g++-multilib libc6-dev \
  libclang-dev libunwind-dev llvm-dev nasm ninja-build pkg-config python3 unzip wget \
  xz-utils zip ca-certificates jq openjdk-17-jdk-headless autoconf automake \
  autoconf-archive libtool >/dev/null
export JAVA_HOME=/usr/lib/jvm/java-17-openjdk-amd64
export PATH="$JAVA_HOME/bin:$PATH"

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
RUST_VERSION="$(wf_env flutter-build.yml RUST_VERSION)"
FLUTTER_VERSION="$(wf_env flutter-build.yml ANDROID_FLUTTER_VERSION)"
VCPKG_COMMIT_ID="$(wf_env flutter-build.yml VCPKG_COMMIT_ID)"
NDK_VERSION="$(wf_env flutter-build.yml NDK_VERSION)"
CARGO_NDK_VERSION="$(wf_env flutter-build.yml CARGO_NDK_VERSION)"
FRB_VERSION="$(wf_env bridge.yml FLUTTER_RUST_BRIDGE_VERSION)"
CARGO_EXPAND_VERSION="$(wf_env bridge.yml CARGO_EXPAND_VERSION)"
BRIDGE_FLUTTER_VERSION="$(sed -n 's/.*flutter-version: *"\([0-9.]*\)".*/\1/p' .github/workflows/bridge.yml | head -n1)"
BRIDGE_FLUTTER_VERSION="${BRIDGE_FLUTTER_VERSION:-$FLUTTER_VERSION}"
for v in RUST_VERSION FLUTTER_VERSION VCPKG_COMMIT_ID NDK_VERSION CARGO_NDK_VERSION FRB_VERSION CARGO_EXPAND_VERSION; do
  [[ -n "${!v}" ]] || { echo "cannot read $v from upstream workflows" >&2; exit 1; }
  echo "$v=${!v}"
done

step rust
if ! command -v rustup >/dev/null; then
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
fi
rustup toolchain install "$RUST_VERSION" --profile minimal -c rustfmt -t "$RUST_TARGET"
export RUSTUP_TOOLCHAIN="$RUST_VERSION"

step android_sdk
export ANDROID_HOME="$RDCB_WORK/android-sdk"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
if [[ ! -x "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" ]]; then
  tmp="$(mktemp -d)"
  wget -q -O "$tmp/tools.zip" https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip
  unzip -q "$tmp/tools.zip" -d "$tmp"
  mkdir -p "$ANDROID_HOME/cmdline-tools"
  rm -rf "$ANDROID_HOME/cmdline-tools/latest"
  mv "$tmp/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
  rm -rf "$tmp"
fi
# Gradle downloads the platform and build tools it needs once the licenses
# are accepted.
yes | "$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --licenses >/dev/null || true
"$ANDROID_HOME/cmdline-tools/latest/bin/sdkmanager" --install platform-tools >/dev/null
export ANDROID_NDK_HOME="$RDCB_WORK/android-ndk-$NDK_VERSION"
export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
if [[ ! -d "$ANDROID_NDK_HOME/toolchains" ]]; then
  tmp="$(mktemp -d)"
  wget -q -O "$tmp/ndk.zip" "https://dl.google.com/android/repository/android-ndk-$NDK_VERSION-linux.zip"
  unzip -q "$tmp/ndk.zip" -d "$tmp"
  rm -rf "$ANDROID_NDK_HOME"
  mv "$tmp/android-ndk-$NDK_VERSION" "$ANDROID_NDK_HOME"
  rm -rf "$tmp"
fi

install_flutter() { # install_flutter <version> -> prints SDK path
  local dir="$RDCB_WORK/flutter-$1"
  if [[ ! -x "$dir/bin/flutter" ]]; then
    local tmp="$RDCB_WORK/flutter-$1.tar.xz"
    wget -q -O "$tmp" "https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_$1-stable.tar.xz"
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
./flutter/build_android_deps.sh "$ABI"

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
cargo install --list | grep -q "^cargo-ndk v$CARGO_NDK_VERSION:" ||
  cargo install cargo-ndk --version "$CARGO_NDK_VERSION" --locked
./flutter/ndk_arm64.sh
JNI="flutter/android/app/src/main/jniLibs/$ABI"
mkdir -p "$JNI"
cp "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so" "$JNI/"
cp "target/$RUST_TARGET/release/liblibrustdesk.so" "$JNI/librustdesk.so"

step flutter
FLUTTER="$(install_flutter "$FLUTTER_VERSION")"
FLUTTER_PATCH=".github/patches/flutter_3.24.4_dropdown_menu_enableFilter.diff"
if [[ "$FLUTTER_VERSION" == "3.24.5" && -f "$FLUTTER_PATCH" ]]; then
  git -C "$FLUTTER" apply --check "$SRC/$FLUTTER_PATCH" 2>/dev/null &&
    git -C "$FLUTTER" apply "$SRC/$FLUTTER_PATCH"
fi
sed -i "s/org.gradle.jvmargs=-Xmx1024M/org.gradle.jvmargs=-Xmx2g/g" flutter/android/gradle.properties
# Sign with the host's debug key (see the header).
sed -i "s/signingConfigs.release/signingConfigs.debug/g" flutter/android/app/build.gradle
(cd flutter && PATH="$FLUTTER/bin:$PATH" flutter build apk --release --target-platform android-arm64 --split-per-abi)

step package
APP="$(jq -r '(."app-name" // "") | gsub("^\\s+|\\s+$"; "")' "$RDCB_PROFILE")"
if [[ -n "$APP" && "$APP" != "RustDesk" ]]; then PKG="${APP,,}"; else APP="RustDesk"; PKG="rustdesk"; fi
apk="flutter/build/app/outputs/flutter-apk/app-$ABI-release.apk"
[[ -f "$apk" ]] || { echo "flutter produced no $apk" >&2; exit 1; }
out="$RDCB_OUT/${PKG}_${RDCB_TAG}_arm64.apk"
cp "$apk" "$out"
echo "RDCB-ARTIFACT $out"

step source_archive
# Corresponding source for the AGPL (sections 4-6), as in build-deb.sh.
SRCNAME="${PKG}_${RDCB_TAG}_android_source"
STAGE="$(mktemp -d)"
{
  echo "Source of $APP $RDCB_TAG (Android), built from RustDesk (AGPL-3.0-only, (c) Purslane Tech Pte. Ltd. and contributors)."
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
  tar -C "$SRC" --null -T - --transform "s|^|$SRCNAME/|" -cf "$STAGE/tree.tar"
tar -C "$STAGE" --transform "s|^|$SRCNAME/|" -rf "$STAGE/tree.tar" SOURCE-INFO.txt patches.diff build-recipe.sh
gzip -9 -c "$STAGE/tree.tar" > "$RDCB_OUT/$SRCNAME.tar.gz"
rm -rf "$STAGE"
echo "RDCB-ARTIFACT $RDCB_OUT/$SRCNAME.tar.gz"

step done

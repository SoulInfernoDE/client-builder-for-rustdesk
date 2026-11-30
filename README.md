<p align="center">
  <img src="app/src-tauri/icons/icon.png" width="128" alt="Client Builder for RustDesk-based Apps logo">
</p>

<h1 align="center">Client Builder for RustDesk-based Apps</h1>

*[Deutsche Fassung](README.de.md)*

> Not affiliated with, endorsed or sponsored by RustDesk or Purslane Tech
> Pte. Ltd. "RustDesk" is used only to describe compatibility and may be a
> trademark of its owner.

An open-source tool that builds your own remote desktop client from the
RustDesk source code (AGPL-3.0), preconfigured for your self-hosted RustDesk
server, with your own name and a configuration signing key of your own.

It comes as a small cross-platform desktop app (Tauri) and as a command line
tool (`rdcb`).

| Server | Client | Output |
| --- | --- | --- |
| ![Server tab](docs/screenshots/en-server.png) | ![Client tab](docs/screenshots/en-client.png) | ![Output tab](docs/screenshots/en-output.png) |

## Features

- **Find servers in your network.** Scans the local networks for RustDesk
  servers (hbbs) and pre-fills the client settings, including the public
  server name the server announces.
- **Check a server.** Rendezvous (hbbs), relay (hbbr), WebSocket and API
  reachability, whether the server requires a key, and whether a given key is
  correct.
- **Zero-build configuration.** Creates the config string that the *official*
  RustDesk program accepts (`rustdesk --config <string>` or a renamed Windows
  installer `<name>-licensed-<string>.exe`).
- **Build your own client from source.** Applies server, key, API, relay,
  application name and any RustDesk options (default, enforced, built-in) to
  the RustDesk source and builds installable packages — on this computer, on
  a build host via SSH, or on GitHub/Forgejo Actions.
- **Your own name.** With an application name the client is renamed
  throughout: window title, texts, package, program, service and settings
  folder.
- **Source archive included.** Every build also produces the complete
  patched source code, so you can meet the AGPL when you hand out the client.
- **Your own signing key.** The built client trusts *your* key instead of the
  RustDesk company key, so you can later hand out signed `custom.txt` files to
  change the configuration without rebuilding.
- English and German user interface (locale catalogs in `locales/`).

## How it works

RustDesk reads a client configuration from a signed `custom.txt` next to the
program. Official builds only accept files signed by the RustDesk company, so
this tool builds your own AGPL client that trusts your own signing key. It
builds RustDesk from source and

1. sets the compiled-in default server, key, ports and API URL,
2. replaces the verification key for `custom.txt` with your builder key, and
3. embeds your signed configuration, so the client works without any extra
   file. Values from a valid `custom.txt` next to the program override the
   embedded ones; an invalid file is ignored.

Every source change is an anchored replacement that must match exactly once;
if RustDesk changes the code, the build stops with a clear error instead of
producing a client that silently ignores its configuration.

## Download

Installers of the desktop app (Linux `.deb`, `.rpm` and `.AppImage`, Windows
`.msi` and setup `.exe`, macOS `.dmg` for Intel Macs) and the `rdcb` command
line tool are attached to the releases of this repository. The desktop app
contains the command line tool. The macOS app is signed ad hoc: open it the
first time with right-click > Open.

## Quick start (command line)

```sh
cargo build --release -p rdcb-cli
alias rdcb=target/release/rdcb

rdcb discover                       # search the local networks
rdcb probe rd.example.org --key "$(cat id_ed25519.pub)"
rdcb config-string --host rd.example.org --key "…" --exe-name
rdcb keygen -o builder.key          # keep this file secret
rdcb build -p profile.json --key-file builder.key --ssh root@buildhost
```

A profile is a JSON file, see [`examples/profile.example.json`](examples/profile.example.json).
Options given on the command line override the profile.

## Desktop app

The app lives in `app/`. Its user interface is plain HTML/CSS/JS
(`app/ui`), the backend is `app/src-tauri`, all logic is in `crates/rdcb-core`.

```sh
cargo install tauri-cli --version "^2"
cd app/src-tauri
cargo tauri dev        # run
cargo tauri build      # installable packages for the current platform
```

The build hooks compile the `rdcb` CLI first (`scripts/prepare-sidecar.py`)
and ship it inside the app package. Linux needs the WebKitGTK development
packages
(`libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev`).

## Build hosts

The first build downloads and compiles a lot (vcpkg libraries, Rust
toolchain, Flutter SDK) and takes a long time; later builds reuse the cache in
the work directory (default `/opt/rdcb`).

| Target | Recipe | Build host |
| --- | --- | --- |
| Linux `.deb` (x86_64, Flutter UI) | `builders/linux/build-deb.sh` | Ubuntu 22.04/24.04, root, ~40 GB disk, 16 GB RAM recommended |
| Windows installer `.exe` and `.msi` (x64, Flutter UI) | `builders/windows/build-exe.ps1` | Windows 10/11 x64, administrator, ~60 GB disk; installs Visual Studio Build Tools, LLVM, Rust, Python and Git with winget |
| Android `.apk`, one per architecture: arm64, armv7, x86_64 (Flutter UI) | `builders/android/build-apk.sh` | same Linux build host as for `.deb`, ~35 GB more disk; downloads Android SDK, NDK and JDK; `RDCB_ANDROID_ABIS` (e.g. `arm64-v8a`) limits the architectures for local and CI builds |
| macOS `.dmg` (architecture of the build host, Flutter UI) | `builders/macos/build-dmg.sh` | macOS with Xcode (Homebrew only on Apple Silicon), normal user, ~60 GB disk; the app is signed ad hoc (no Developer ID) |

Choose the target with `--target linux|windows|android|macos` (CLI) or in the
app. The Windows packages include upstream's optional virtual display and
printer drivers when their checksums match.
The Android app gets its own application ID (profile field `app-id`, also
the macOS bundle ID, default `com.<name>.client`) and is signed with the build host's Android debug
key (`~/.android/debug.keystore`); keep that file to publish updates. Each
build also writes the source archive of the client
(`<name>_<version>_source.tar.gz` or `.zip`).

On macOS the client registers its own URL scheme (`<name>://`) and bundle ID.
Known limitation: in tests on macOS 26 the ad-hoc signed app window could not
reach a rendezvous server in the local network even after "Local Network"
access was allowed (its background service could); servers on the internet
are not affected. A Developer ID signature is expected to avoid this. Every
download a recipe installs tools from is checked against a pinned or
officially published checksum.

The recipe reads the tool versions (Rust, Flutter, vcpkg,
flutter_rust_bridge) from the workflows of the RustDesk version being built,
so it follows upstream automatically. Use a dedicated VM or container: the
recipe installs system packages.

To build on GitHub Actions or Forgejo Actions instead, use the workflow
template [`builders/ci/build-client.yml`](builders/ci/build-client.yml).

For SSH builds the build host needs key-based SSH login (OpenSSH server on
Windows). The recipe runs detached on the build host, so a dropped connection
does not stop the build: the builder reconnects and continues showing the
log. Only one build runs per work directory at a time. The recipe also needs
the `rdcb` program on the build host; the CLI and the app upload their
own copy automatically (the app ships it) when it was built for the build
host's system. For another system pass a matching binary with
`--upload-rdcb`, install `rdcb` there (on Windows also found in
`C:\rdcb\tools\bin`) or pass its path with `--rdcb-bin`.

## Renaming

With an application name (for example `TestDesk`) the client is renamed
consistently. RustDesk derives the package, program, systemd unit, settings
folder and URL scheme from the lower-cased name at runtime (`testdesk`), so
the name may contain only letters, digits, `-`, `.` and `+`, and no spaces.
Clients with their own name also skip RustDesk's update check, and the
builder enforces this with the options `enable-check-update` and
`allow-auto-update`.

The RustDesk copyright notice in the about dialog and the program metadata is
kept, and so is "Powered by RustDesk" on the main screen. The builder adds
"Modified by <company>, <date>" and, if given, the source code URL. With a
homepage in the profile, the client's website and privacy links open it
instead of rustdesk.com; for Windows the MSI shows an AGPL licence notice.

## Handing out built clients (AGPL)

A built client is a modified version of RustDesk and is licensed under the
AGPL-3.0. If you give it to others, you must also give them the complete
source code, keep the copyright notices and state that you modified it. The
builder helps with this:

- next to every package it writes `<name>_<version>_source.tar.gz` with the
  patched source tree, `patches.diff` (all changes against upstream),
  `SOURCE-INFO.txt` (upstream commits) and the build recipe;
- the about dialog shows the modification notice and your source URL (profile
  field `source-url`).

The embedded configuration is part of the source code. Do not put secrets such
as preset passwords into a profile for a client you hand out.

## Notes

- Checking a key against a server sends a connection request with that key.
  A wrong or empty key leaves a warning in the server log. The network search
  does not check keys.
- The server key cannot be read over the network (the open-source server has
  no key exchange). Take it from `id_ed25519.pub` in the server's data
  directory.
- Keep the builder signing key private: whoever has it can reconfigure every
  client built with it.
- Without a builder key the embedded configuration is signed with a one-time
  key: the client works the same, but cannot be re-configured with a
  `custom.txt` later.
- The company name must not contain quotes, backslashes or the characters
  `` ` $ % & | < > ^ ; ``; homepage and source URL must be http(s) URLs. These
  values end up in package scripts, installers and program metadata.

## Licence

AGPL-3.0-only, like RustDesk itself. This repository contains no RustDesk
code; see [NOTICE](NOTICE).

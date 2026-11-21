# SPDX-License-Identifier: AGPL-3.0-only
# SPDX-FileCopyrightText: 2026 SoulInfernoDE
# Builds a customised RustDesk for Windows (x64, Flutter UI): the
# self-extracting installer exe that upstream calls "rustdesk-<v>-install.exe".
#
# Mirrors the upstream CI job "build-for-windows-flutter" and the bridge job
# (.github/workflows/flutter-build.yml, bridge.yml); tool versions are read
# from the workflows of the checked-out RustDesk tag.
#
# Runs in an elevated PowerShell (5.1 or 7) on Windows 10/11 x64. Missing
# tools are installed with winget. Environment:
#   RDCB_PROFILE   profile JSON (required)
#   RDCB_KEYFILE   private builder signing key (optional)
#   RDCB_TAG       RustDesk git tag (default: latest release)
#   RDCB_WORK      work and cache directory (default: C:\rdcb)
#   RDCB_OUT       output directory (default: $RDCB_WORK\out)
#   RDCB_BIN       path to rdcb.exe (default: rdcb.exe in PATH or in
#                  $RDCB_WORK\tools\bin, else built from the builder
#                  repository with cargo)
#   RDCB_REPO      RustDesk git URL (default: upstream on GitHub)
#   RDCB_BUILDER_REPO  git URL of this builder, used to build rdcb.exe when
#                  RDCB_BIN is not set and rdcb.exe is not in PATH
#   RDCB_PREREQS_ONLY=1  only install the tools, then stop
#
# Progress lines start with "RDCB-STEP <name>" like the Linux recipe.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# Protocol lines go straight to stdout so they are never held back by the
# PowerShell pipeline, even when a later error ends the script.
function Say($line) { [Console]::Out.WriteLine($line); [Console]::Out.Flush() }
function Step($name) { Say "RDCB-STEP $name" }
function Env($name, $default) {
  $v = [Environment]::GetEnvironmentVariable($name)
  if ([string]::IsNullOrWhiteSpace($v)) { return $default } else { return $v }
}
# Run a native command and fail on a non-zero exit code.
# Runs a native program. Windows PowerShell 5.1 turns every stderr line of a
# native program into an error record when stderr is redirected, which
# 'Stop' would make fatal (rustup, git and cargo log to stderr). So stderr is
# merged into the output as plain text and only the exit code decides.
# Plain functions on purpose: an advanced function would try to bind
# arguments such as "-3.12" to its own parameters.
function Native {
  $file = $args[0]
  $rest = @($args | Select-Object -Skip 1)
  $saved = $ErrorActionPreference
  $ErrorActionPreference = 'Continue'
  try {
    & $file @rest 2>&1 | ForEach-Object { "$_" }
    $script:NativeExit = $LASTEXITCODE
  } finally {
    $ErrorActionPreference = $saved
  }
}
function Run {
  $file = $args[0]
  $rest = @($args | Select-Object -Skip 1)
  Native $file @rest
  if ($script:NativeExit -ne 0) { throw "$file $($rest -join ' ') failed with exit code $script:NativeExit" }
}
function Refresh-Path {
  $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
              [Environment]::GetEnvironmentVariable('Path', 'User') + ';' +
              "$env:USERPROFILE\.cargo\bin;C:\Program Files\LLVM\bin"
}

$Work = Env 'RDCB_WORK' 'C:\rdcb'
$Out = Env 'RDCB_OUT' (Join-Path $Work 'out')
$Repo = Env 'RDCB_REPO' 'https://github.com/rustdesk/rustdesk.git'
# Git URL of this builder; passed in by rdcb (from its Cargo metadata).
$BuilderRepo = Env 'RDCB_BUILDER_REPO' ''
New-Item -ItemType Directory -Force -Path $Work, $Out | Out-Null
# Jobs share the source tree in the work directory: one at a time. The lock
# is released when this process ends.
$lockFile = Join-Path $Work '.rdcb.lock'
while ($true) {
  try { $script:WorkLock = [IO.File]::Open($lockFile, 'OpenOrCreate', 'ReadWrite', 'None'); break }
  catch { Say 'waiting for another build in this work directory'; Start-Sleep -Seconds 15 }
}

# ---------------------------------------------------------------- packages
Step 'packages'
function Winget-Install($id, [string[]]$extra) {
  $listed = Native winget list --id $id --exact --accept-source-agreements --disable-interactivity | Out-String
  if ($listed -match [regex]::Escape($id)) { Write-Output "$id already installed"; return }
  $wargs = @('install', '--id', $id, '--exact', '--silent', '--accept-package-agreements',
             '--accept-source-agreements', '--disable-interactivity') + $extra
  Native winget @wargs
  # 0 = ok, -1978335189 = already installed / no upgrade
  if ($script:NativeExit -ne 0 -and $script:NativeExit -ne -1978335189) { throw "winget $id failed: $script:NativeExit" }
}
Winget-Install 'Git.Git' @()
Winget-Install 'Python.Python.3.12' @('--scope', 'machine')
Winget-Install 'Rustlang.Rustup' @()
Winget-Install 'LLVM.LLVM' @('--version', '15.0.6')
Winget-Install 'Microsoft.VisualStudio.2022.BuildTools' @('--override',
  '--wait --quiet --norestart --add Microsoft.VisualStudio.Workload.VCTools --add Microsoft.VisualStudio.Component.VC.ATL --includeRecommended')
Refresh-Path
# Paths in the RustDesk tree and the Flutter cache exceed MAX_PATH.
New-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\FileSystem' -Name LongPathsEnabled -Value 1 -PropertyType DWord -Force | Out-Null
Run git config --global core.longpaths true
$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin'
if ((Env 'RDCB_PREREQS_ONLY' '') -eq '1') { Step 'done'; exit 0 }

# ---------------------------------------------------------------- source
if (-not (Env 'RDCB_PROFILE' '')) { throw 'RDCB_PROFILE is required' }
$ProfilePath = (Resolve-Path $env:RDCB_PROFILE).Path
$KeyFile = Env 'RDCB_KEYFILE' ''
if ($KeyFile) { $KeyFile = (Resolve-Path $KeyFile).Path }

Step 'source'
$Tag = Env 'RDCB_TAG' ''
if (-not $Tag) {
  $Tag = (Invoke-RestMethod 'https://api.github.com/repos/rustdesk/rustdesk/releases/latest').tag_name
}
Write-Output "RustDesk version: $Tag"
$Src = Join-Path $Work "src-$Tag"
if (-not (Test-Path (Join-Path $Src '.git'))) {
  Run git clone --depth 1 --branch $Tag --recurse-submodules --shallow-submodules $Repo $Src
} else {
  Run git -C $Src reset -q --hard
  Run git -C $Src submodule foreach --recursive -q git reset -q --hard
}
Set-Location $Src

function Wf-Env($file, $name) {
  $m = Select-String -Path ".github/workflows/$file" -Pattern "^  ${name}: *`"?([^`" #]+)" | Select-Object -First 1
  if (-not $m) { throw "cannot read $name from $file" }
  return $m.Matches[0].Groups[1].Value
}
$RustVersion = Wf-Env 'flutter-build.yml' 'SCITER_RUST_VERSION'
$FlutterVersion = Wf-Env 'flutter-build.yml' 'FLUTTER_VERSION'
$VcpkgCommit = Wf-Env 'flutter-build.yml' 'VCPKG_COMMIT_ID'
$FrbVersion = Wf-Env 'bridge.yml' 'FLUTTER_RUST_BRIDGE_VERSION'
$ExpandVersion = Wf-Env 'bridge.yml' 'CARGO_EXPAND_VERSION'
$BridgeFlutter = (Select-String -Path '.github/workflows/bridge.yml' -Pattern 'flutter-version: *"([0-9.]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
"RUST=$RustVersion FLUTTER=$FlutterVersion BRIDGE_FLUTTER=$BridgeFlutter VCPKG=$VcpkgCommit FRB=$FrbVersion"

# ---------------------------------------------------------------- rust
Step 'rust'
Run rustup toolchain install $RustVersion --profile minimal -c rustfmt --target x86_64-pc-windows-msvc
$env:RUSTUP_TOOLCHAIN = $RustVersion

# ---------------------------------------------------------------- rdcb
$Rdcb = Env 'RDCB_BIN' ''
if (-not $Rdcb) {
  $cmd = Get-Command rdcb.exe -ErrorAction SilentlyContinue
  if ($cmd) { $Rdcb = $cmd.Source }
}
if (-not $Rdcb -and (Test-Path (Join-Path $Work 'tools\bin\rdcb.exe'))) {
  $Rdcb = Join-Path $Work 'tools\bin\rdcb.exe'
}
if (-not $Rdcb) {
  # Build the CLI from the builder repository with a current toolchain.
  if (-not $BuilderRepo) { throw 'rdcb.exe not found: set RDCB_BIN or RDCB_BUILDER_REPO' }
  Run rustup toolchain install stable --profile minimal
  Run cargo +stable install --locked --git $BuilderRepo rdcb-cli --root (Join-Path $Work 'tools')
  $Rdcb = Join-Path $Work 'tools\bin\rdcb.exe'
}

# ---------------------------------------------------------------- vcpkg
Step 'vcpkg'
$env:VCPKG_ROOT = Join-Path $Work 'vcpkg'
if (-not (Test-Path (Join-Path $env:VCPKG_ROOT '.git'))) {
  Run git clone -q https://github.com/microsoft/vcpkg $env:VCPKG_ROOT
}
if ((Native git -C $env:VCPKG_ROOT rev-parse HEAD) -ne $VcpkgCommit) {
  Run git -C $env:VCPKG_ROOT fetch -q origin
  Run git -C $env:VCPKG_ROOT checkout -q $VcpkgCommit
  Run (Join-Path $env:VCPKG_ROOT 'bootstrap-vcpkg.bat') -disableMetrics
}
$env:VCPKG_DEFAULT_HOST_TRIPLET = 'x64-windows-static'
Run (Join-Path $env:VCPKG_ROOT 'vcpkg.exe') install --triplet x64-windows-static "--x-install-root=$env:VCPKG_ROOT\installed"

# ---------------------------------------------------------------- patch
Step 'patch'
$patchArgs = @('patch', '--profile', $ProfilePath, '--source', $Src)
if ($KeyFile) { $patchArgs += @('--key-file', $KeyFile) }
Run $Rdcb @patchArgs

# ---------------------------------------------------------------- flutter
function Install-Flutter($version) {
  $dir = Join-Path $Work "flutter-$version"
  if (-not (Test-Path (Join-Path $dir 'bin\flutter.bat'))) {
    $zip = Join-Path $Work "flutter-$version.zip"
    $archive = "stable/windows/flutter_windows_$version-stable.zip"
    Invoke-WebRequest "https://storage.googleapis.com/flutter_infra_release/releases/$archive" -OutFile $zip
    # Verify against the SHA256 in Flutter's release index.
    $index = Invoke-RestMethod 'https://storage.googleapis.com/flutter_infra_release/releases/releases_windows.json'
    $expected = ($index.releases | Where-Object { $_.archive -eq $archive } | Select-Object -First 1).sha256
    $actual = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    if (-not $expected -or $actual -ne $expected) {
      Remove-Item -Force $zip
      throw "checksum mismatch for $archive"
    }
    $tmp = "$dir.tmp"
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive $zip -DestinationPath $tmp
    Move-Item (Join-Path $tmp 'flutter') $dir
    Remove-Item -Recurse -Force $tmp, $zip
    Run git config --global --add safe.directory ($dir -replace '\\', '/')
    Native (Join-Path $dir 'bin\flutter.bat') --disable-analytics | Out-Null
  }
  return $dir
}

Step 'bridge'
$FlutterBridge = Install-Flutter $BridgeFlutter
$installed = Native cargo install --list | Out-String
if ($installed -notmatch "cargo-expand v$([regex]::Escape($ExpandVersion)):") {
  Run cargo install cargo-expand --version $ExpandVersion --locked
}
if ($installed -notmatch "flutter_rust_bridge_codegen v$([regex]::Escape($FrbVersion)):") {
  Run cargo install flutter_rust_bridge_codegen --version $FrbVersion --features uuid --locked
}
if ($BridgeFlutter -eq '3.22.3') {
  (Get-Content flutter/pubspec.yaml) -replace 'extended_text: 14.0.0', 'extended_text: 13.0.0' | Set-Content flutter/pubspec.yaml
}
$savedPath = $env:Path
$env:Path = "$FlutterBridge\bin;$env:Path"
Push-Location flutter; Run flutter.bat pub get; Pop-Location
Run flutter_rust_bridge_codegen --rust-input ./src/flutter_ffi.rs --dart-output ./flutter/lib/generated_bridge.dart --c-output ./flutter/macos/Runner/bridge_generated.h
Copy-Item ./flutter/macos/Runner/bridge_generated.h ./flutter/ios/Runner/bridge_generated.h -Force
$env:Path = $savedPath
Run git checkout -q -- flutter/pubspec.yaml
if (Test-Path flutter/pubspec.lock) { Native git checkout -q -- flutter/pubspec.lock | Out-Null }

Step 'flutter'
$Flutter = Install-Flutter $FlutterVersion
$env:Path = "$Flutter\bin;$env:Path"
Run flutter.bat precache --windows
# Upstream replaces the engine with its own build (window and texture fixes).
$engineZip = Join-Path $Work 'windows-x64-release.zip'
$engineDir = Join-Path $Flutter 'bin\cache\artifacts\engine\windows-x64-release'
$engineStamp = Join-Path $engineDir '.rdcb-engine'
if (-not (Test-Path $engineStamp)) {
  Invoke-WebRequest 'https://github.com/rustdesk/engine/releases/download/main/windows-x64-release.zip' -OutFile $engineZip
  # The "main" release asset is mutable: pin the reviewed build (2024-12-01).
  $engineSha = 'ec8cabf36ee4ff24c8d98de25b00e70781eb03876265aee84d0fe554a110036e'
  if ((Get-FileHash $engineZip -Algorithm SHA256).Hash.ToLower() -ne $engineSha) {
    Remove-Item -Force $engineZip
    throw 'checksum mismatch for the RustDesk Flutter engine (upstream changed it; review and update the pin)'
  }
  $tmp = Join-Path $Work 'engine.tmp'
  if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
  Expand-Archive $engineZip -DestinationPath $tmp
  Copy-Item (Join-Path $tmp '*') $engineDir -Recurse -Force
  Remove-Item -Recurse -Force $tmp, $engineZip
  Set-Content $engineStamp 'replaced'
}
$flutterPatch = '.github/patches/flutter_3.24.4_dropdown_menu_enableFilter.diff'
if ($FlutterVersion -eq '3.24.5' -and (Test-Path $flutterPatch)) {
  Native git -C $Flutter apply --check (Resolve-Path $flutterPatch) | Out-Null
  if ($script:NativeExit -eq 0) { Run git -C $Flutter apply (Resolve-Path $flutterPatch) }
}

Step 'cargo'
# build.py runs cargo, flutter and the portable packer; --vram as upstream.
$env:CARGO_INCREMENTAL = '0'
# build.py and the portable packer call "python3", which on Windows is only
# the Microsoft Store placeholder. A shim first in PATH points to real Python.
$python = (Native py -3.12 -c 'import sys; print(sys.executable)' | Select-Object -Last 1).Trim()
$shim = Join-Path $Work 'tools\shim'
New-Item -ItemType Directory -Force -Path $shim | Out-Null
Set-Content -Path (Join-Path $shim 'python3.cmd') -Value "@`"$python`" %*" -Encoding ascii
$env:Path = "$shim;$env:Path"
Run py -3.12 -m pip install -q -r libs/portable/requirements.txt
# Without packing: the drivers go into the program folder first.
Run py -3.12 ./build.py --portable --flutter --skip-portable-pack --hwcodec --vram
$release = 'flutter\build\windows\x64\runner\Release'

Step 'drivers'
# Optional drivers that upstream ships: the virtual display (usbmmidd_v2) and
# the RustDesk printer driver. Download URLs come from the upstream workflow;
# files are checked against pinned or published SHA-256 sums and skipped,
# with a warning, when they do not match.
$wf = Get-Content '.github/workflows/flutter-build.yml' -Raw
$dl = Join-Path $Work 'drivers'
New-Item -ItemType Directory -Force -Path $dl | Out-Null
function Fetch($url) {
  $file = Join-Path $dl ([IO.Path]::GetFileName($url))
  if (-not (Test-Path $file)) { Invoke-WebRequest $url -OutFile $file }
  $file
}
$UsbmmiddSha256 = '629b51e9944762bae73948171c65d09a79595cf4c771a82ebc003fbba5b24f51'
$m = [regex]::Match($wf, 'https://\S+/usbmmidd_v2\.zip')
if ($m.Success) {
  $zip = Fetch $m.Value
  if ((Get-FileHash $zip -Algorithm SHA256).Hash -eq $UsbmmiddSha256) {
    $tmp = Join-Path $dl 'usbmmidd.tmp'
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive $zip -DestinationPath $tmp
    $drv = Join-Path $tmp 'usbmmidd_v2'
    Remove-Item -Recurse -Force (Join-Path $drv 'Win32')
    Remove-Item -Force (Join-Path $drv 'deviceinstaller64.exe'), (Join-Path $drv 'deviceinstaller.exe'), (Join-Path $drv 'usbmmidd.bat')
    $target = Join-Path $release 'usbmmidd_v2'
    if (Test-Path $target) { Remove-Item -Recurse -Force $target }
    Move-Item $drv $target
    Remove-Item -Recurse -Force $tmp
    Say 'virtual display driver added'
  } else {
    Say 'WARNING: usbmmidd_v2.zip does not match the pinned checksum; virtual display driver skipped'
    Remove-Item -Force $zip
  }
} else {
  Say 'WARNING: no virtual display driver URL in the upstream workflow; skipped'
}
$m = [regex]::Match($wf, 'https://\S+/(rustdesk_printer_driver_v[0-9][0-9.\-]*)\.zip')
if ($m.Success) {
  $name = $m.Groups[1].Value
  $base = $m.Value.Substring(0, $m.Value.LastIndexOf('/'))
  $sums = Get-Content (Fetch "$base/sha256sums")
  $want = @{}
  foreach ($line in $sums) {
    if ($line -match '^([a-fA-F0-9]{64}) \*(\S+)$') { $want[$Matches[2]] = $Matches[1].ToUpper() }
  }
  $driverZip = Fetch $m.Value
  $adapterZip = Fetch "$base/printer_driver_adapter.zip"
  $ok = ($want["$name.zip"] -eq (Get-FileHash $driverZip -Algorithm SHA256).Hash) -and
        ($want['printer_driver_adapter.zip'] -eq (Get-FileHash $adapterZip -Algorithm SHA256).Hash)
  if ($ok) {
    $tmp = Join-Path $dl 'printer.tmp'
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive $driverZip -DestinationPath $tmp
    Expand-Archive $adapterZip -DestinationPath $tmp
    $drivers = Join-Path $release 'drivers'
    New-Item -ItemType Directory -Force -Path $drivers | Out-Null
    $target = Join-Path $drivers 'RustDeskPrinterDriver'
    if (Test-Path $target) { Remove-Item -Recurse -Force $target }
    Move-Item (Join-Path $tmp $name) $target
    Move-Item -Force (Join-Path $tmp 'printer_driver_adapter.dll') $release
    Remove-Item -Recurse -Force $tmp
    Say 'printer driver added'
  } else {
    Say 'WARNING: printer driver checksums do not match; printer driver skipped'
    Remove-Item -Force $driverZip, $adapterZip, (Join-Path $dl 'sha256sums')
  }
} else {
  Say 'WARNING: no printer driver URL in the upstream workflow; skipped'
}

Step 'portable'
# Same as build.py's packing step, now with the drivers in the folder.
Push-Location libs\portable
try {
  Run py -3.12 ./generate.py -f "../../$release/" -o . -e "../../$release/rustdesk.exe"
} finally {
  Pop-Location
}
if (-not (Test-Path 'target\release\rustdesk-portable-packer.exe')) { throw 'portable packer was not built' }

# ---------------------------------------------------------------- package
Step 'package'
$prof = Get-Content $ProfilePath -Raw -Encoding UTF8 | ConvertFrom-Json
$app = "$($prof.'app-name')".Trim()
$pkg = if ($app -and $app -ne 'RustDesk') { $app.ToLower() } else { 'rustdesk' }
$dest = Join-Path $Out "${pkg}_${Tag}_x86_64-install.exe"
Move-Item 'target\release\rustdesk-portable-packer.exe' $dest -Force
Say "RDCB-ARTIFACT $dest"

Step 'msi'
# Same steps as upstream's "Build msi" job (res/msi: WiX v4 + custom actions).
if (-not $app) { $app = 'RustDesk' }
$company = "$($prof.company)".Trim()
$sourceUrl = "$($prof.'source-url')".Trim()
Native git clean -fdq -- res/msi | Out-Null
$dist = Join-Path $Work "dist-$Tag"
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
Copy-Item -Recurse $release $dist
# preprocess.py looks for <app name>.exe in the dist directory.
if ($app -ne 'RustDesk') { Rename-Item (Join-Path $dist 'rustdesk.exe') "$app.exe" }
$nuget = Join-Path $Work 'tools\nuget.exe'
if (-not (Test-Path $nuget)) {
  New-Item -ItemType Directory -Force (Split-Path $nuget) | Out-Null
  Invoke-WebRequest 'https://dist.nuget.org/win-x86-commandline/v7.9.0/nuget.exe' -OutFile $nuget
  $sig = Get-AuthenticodeSignature $nuget
  if ((Get-FileHash $nuget -Algorithm SHA256).Hash.ToLower() -ne '992d70cac5b06c38efec91806caba64cdcc07e6d963a0959dbbbaf264d33b800' -or
      $sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'O=Microsoft Corporation') {
    Remove-Item -Force $nuget
    throw 'nuget.exe failed the checksum or signature check'
  }
}
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$msbuild = (Native $vswhere -latest -products * -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe' | Select-Object -First 1).Trim()
if (-not $msbuild) { throw 'MSBuild not found' }
Push-Location res\msi
try {
  $manufacturer = if ($company) { $company } elseif ($app -ne 'RustDesk') { $app } else { 'Purslane Tech Pte. Ltd.' }
  # Not through the python3.cmd shim: cmd.exe would interpret the arguments.
  Run py -3.12 preprocess.py --arp -d $dist --app-name $app -m $manufacturer
  if ($app -ne 'RustDesk') {
    # preprocess.py rewrites the upstream text by swapping the company name,
    # which would drop the upstream copyright. Ship an AGPL notice instead.
    function Rtf($text) {
      $sb = New-Object Text.StringBuilder
      foreach ($c in $text.ToCharArray()) {
        $code = [int]$c
        if ($c -eq '\' -or $c -eq '{' -or $c -eq '}') { [void]$sb.Append('\' + $c) }
        elseif ($code -gt 32767) { [void]$sb.Append("\u$($code - 65536)?") }
        elseif ($code -gt 127) { [void]$sb.Append("\u$code?") }
        else { [void]$sb.Append($c) }
      }
      $sb.ToString()
    }
    $who = if ($company) { $company } else { $app }
    $notice = "Modified by $who, $((Get-Date).ToUniversalTime().ToString('yyyy-MM-dd'))."
    if ($sourceUrl) { $notice += " Source code: $sourceUrl" }
    $paras = @(
      $app,
      "This program is a modified version of RustDesk (https://github.com/rustdesk/rustdesk), Copyright (C) Purslane Tech Pte. Ltd. and contributors.",
      $notice,
      'This program is free software: you can redistribute it and/or modify it under the terms of the GNU Affero General Public License as published by the Free Software Foundation, version 3.',
      'This program is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the GNU Affero General Public License for more details: https://www.gnu.org/licenses/agpl-3.0.html'
    )
    $body = ($paras | ForEach-Object { (Rtf $_) + '\par\par' }) -join "`r`n"
    Set-Content -Path 'Package\License.rtf' -Encoding ascii -Value "{\rtf1\ansi\deff0{\fonttbl{\f0\fswiss Segoe UI;}}\f0\fs18`r`n$body`r`n}"
  }
  Run $nuget restore msi.sln
  # Quoted: PowerShell would split -p:Name=Value into two arguments.
  Run $msbuild msi.sln '-p:Configuration=Release' '-p:Platform=x64' '/p:TargetVersion=Windows10' '-verbosity:minimal'
  $msi = Get-ChildItem 'Package\bin\*\Release\en-us\Package.msi' | Select-Object -First 1
  if (-not $msi) { throw 'msbuild produced no Package.msi' }
  $msiDest = Join-Path $Out "${pkg}_${Tag}_x64.msi"
  Move-Item $msi.FullName $msiDest -Force
  Say "RDCB-ARTIFACT $msiDest"
} finally {
  Pop-Location
}

Step 'source_archive'
$name = "${pkg}_${Tag}_source"
$stage = Join-Path $Work "stage-$name"
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Path $stage | Out-Null
@(
  "Source of $app $Tag, built from RustDesk (AGPL-3.0-only, (c) Purslane Tech Pte. Ltd. and contributors).",
  "Upstream: $Repo", "Tag: $Tag", "Commit: $(Native git rev-parse HEAD)", 'Submodules:'
) + (Native git submodule status --recursive) + @(
  "Built: $((Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'))", '',
  'patches.diff lists every change against upstream. build-recipe.ps1 is the',
  'script that produced the package (tool versions are read from upstream workflows).'
) | Set-Content (Join-Path $stage 'SOURCE-INFO.txt') -Encoding utf8
(Native git diff) + (Native git submodule foreach --recursive --quiet 'git diff --src-prefix="a/$displaypath/" --dst-prefix="b/$displaypath/"') |
  Set-Content (Join-Path $stage 'patches.diff') -Encoding utf8
Copy-Item $PSCommandPath (Join-Path $stage 'build-recipe.ps1')
$files = Native git ls-files --recurse-submodules
$tree = Join-Path $stage $name
foreach ($f in $files) {
  $target = Join-Path $tree $f
  New-Item -ItemType Directory -Force -Path (Split-Path $target) | Out-Null
  Copy-Item -LiteralPath $f -Destination $target -ErrorAction SilentlyContinue
}
Move-Item (Join-Path $stage '*.txt'), (Join-Path $stage '*.diff'), (Join-Path $stage '*.ps1') $tree
$zipOut = Join-Path $Out "$name.zip"
if (Test-Path $zipOut) { Remove-Item $zipOut }
Compress-Archive -Path $tree -DestinationPath $zipOut
Remove-Item -Recurse -Force $stage
Say "RDCB-ARTIFACT $zipOut"

Step 'done'

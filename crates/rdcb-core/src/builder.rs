// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Build backends.
//!
//! A build runs a recipe script (e.g. `builders/linux/build-deb.sh`) with the
//! profile and optional signing key, either on this machine or on a remote
//! host via the system `ssh`/`scp`. The script reports progress with lines
//! `RDCB-STEP <name>` and results with `RDCB-ARTIFACT <path>`.
//!
//! On SSH hosts the recipe runs detached from the SSH session and writes
//! `job.log`; the builder follows that log and reconnects after a dropped
//! connection, so a network hiccup does not kill an hour-long build. The
//! detached runner ends the log with `RDCB-EXIT <code>`.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};

use crate::{ClientProfile, Error, Result};

/// Build targets and their recipes (paths relative to the repository or the
/// app's resource directory).
pub const TARGETS: &[(&str, &str)] = &[
    ("linux", "builders/linux/build-deb.sh"),
    ("windows", "builders/windows/build-exe.ps1"),
    ("android", "builders/android/build-apk.sh"),
    ("macos", "builders/macos/build-dmg.sh"),
];

/// Recipe path for a target name.
pub fn recipe_for_target(target: &str) -> Option<&'static str> {
    TARGETS.iter().find(|(t, _)| *t == target).map(|(_, r)| *r)
}

/// Where a build runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Backend {
    /// Run the recipe on this machine (needs root on Linux for apt).
    Local,
    /// Run the recipe on a remote host via SSH (key-based login).
    Ssh {
        /// `user@host` or an alias from `~/.ssh/config`.
        destination: String,
        #[serde(default)]
        port: Option<u16>,
        #[serde(default)]
        identity_file: Option<PathBuf>,
        /// Work directory on the remote host.
        #[serde(default = "default_remote_dir")]
        remote_dir: String,
    },
}

/// Repository of this builder (Cargo metadata); recipes use it to build the
/// CLI on hosts where the local binary cannot run (e.g. Windows from Linux).
const BUILDER_REPO: &str = env!("CARGO_PKG_REPOSITORY");

fn default_remote_dir() -> String {
    "/opt/rdcb".into()
}

#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub backend: Backend,
    /// Recipe script on this machine.
    pub recipe: PathBuf,
    pub profile: ClientProfile,
    /// Private builder signing key (base64), optional.
    pub signing_key: Option<String>,
    /// RustDesk tag; `None` builds the latest release.
    pub rustdesk_tag: Option<String>,
    /// Path of the rdcb CLI on the build host. When `None`, `local_rdcb` is
    /// used (locally directly, via SSH uploaded into the job directory);
    /// without both, `rdcb` is taken from PATH on the build host.
    pub rdcb_bin: Option<String>,
    /// The rdcb CLI on this machine, e.g. the running CLI or the app sidecar.
    pub local_rdcb: Option<PathBuf>,
    /// Local directory for the resulting artifacts.
    pub output_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum BuildEvent {
    Step { name: String },
    Log { line: String },
    Artifact { path: PathBuf },
    /// The SSH connection dropped; the build keeps running on the host and
    /// the log is followed again from where it stopped.
    Reconnecting { attempt: u32 },
    Finished { success: bool, artifacts: Vec<PathBuf> },
}

/// Parses one output line of a recipe.
pub fn classify_line(line: &str) -> BuildEvent {
    if let Some(s) = line.strip_prefix("RDCB-STEP ") {
        BuildEvent::Step { name: s.trim().to_owned() }
    } else if let Some(p) = line.strip_prefix("RDCB-ARTIFACT ") {
        BuildEvent::Artifact { path: PathBuf::from(p.trim()) }
    } else {
        BuildEvent::Log { line: line.to_owned() }
    }
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn ssh_base(program: &str, port: Option<u16>, identity: &Option<PathBuf>) -> Command {
    let mut c = Command::new(program);
    c.args(["-o", "BatchMode=yes"]);
    if let Some(p) = port {
        c.arg(if program == "scp" { "-P" } else { "-p" }).arg(p.to_string());
    }
    if let Some(i) = identity {
        c.arg("-i").arg(i);
    }
    c
}

fn run_checked(mut c: Command) -> Result<()> {
    let out = c.stdin(Stdio::null()).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::Build(format!(
            "{:?} failed: {}",
            c.get_program(),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Result of following one command's output.
struct Streamed {
    success: bool,
    artifacts: Vec<PathBuf>,
    /// Lines received on stdout (used to resume a followed log).
    stdout_lines: usize,
    /// Exit code reported by a detached runner (`RDCB-EXIT <code>`).
    exit: Option<i32>,
}

/// Runs `cmd`, forwards its merged output as events. Output is decoded
/// lossily: Windows hosts do not always write UTF-8.
fn stream(mut cmd: Command, on_event: &dyn Fn(BuildEvent)) -> Result<Streamed> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // (stdout?, text, line complete?)
    let (tx, rx) = mpsc::channel::<(bool, String, bool)>();
    let mut readers = Vec::new();
    for (is_stdout, r) in [
        (true, Box::new(child.stdout.take().expect("piped")) as Box<dyn std::io::Read + Send>),
        (false, Box::new(child.stderr.take().expect("piped"))),
    ] {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            let mut reader = BufReader::new(r);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let complete = buf.ends_with(b"\n");
                        let line = String::from_utf8_lossy(&buf);
                        let line = line.trim_end_matches(['\r', '\n']).to_owned();
                        if tx.send((is_stdout, line, complete)).is_err() {
                            break;
                        }
                    }
                }
            }
        }));
    }
    drop(tx);
    let mut out = Streamed { success: false, artifacts: Vec::new(), stdout_lines: 0, exit: None };
    for (is_stdout, line, complete) in rx {
        // A line cut off by a dropped connection is shown but neither counted
        // (the follow-up resumes before it) nor parsed as a protocol line.
        if !complete {
            on_event(BuildEvent::Log { line });
            continue;
        }
        if is_stdout {
            out.stdout_lines += 1;
        }
        if let Some(code) = line.strip_prefix("RDCB-EXIT ") {
            out.exit = code.trim().parse().ok().or(Some(1));
            continue;
        }
        let ev = classify_line(&line);
        if let BuildEvent::Artifact { path } = &ev {
            out.artifacts.push(path.clone());
        }
        on_event(ev);
    }
    for r in readers {
        r.join().ok();
    }
    out.success = child.wait()?.success();
    Ok(out)
}

/// Removes a local job directory (which may hold the signing key) on every
/// exit path, including errors.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// Runs a build and returns the local artifact paths.
pub fn run(req: &BuildRequest, on_event: &dyn Fn(BuildEvent)) -> Result<Vec<PathBuf>> {
    req.profile.validate()?;
    if !req.recipe.is_file() {
        return Err(Error::Build(format!("recipe not found: {}", req.recipe.display())));
    }
    std::fs::create_dir_all(&req.output_dir)?;
    // Recipes change their working directory, so they need an absolute path.
    let mut req = req.clone();
    req.output_dir = std::fs::canonicalize(&req.output_dir)?;
    let req = &req;
    let profile_json = serde_json::to_string_pretty(&req.profile)?;

    let result = match &req.backend {
        Backend::Local => run_local(req, &profile_json, on_event),
        Backend::Ssh { destination, port, identity_file, remote_dir } => run_ssh(
            req,
            &profile_json,
            destination,
            *port,
            identity_file,
            remote_dir,
            on_event,
        ),
    };
    let (success, artifacts) = match result {
        Ok(v) => v,
        Err(e) => {
            on_event(BuildEvent::Finished { success: false, artifacts: vec![] });
            return Err(e);
        }
    };
    on_event(BuildEvent::Finished { success, artifacts: artifacts.clone() });
    if success {
        Ok(artifacts)
    } else {
        Err(Error::Build("recipe failed, see log".into()))
    }
}

fn write_private_file(path: &Path, content: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(content.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(path, content)?;
    Ok(())
}

fn run_local(
    req: &BuildRequest,
    profile_json: &str,
    on_event: &dyn Fn(BuildEvent),
) -> Result<(bool, Vec<PathBuf>)> {
    let job = req.output_dir.join(".job");
    std::fs::create_dir_all(&job)?;
    let _cleanup = RemoveOnDrop(job.clone());
    let profile = job.join("profile.json");
    std::fs::write(&profile, profile_json)?;
    let mut cmd = match RemoteShell::for_recipe(&req.recipe) {
        RemoteShell::Posix => Command::new("bash"),
        RemoteShell::PowerShell => {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]);
            c
        }
    };
    cmd.arg(&req.recipe)
        .env("RDCB_PROFILE", &profile)
        .env("RDCB_OUT", &req.output_dir);
    let key_path = job.join("builder.key");
    if let Some(k) = &req.signing_key {
        write_private_file(&key_path, k)?;
        cmd.env("RDCB_KEYFILE", &key_path);
    }
    if let Some(t) = &req.rustdesk_tag {
        cmd.env("RDCB_TAG", t);
    }
    if let Some(b) = &req.rdcb_bin {
        cmd.env("RDCB_BIN", b);
    } else if let Some(b) = req.local_rdcb.as_ref().filter(|p| p.is_file()) {
        cmd.env("RDCB_BIN", b);
    }
    let r = stream(cmd, on_event)?;
    Ok((r.success, r.artifacts))
}

/// True for the macOS recipe (runs as a normal user, needs Mach-O tools).
fn is_macos_recipe(recipe: &Path) -> bool {
    recipe.file_name().is_some_and(|n| n == "build-dmg.sh")
}

/// Shell dialect of the build host, chosen by the recipe type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteShell {
    /// `*.sh` recipes on Linux/macOS hosts.
    Posix,
    /// `*.ps1` recipes on Windows hosts (OpenSSH's default shell is cmd.exe,
    /// so every command is wrapped as an encoded PowerShell command).
    PowerShell,
}

impl RemoteShell {
    fn for_recipe(recipe: &Path) -> Self {
        if recipe.extension().is_some_and(|e| e.eq_ignore_ascii_case("ps1")) {
            RemoteShell::PowerShell
        } else {
            RemoteShell::Posix
        }
    }

    fn recipe_name(self) -> &'static str {
        match self {
            RemoteShell::Posix => "recipe.sh",
            RemoteShell::PowerShell => "recipe.ps1",
        }
    }

    /// Work directory on the build host. macOS recipes run as a normal user
    /// (Homebrew refuses root), so their default is `rdcb` in the home.
    fn work_dir(self, configured: &str, recipe: &Path) -> String {
        let default = configured == default_remote_dir();
        let macos = is_macos_recipe(recipe);
        match self {
            RemoteShell::PowerShell if default => "C:/rdcb".into(),
            RemoteShell::Posix if default && macos => "rdcb".into(),
            _ => configured.trim_end_matches('/').to_owned(),
        }
    }

    /// True when `binary` is an executable for the build host, judged by its
    /// file header: PE for Windows, Mach-O for macOS recipes, ELF otherwise.
    fn can_run(self, binary: &Path, recipe: &Path) -> bool {
        let mut head = [0u8; 4];
        let ok = std::fs::File::open(binary)
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head))
            .is_ok();
        let pe = ok && head[..2] == *b"MZ";
        let elf = ok && head == *b"\x7fELF";
        let macho = ok
            && matches!(u32::from_be_bytes(head), 0xfeed_facf | 0xcffa_edfe | 0xcafe_babe);
        match self {
            RemoteShell::PowerShell => pe,
            RemoteShell::Posix if is_macos_recipe(recipe) => macho,
            RemoteShell::Posix => elf,
        }
    }

    fn quote(self, s: &str) -> String {
        match self {
            RemoteShell::Posix => sh_quote(s),
            RemoteShell::PowerShell => format!("'{}'", s.replace('\'', "''")),
        }
    }

    fn wrap(self, script: String) -> String {
        match self {
            RemoteShell::Posix => script,
            RemoteShell::PowerShell => {
                use base64::Engine as _;
                let utf16: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
                format!(
                    "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand {}",
                    base64::engine::general_purpose::STANDARD.encode(utf16)
                )
            }
        }
    }

    fn mkdir(self, dir: &str) -> String {
        let q = self.quote(dir);
        self.wrap(match self {
            RemoteShell::Posix => format!("mkdir -p {q} && chmod 700 {q}"),
            // The job directory holds the signing key: no inherited access
            // for other users (C:\ grants Authenticated Users by default).
            RemoteShell::PowerShell => format!(
                "New-Item -ItemType Directory -Force -Path {q} | Out-Null; \
                 icacls {q} /inheritance:r /grant:r '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-18:(OI)(CI)F' \
                 \"*$([Security.Principal.WindowsIdentity]::GetCurrent().User.Value):(OI)(CI)F\" | Out-Null"
            ),
        })
    }

    fn remove(self, path: &str) -> String {
        let q = self.quote(path);
        self.wrap(match self {
            RemoteShell::Posix => format!("rm -rf {q}"),
            RemoteShell::PowerShell => {
                format!("Remove-Item -Recurse -Force -ErrorAction SilentlyContinue {q}")
            }
        })
    }

    /// Scripts placed into the job directory: `runner` runs the recipe with
    /// `env` and always deletes the key, `start` launches the runner detached
    /// from the SSH session, `follow` prints `job.log` from a line number on
    /// until the runner ends.
    fn job_scripts(
        self,
        job: &str,
        env: &[(&str, String)],
        recipe: &str,
        key: &str,
        chmod: Option<&str>,
    ) -> Vec<(&'static str, String)> {
        match self {
            RemoteShell::Posix => {
                let vars: String = env
                    .iter()
                    .map(|(k, v)| format!("export {k}={}\n", sh_quote(v)))
                    .collect();
                let prep = chmod.map(|p| format!("chmod 755 {}\n", sh_quote(p))).unwrap_or_default();
                let j = sh_quote(job);
                vec![
                    ("runner.sh", format!(
                        "#!/bin/bash\n{prep}{vars}bash {r}\nrc=$?\nrm -f {k}\necho \"RDCB-EXIT $rc\"\n",
                        r = sh_quote(recipe), k = sh_quote(key))),
                    ("start.sh", format!(
                        "#!/bin/bash\nmkdir {j}/started.lock 2>/dev/null || exec bash {j}/follow.sh 0\n\
                         if command -v setsid >/dev/null; then detach=setsid; else detach=; fi\n\
                         $detach nohup bash {j}/runner.sh > {j}/job.log 2>&1 < /dev/null &\n\
                         echo $! > {j}/runner.pid\nexec bash {j}/follow.sh 0\n")),
                    ("follow.sh", format!(
                        "#!/bin/bash\nskip=${{1:-0}}\n\
                         for i in $(seq 120); do [ -s {j}/runner.pid ] && [ -f {j}/job.log ] && break; sleep 1; done\n\
                         pid=$(cat {j}/runner.pid)\n\
                         tail -n +$((skip + 1)) -f {j}/job.log &\n\
                         tp=$!\n\
                         while kill -0 \"$pid\" 2>/dev/null; do sleep 2; done\n\
                         sleep 2; kill \"$tp\" 2>/dev/null; wait \"$tp\" 2>/dev/null\n\
                         code=$(grep -a '^RDCB-EXIT ' {j}/job.log | tail -n 1 | cut -d' ' -f2)\n\
                         [ -n \"$code\" ] || {{ echo 'RDCB-EXIT 1'; exit 1; }}\nexit \"$code\"\n")),
                ]
            }
            RemoteShell::PowerShell => {
                let win = job.replace('/', "\\");
                let q = |s: &str| self.quote(s);
                let vars: String = env
                    .iter()
                    .map(|(k, v)| format!("$env:{k} = {}\r\n", q(v)))
                    .collect();
                vec![
                    ("runner.ps1", format!(
                        "{vars}$rc = 0\r\n\
                         try {{ & {r}; if ($LASTEXITCODE) {{ $rc = $LASTEXITCODE }} }}\r\n\
                         catch {{ Write-Output \"ERROR: $_\"; Write-Output $_.ScriptStackTrace; $rc = 1 }}\r\n\
                         finally {{ Remove-Item -Force -ErrorAction SilentlyContinue {k}; Write-Output \"RDCB-EXIT $rc\" }}\r\n",
                        r = q(recipe), k = q(key))),
                    ("start.ps1", format!(
                        "try {{ New-Item -ItemType Directory -Path '{win}\\started.lock' -ErrorAction Stop | Out-Null }}\r\n\
                         catch {{ & '{win}\\follow.ps1' -Skip 0; exit $LASTEXITCODE }}\r\n\
                         $cmd = 'cmd.exe /c powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{win}\\runner.ps1\" > \"{win}\\job.log\" 2>&1'\r\n\
                         $r = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{ CommandLine = $cmd; CurrentDirectory = '{win}' }}\r\n\
                         if ($r.ReturnValue -ne 0) {{ [Console]::Out.WriteLine('RDCB-EXIT 1'); exit 1 }}\r\n\
                         Set-Content -LiteralPath '{win}\\runner.pid' -Value $r.ProcessId\r\n\
                         & '{win}\\follow.ps1' -Skip 0\r\nexit $LASTEXITCODE\r\n")),
                    ("follow.ps1", FOLLOW_PS1.replace("{JOB}", &win)),
                ]
            }
        }
    }

    /// Command that starts the job (`skip` = None) or resumes following it.
    fn job_command(self, job: &str, skip: Option<usize>) -> String {
        match (self, skip) {
            (RemoteShell::Posix, None) => format!("bash {}", sh_quote(&format!("{job}/start.sh"))),
            (RemoteShell::Posix, Some(n)) => {
                format!("bash {} {n}", sh_quote(&format!("{job}/follow.sh")))
            }
            (RemoteShell::PowerShell, None) => {
                self.wrap(format!("& {}; exit $LASTEXITCODE", self.quote(&format!("{job}/start.ps1"))))
            }
            (RemoteShell::PowerShell, Some(n)) => self.wrap(format!(
                "& {} -Skip {n}; exit $LASTEXITCODE",
                self.quote(&format!("{job}/follow.ps1"))
            )),
        }
    }
}

/// Follows `job.log` of a detached Windows runner from line `Skip` on, raw
/// bytes, until `RDCB-EXIT` appears or the runner vanished.
const FOLLOW_PS1: &str = r#"param([int]$Skip = 0)
$job = '{JOB}'
$log = "$job\job.log"
$pidFile = "$job\runner.pid"
for ($i = 0; $i -lt 120 -and -not ((Test-Path $log) -and (Test-Path $pidFile)); $i++) { Start-Sleep 1 }
$out = [Console]::OpenStandardOutput()
$buf = New-Object byte[] 65536
$offset = [long]0
$tail = ''
$idle = 0
$skipped = $Skip -le 0
while ($true) {
  $got = $false
  if (Test-Path $log) {
    $fs = [IO.File]::Open($log, 'Open', 'Read', 'ReadWrite')
    try {
      if (-not $skipped) {
        $seen = 0
        while ($seen -lt $Skip -and ($n = $fs.Read($buf, 0, $buf.Length)) -gt 0) {
          for ($i = 0; $i -lt $n; $i++) {
            if ($buf[$i] -eq 10) { $seen++; if ($seen -eq $Skip) { $offset += $i + 1; break } }
          }
          if ($seen -lt $Skip) { $offset += $n }
        }
        $skipped = $seen -ge $Skip
        if (-not $skipped) { $offset = 0 }
      }
      if ($skipped) {
        [void]$fs.Seek($offset, 'Begin')
        while (($n = $fs.Read($buf, 0, $buf.Length)) -gt 0) {
          $out.Write($buf, 0, $n); $out.Flush(); $offset += $n; $got = $true
          $tail = $tail + [Text.Encoding]::Default.GetString($buf, 0, $n)
          if ($tail.Length -gt 4096) { $tail = $tail.Substring($tail.Length - 4096) }
        }
      }
    } finally { $fs.Close() }
  }
  if ($tail -match 'RDCB-EXIT (-?\d+)') { exit [int]$Matches[1] }
  if (-not $got) {
    $alive = (Test-Path $pidFile) -and [bool](Get-Process -Id ([int](Get-Content $pidFile)) -ErrorAction SilentlyContinue)
    if ($alive) { $idle = 0 } else { $idle++ }
    if ($idle -gt 5) { [Console]::Out.WriteLine('RDCB-EXIT 1'); exit 1 }
    Start-Sleep -Seconds 2
  }
}
"#;

/// Reconnect attempts while following a detached build, and their spacing.
const MAX_RECONNECTS: u32 = 30;
const RECONNECT_DELAY: std::time::Duration = std::time::Duration::from_secs(20);

/// File name of a path printed by the build host (either separator).
fn remote_file_name(path: &str) -> Option<&str> {
    path.trim()
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty() && *n != "." && *n != "..")
}

#[allow(clippy::too_many_arguments)]
fn run_ssh(
    req: &BuildRequest,
    profile_json: &str,
    dest: &str,
    port: Option<u16>,
    identity: &Option<PathBuf>,
    remote_dir: &str,
    on_event: &dyn Fn(BuildEvent),
) -> Result<(bool, Vec<PathBuf>)> {
    let shell = RemoteShell::for_recipe(&req.recipe);
    let work = shell.work_dir(remote_dir, &req.recipe);
    let job_id = format!("{:016x}", rand::random::<u64>());
    let remote_job = format!("{work}/jobs/{job_id}");
    let local_job = req.output_dir.join(format!(".job-{job_id}"));
    std::fs::create_dir_all(&local_job)?;
    let _cleanup = RemoveOnDrop(local_job.clone());
    std::fs::write(local_job.join("profile.json"), profile_json)?;
    std::fs::copy(&req.recipe, local_job.join(shell.recipe_name()))?;
    // Ship a local rdcb unless the user named one on the build host; only
    // when the binary is built for the build host's system.
    let rdcb_name = match shell {
        RemoteShell::PowerShell => "rdcb.exe",
        RemoteShell::Posix => "rdcb",
    };
    let upload_rdcb = req.rdcb_bin.is_none()
        && req.local_rdcb.as_ref().is_some_and(|p| p.is_file() && shell.can_run(p, &req.recipe));
    if upload_rdcb {
        let src = req.local_rdcb.as_ref().expect("checked");
        std::fs::copy(src, local_job.join(rdcb_name))?;
    }

    let key_path = format!("{remote_job}/builder.key");
    let mut env: Vec<(&str, String)> = vec![
        ("RDCB_PROFILE", format!("{remote_job}/profile.json")),
        ("RDCB_WORK", work.clone()),
        ("RDCB_OUT", format!("{remote_job}/out")),
    ];
    if req.signing_key.is_some() {
        env.push(("RDCB_KEYFILE", key_path.clone()));
    }
    if let Some(t) = &req.rustdesk_tag {
        env.push(("RDCB_TAG", t.clone()));
    }
    if !BUILDER_REPO.is_empty() {
        env.push(("RDCB_BUILDER_REPO", BUILDER_REPO.to_owned()));
    }
    let mut chmod = None;
    let uploaded_bin = format!("{remote_job}/{rdcb_name}");
    if let Some(b) = &req.rdcb_bin {
        env.push(("RDCB_BIN", b.clone()));
    } else if upload_rdcb {
        env.push(("RDCB_BIN", uploaded_bin.clone()));
        if shell == RemoteShell::Posix {
            chmod = Some(uploaded_bin.as_str());
        }
    }
    let recipe = format!("{remote_job}/{}", shell.recipe_name());
    let mut upload_names: Vec<String> = vec![
        "profile.json".into(),
        shell.recipe_name().into(),
        "builder.key".into(),
        rdcb_name.into(),
    ];
    for (name, content) in shell.job_scripts(&remote_job, &env, &recipe, &key_path, chmod) {
        std::fs::write(local_job.join(name), content)?;
        upload_names.push(name.into());
    }
    if let Some(k) = &req.signing_key {
        write_private_file(&local_job.join("builder.key"), k)?;
    }

    let mut mk = ssh_base("ssh", port, identity);
    mk.arg(dest).arg(shell.mkdir(&remote_job));
    run_checked(mk)?;

    let mut up = ssh_base("scp", port, identity);
    up.arg("-q");
    for f in &upload_names {
        let p = local_job.join(f);
        if p.exists() {
            up.arg(p);
        }
    }
    up.arg(format!("{dest}:{remote_job}/"));
    let uploaded = run_checked(up);
    // The local copy of the key is not needed any more.
    std::fs::remove_dir_all(&local_job).ok();
    if let Err(e) = uploaded {
        // A partial upload may already have placed the key there.
        let mut clean = ssh_base("ssh", port, identity);
        clean.arg(dest).arg(shell.remove(&remote_job));
        run_checked(clean).ok();
        return Err(e);
    }

    // Start detached, then follow the log; resume after dropped connections.
    // Starting is idempotent (started.lock), so it is repeated until the
    // first line arrived.
    let mut remote_artifacts = Vec::new();
    let mut seen = 0usize;
    let mut exit = None;
    let mut failures = 0u32;
    let mut attempt = 0u32;
    loop {
        let mut run = ssh_base("ssh", port, identity);
        run.args(["-o", "ServerAliveInterval=30", "-o", "ServerAliveCountMax=4"]);
        let resume = (seen > 0).then_some(seen);
        run.arg(dest).arg(shell.job_command(&remote_job, resume));
        let r = stream(run, on_event)?;
        seen += r.stdout_lines;
        remote_artifacts.extend(r.artifacts);
        if r.exit.is_some() {
            exit = r.exit;
            break;
        }
        // Only consecutive attempts without progress count against the limit.
        failures = if r.stdout_lines > 0 { 0 } else { failures + 1 };
        if failures > MAX_RECONNECTS {
            break;
        }
        attempt += 1;
        on_event(BuildEvent::Reconnecting { attempt });
        std::thread::sleep(RECONNECT_DELAY);
    }
    if exit.is_none() {
        // The job may still be running; keep it for a later look.
        return Err(Error::Build(format!(
            "lost the connection to the build host; the job may still run in {remote_job}"
        )));
    }
    let success = exit == Some(0);

    let mut local = Vec::new();
    for a in &remote_artifacts {
        let remote = a.to_string_lossy().replace('\\', "/");
        let name = remote_file_name(&remote)
            .ok_or_else(|| Error::Build(format!("bad artifact path {remote}")))?;
        let dst = req.output_dir.join(name);
        let mut down = ssh_base("scp", port, identity);
        down.arg("-q").arg(format!("{dest}:{remote}")).arg(&dst);
        run_checked(down)?;
        // scp keeps the remote mode; Windows reports odd modes derived from
        // its ACLs. Packages are not secret, so use a plain file mode.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o644))?;
        }
        local.push(dst);
    }
    // Packages are large; the cache in the work directory stays, the job goes.
    let mut clean = ssh_base("ssh", port, identity);
    clean.arg(dest).arg(shell.remove(&remote_job));
    run_checked(clean).ok();
    Ok((success, local))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_classification() {
        assert!(matches!(classify_line("RDCB-STEP cargo"), BuildEvent::Step { name } if name == "cargo"));
        assert!(matches!(classify_line("RDCB-ARTIFACT /x/a.deb"), BuildEvent::Artifact { path } if path == Path::new("/x/a.deb")));
        assert!(matches!(classify_line("hello"), BuildEvent::Log { .. }));
    }

    #[test]
    fn remote_shells() {
        let ps = RemoteShell::for_recipe(Path::new("b/build-exe.ps1"));
        assert_eq!(ps, RemoteShell::PowerShell);
        assert_eq!(RemoteShell::for_recipe(Path::new("x.sh")), RemoteShell::Posix);
        assert_eq!(ps.work_dir("/opt/rdcb", Path::new("x.ps1")), "C:/rdcb");
        assert_eq!(ps.work_dir("D:/build/", Path::new("x.ps1")), "D:/build");
        let mac = Path::new("builders/macos/build-dmg.sh");
        assert_eq!(RemoteShell::Posix.work_dir("/opt/rdcb", mac), "rdcb");
        assert_eq!(RemoteShell::Posix.work_dir("/opt/rdcb", Path::new("build-deb.sh")), "/opt/rdcb");
        assert_eq!(ps.quote("it's"), "'it''s'");
        let decode = |cmd: &str| {
            let b64 = cmd.rsplit(' ').next().unwrap();
            let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).unwrap();
            let utf16: Vec<u16> = raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&utf16).unwrap()
        };
        let env = [("RDCB_TAG", "1.5.3".to_string())];
        let files = ps.job_scripts("C:/rdcb/jobs/1", &env, "C:/rdcb/jobs/1/recipe.ps1", "C:/rdcb/jobs/1/builder.key", None);
        let runner = &files.iter().find(|(n, _)| *n == "runner.ps1").unwrap().1;
        assert!(runner.contains("$env:RDCB_TAG = '1.5.3'"), "{runner}");
        assert!(runner.contains("Remove-Item -Force -ErrorAction SilentlyContinue 'C:/rdcb/jobs/1/builder.key'"));
        assert!(runner.contains("RDCB-EXIT $rc"));
        let start = &files.iter().find(|(n, _)| *n == "start.ps1").unwrap().1;
        assert!(start.contains(r#"> "C:\rdcb\jobs\1\job.log" 2>&1"#), "{start}");
        let follow = &files.iter().find(|(n, _)| *n == "follow.ps1").unwrap().1;
        assert!(follow.contains(r"$job = 'C:\rdcb\jobs\1'"));
        assert_eq!(decode(&ps.job_command("C:/rdcb/jobs/1", None)), "& 'C:/rdcb/jobs/1/start.ps1'; exit $LASTEXITCODE");
        assert_eq!(decode(&ps.job_command("C:/rdcb/jobs/1", Some(42))), "& 'C:/rdcb/jobs/1/follow.ps1' -Skip 42; exit $LASTEXITCODE");
        let px = RemoteShell::Posix;
        let files = px.job_scripts("/opt/rdcb/jobs/1", &env, "/opt/rdcb/jobs/1/recipe.sh", "/opt/rdcb/jobs/1/builder.key", Some("/opt/rdcb/jobs/1/rdcb"));
        let runner = &files.iter().find(|(n, _)| *n == "runner.sh").unwrap().1;
        assert!(runner.contains("export RDCB_TAG='1.5.3'\n") && runner.contains("chmod 755 '/opt/rdcb/jobs/1/rdcb'"));
        assert_eq!(px.job_command("/opt/rdcb/jobs/1", Some(7)), "bash '/opt/rdcb/jobs/1/follow.sh' 7");
        assert_eq!(remote_file_name(r"C:/rdcb/jobs/1/out\testdesk_1.5.3_x86_64-install.exe"), Some("testdesk_1.5.3_x86_64-install.exe"));
        assert_eq!(remote_file_name("/opt/x/a.deb"), Some("a.deb"));
        assert_eq!(remote_file_name("/opt/x/"), None);
    }

    #[test]
    fn binary_detection() {
        let dir = std::env::temp_dir().join(format!("rdcb-bin-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let pe = dir.join("a.exe");
        std::fs::write(&pe, b"MZ\x90\x00rest").unwrap();
        let elf = dir.join("a");
        std::fs::write(&elf, b"\x7fELF\x02rest").unwrap();
        let macho = dir.join("m");
        std::fs::write(&macho, b"\xcf\xfa\xed\xferest").unwrap();
        let (ps1, deb, dmg) = (Path::new("x.ps1"), Path::new("build-deb.sh"), Path::new("build-dmg.sh"));
        assert!(RemoteShell::PowerShell.can_run(&pe, ps1));
        assert!(!RemoteShell::Posix.can_run(&pe, deb));
        assert!(RemoteShell::Posix.can_run(&elf, deb));
        assert!(!RemoteShell::Posix.can_run(&elf, dmg));
        assert!(RemoteShell::Posix.can_run(&macho, dmg));
        assert!(!RemoteShell::Posix.can_run(&macho, deb));
        assert!(!RemoteShell::PowerShell.can_run(&elf, ps1));
        assert!(!RemoteShell::Posix.can_run(&dir.join("missing"), deb));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("a'b"), r"'a'\''b'");
    }

    #[cfg(unix)]
    #[test]
    fn local_backend_runs_recipe() {
        let dir = std::env::temp_dir().join(format!("rdcb-build-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let recipe = dir.join("recipe.sh");
        std::fs::write(
            &recipe,
            "set -e\necho RDCB-STEP test\ntest -s \"$RDCB_KEYFILE\"\ngrep -q example \"$RDCB_PROFILE\"\necho data > \"$RDCB_OUT/a.deb\"\necho RDCB-ARTIFACT \"$RDCB_OUT/a.deb\"\n",
        )
        .unwrap();
        let req = BuildRequest {
            backend: Backend::Local,
            recipe,
            profile: ClientProfile { host: "rd.example.org".into(), ..Default::default() },
            signing_key: Some("secret".into()),
            rustdesk_tag: None,
            rdcb_bin: None,
            local_rdcb: None,
            output_dir: dir.join("out"),
        };
        let steps = std::sync::Mutex::new(Vec::new());
        let arts = run(&req, &|e| {
            if let BuildEvent::Step { name } = e {
                steps.lock().unwrap().push(name);
            }
        })
        .unwrap();
        assert_eq!(steps.into_inner().unwrap(), vec!["test".to_string()]);
        assert_eq!(arts, vec![dir.join("out/a.deb")]);
        // The key must not stay on disk after the build.
        assert!(!dir.join("out/.job/builder.key").exists());
        std::fs::remove_dir_all(dir).ok();
    }
}

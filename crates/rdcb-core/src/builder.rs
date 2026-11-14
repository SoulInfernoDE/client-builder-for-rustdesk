// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Build backends.
//!
//! A build runs a recipe script (e.g. `builders/linux/build-deb.sh`) with the
//! profile and optional signing key, either on this machine or on a remote
//! host via the system `ssh`/`scp`. The script reports progress with lines
//! `RDCB-STEP <name>` and results with `RDCB-ARTIFACT <path>`.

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

/// Runs `cmd`, forwards its merged output as events, returns artifact paths
/// (as reported by the recipe, i.e. on the build host).
fn stream(mut cmd: Command, on_event: &dyn Fn(BuildEvent)) -> Result<(bool, Vec<PathBuf>)> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (tx, rx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    for r in [
        Box::new(child.stdout.take().expect("piped")) as Box<dyn std::io::Read + Send>,
        Box::new(child.stderr.take().expect("piped")),
    ] {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(r).lines().map_while(|l| l.ok()) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        }));
    }
    drop(tx);
    let mut artifacts = Vec::new();
    for line in rx {
        let ev = classify_line(&line);
        if let BuildEvent::Artifact { path } = &ev {
            artifacts.push(path.clone());
        }
        on_event(ev);
    }
    for r in readers {
        r.join().ok();
    }
    Ok((child.wait()?.success(), artifacts))
}

/// Runs a build and returns the local artifact paths.
pub fn run(req: &BuildRequest, on_event: &dyn Fn(BuildEvent)) -> Result<Vec<PathBuf>> {
    req.profile.validate()?;
    if !req.recipe.is_file() {
        return Err(Error::Build(format!("recipe not found: {}", req.recipe.display())));
    }
    std::fs::create_dir_all(&req.output_dir)?;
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
    let profile = job.join("profile.json");
    std::fs::write(&profile, profile_json)?;
    let mut cmd = Command::new("bash");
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
    let r = stream(cmd, on_event);
    std::fs::remove_file(&key_path).ok();
    r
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

    fn work_dir(self, configured: &str) -> String {
        match self {
            RemoteShell::PowerShell if configured == default_remote_dir() => "C:/rdcb".into(),
            _ => configured.trim_end_matches('/').to_owned(),
        }
    }

    /// True when `binary` is an executable for this kind of build host,
    /// judged by its file header (PE for Windows; ELF or Mach-O otherwise).
    fn can_run(self, binary: &Path) -> bool {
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
            RemoteShell::Posix => elf || macho,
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
            RemoteShell::PowerShell => {
                format!("New-Item -ItemType Directory -Force -Path {q} | Out-Null")
            }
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

    /// Runs the recipe with `env`, then deletes the key file in any case.
    fn run_recipe(self, env: &[(&str, String)], recipe: &str, key: &str, chmod: Option<&str>) -> String {
        match self {
            RemoteShell::Posix => {
                let vars: Vec<String> =
                    env.iter().map(|(k, v)| format!("{k}={}", sh_quote(v))).collect();
                let prep = chmod.map(|p| format!("chmod 755 {} && ", sh_quote(p))).unwrap_or_default();
                format!(
                    "{prep}{} bash {}; rc=$?; rm -f {}; exit $rc",
                    vars.join(" "),
                    sh_quote(recipe),
                    sh_quote(key)
                )
            }
            RemoteShell::PowerShell => {
                let vars: String = env
                    .iter()
                    .map(|(k, v)| format!("$env:{k} = {}; ", self.quote(v)))
                    .collect();
                self.wrap(format!(
                    "$ErrorActionPreference = 'Stop'; {vars}$rc = 0; \
                     try {{ & {r}; if ($LASTEXITCODE) {{ $rc = $LASTEXITCODE }} }} \
                     catch {{ Write-Output $_; $rc = 1 }} \
                     finally {{ Remove-Item -Force -ErrorAction SilentlyContinue {k} }}; exit $rc",
                    r = self.quote(recipe),
                    k = self.quote(key),
                ))
            }
        }
    }
}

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
    let work = shell.work_dir(remote_dir);
    let job_id = format!("{:016x}", rand::random::<u64>());
    let remote_job = format!("{work}/jobs/{job_id}");
    let local_job = req.output_dir.join(format!(".job-{job_id}"));
    std::fs::create_dir_all(&local_job)?;
    std::fs::write(local_job.join("profile.json"), profile_json)?;
    std::fs::copy(&req.recipe, local_job.join(shell.recipe_name()))?;
    if let Some(k) = &req.signing_key {
        write_private_file(&local_job.join("builder.key"), k)?;
    }
    // Ship a local rdcb unless the user named one on the build host; only
    // when the binary is built for the build host's system.
    let rdcb_name = match shell {
        RemoteShell::PowerShell => "rdcb.exe",
        RemoteShell::Posix => "rdcb",
    };
    let upload_rdcb = req.rdcb_bin.is_none()
        && req.local_rdcb.as_ref().is_some_and(|p| p.is_file() && shell.can_run(p));
    if upload_rdcb {
        let src = req.local_rdcb.as_ref().expect("checked");
        std::fs::copy(src, local_job.join(rdcb_name))?;
    }

    let mut mk = ssh_base("ssh", port, identity);
    mk.arg(dest).arg(shell.mkdir(&remote_job));
    run_checked(mk)?;

    let mut up = ssh_base("scp", port, identity);
    up.arg("-q");
    for f in ["profile.json", shell.recipe_name(), "builder.key", rdcb_name] {
        let p = local_job.join(f);
        if p.exists() {
            up.arg(p);
        }
    }
    up.arg(format!("{dest}:{remote_job}/"));
    let uploaded = run_checked(up);
    // The local copy of the key is not needed any more.
    std::fs::remove_dir_all(&local_job).ok();
    uploaded?;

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
    let mut run = ssh_base("ssh", port, identity);
    run.arg(dest).arg(shell.run_recipe(&env, &recipe, &key_path, chmod));
    let (success, remote_artifacts) = stream(run, on_event)?;

    let mut local = Vec::new();
    for a in &remote_artifacts {
        let remote = a.to_string_lossy().replace('\\', "/");
        let name = remote_file_name(&remote)
            .ok_or_else(|| Error::Build(format!("bad artifact path {remote}")))?;
        let dst = req.output_dir.join(name);
        let mut down = ssh_base("scp", port, identity);
        down.arg("-q").arg(format!("{dest}:{remote}")).arg(&dst);
        run_checked(down)?;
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
        assert_eq!(ps.work_dir("/opt/rdcb"), "C:/rdcb");
        assert_eq!(ps.work_dir("D:/build/"), "D:/build/".trim_end_matches('/'));
        assert_eq!(ps.quote("it's"), "'it''s'");
        let cmd = ps.run_recipe(&[("RDCB_TAG", "1.5.3".into())], "C:/r.ps1", "C:/k", None);
        let b64 = cmd.rsplit(' ').next().unwrap();
        let raw = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).unwrap();
        let utf16: Vec<u16> = raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let script = String::from_utf16(&utf16).unwrap();
        assert!(script.contains("$env:RDCB_TAG = '1.5.3';"), "{script}");
        assert!(script.contains("Remove-Item -Force -ErrorAction SilentlyContinue 'C:/k'"));
        assert_eq!(remote_file_name(r"C:/rdcb/jobs/1/out\acme_1.5.3_x86_64-install.exe"), Some("acme_1.5.3_x86_64-install.exe"));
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
        assert!(RemoteShell::PowerShell.can_run(&pe));
        assert!(!RemoteShell::Posix.can_run(&pe));
        assert!(RemoteShell::Posix.can_run(&elf));
        assert!(!RemoteShell::PowerShell.can_run(&elf));
        assert!(!RemoteShell::Posix.can_run(&dir.join("missing")));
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

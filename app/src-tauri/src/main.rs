// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
// Desktop app of Client Builder for RustDesk-based Apps. All logic lives in
// rdcb-core; this file only exposes it as Tauri commands.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use rdcb_core::builder::{self, Backend, BuildRequest};
use rdcb_core::discovery::{self, Ipv4Net, ScanOptions};
use rdcb_core::i18n;
use rdcb_core::probe::{self, KeyProbe, ServerReport};
use rdcb_core::signing::{self, BuilderKey};
use rdcb_core::{config_string, ClientProfile};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

/// Errors cross the IPC boundary as a stable code plus technical detail;
/// the UI translates the code via the locale catalog.
#[derive(Debug, Serialize)]
struct CmdError {
    code: String,
    detail: String,
}

impl From<rdcb_core::Error> for CmdError {
    fn from(e: rdcb_core::Error) -> Self {
        CmdError { code: e.code().into(), detail: e.to_string() }
    }
}

impl From<std::io::Error> for CmdError {
    fn from(e: std::io::Error) -> Self {
        rdcb_core::Error::from(e).into()
    }
}

type CmdResult<T> = Result<T, CmdError>;

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> CmdResult<T> + Send + 'static,
) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| CmdError { code: "internal".into(), detail: e.to_string() })?
}

#[derive(Serialize)]
struct LocaleInfo {
    locale: String,
    available: Vec<String>,
}

#[tauri::command]
fn locale_info() -> LocaleInfo {
    LocaleInfo {
        locale: i18n::env_locale().into(),
        available: i18n::CATALOGS.iter().map(|(l, _)| l.to_string()).collect(),
    }
}

/// English catalog merged with the requested one (English is the fallback).
#[tauri::command]
fn catalog(locale: String) -> CmdResult<HashMap<String, String>> {
    let parse = |l: &str| -> CmdResult<HashMap<String, String>> {
        let json = i18n::CATALOGS
            .iter()
            .find(|(c, _)| *c == l)
            .map(|(_, j)| *j)
            .unwrap_or("{}");
        Ok(serde_json::from_str(json).map_err(rdcb_core::Error::from)?)
    };
    let mut m = parse("en")?;
    m.extend(parse(i18n::negotiate(&locale))?);
    Ok(m)
}

#[tauri::command]
fn local_networks() -> CmdResult<Vec<String>> {
    Ok(discovery::local_networks()?.iter().map(|n| n.to_string()).collect())
}

#[tauri::command]
async fn discover(app: AppHandle, networks: Vec<String>) -> CmdResult<Vec<ServerReport>> {
    blocking(move || {
        let opts = ScanOptions {
            networks: networks
                .iter()
                .filter(|n| !n.trim().is_empty())
                .map(|n| Ipv4Net::parse(n))
                .collect::<Result<_, _>>()?,
            ..Default::default()
        };
        Ok(discovery::scan(&opts, move |ev| {
            app.emit("scan-event", ev).ok();
        })?)
    })
    .await
}

#[tauri::command]
async fn probe_server(host: String, key: Option<String>) -> CmdResult<ServerReport> {
    blocking(move || {
        Ok(probe::full_report(
            &host,
            KeyProbe { check_required: true, key: key.as_deref() },
            Duration::from_secs(3),
        ))
    })
    .await
}

#[derive(Serialize)]
struct ConfigStringOut {
    config: String,
    exe_name: String,
}

#[tauri::command]
fn make_config_string(profile: ClientProfile) -> CmdResult<ConfigStringOut> {
    Ok(ConfigStringOut {
        config: config_string::encode(&profile)?,
        exe_name: config_string::windows_exe_name(&profile.app_name, &profile)?,
    })
}

#[derive(Serialize)]
struct KeyPair {
    secret: String,
    public: String,
}

#[tauri::command]
fn generate_key() -> KeyPair {
    let k = BuilderKey::generate();
    KeyPair { secret: k.secret_base64(), public: k.public_base64() }
}

#[tauri::command]
fn public_key_of(secret: String) -> CmdResult<String> {
    Ok(BuilderKey::from_base64(&secret)?.public_base64())
}

#[tauri::command]
fn make_custom_txt(profile: ClientProfile, secret: String) -> CmdResult<String> {
    Ok(signing::sign_custom_txt(&profile, &BuilderKey::from_base64(&secret)?)?)
}

#[tauri::command]
fn read_text_file(path: PathBuf) -> CmdResult<String> {
    Ok(std::fs::read_to_string(path)?)
}

#[tauri::command]
fn write_text_file(path: PathBuf, content: String) -> CmdResult<()> {
    Ok(std::fs::write(path, content)?)
}

/// Writes a file only the owner can read (the private signing key).
#[tauri::command]
fn write_secret_file(path: PathBuf, content: String) -> CmdResult<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        // An existing file keeps its mode on open; tighten it explicitly.
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(content.as_bytes())?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        Ok(std::fs::write(path, content)?)
    }
}

#[derive(Deserialize)]
struct BuildArgs {
    profile: ClientProfile,
    secret: Option<String>,
    backend: Backend,
    tag: Option<String>,
    rdcb_bin: Option<String>,
    output_dir: PathBuf,
    recipe: Option<PathBuf>,
    #[serde(default)]
    target: Option<String>,
}

fn default_recipe(app: &AppHandle, target: &str) -> PathBuf {
    let rel = builder::recipe_for_target(target).unwrap_or("builders/linux/build-deb.sh");
    if let Ok(dir) = app.path().resource_dir() {
        let p = dir.join(rel);
        if p.is_file() {
            return p;
        }
    }
    // Development: the repository checkout.
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

/// The rdcb CLI shipped with the app (Tauri `externalBin`), installed next
/// to the app executable.
fn sidecar_rdcb() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let name = if cfg!(windows) { "rdcb.exe" } else { "rdcb" };
    Some(dir.join(name)).filter(|p| p.is_file())
}

#[tauri::command]
async fn run_build(app: AppHandle, args: BuildArgs) -> CmdResult<Vec<PathBuf>> {
    let target = args.target.clone().unwrap_or_else(|| "linux".into());
    let recipe = args.recipe.clone().unwrap_or_else(|| default_recipe(&app, &target));
    blocking(move || {
        let req = BuildRequest {
            backend: args.backend,
            recipe,
            profile: args.profile,
            signing_key: args.secret.filter(|s| !s.trim().is_empty()),
            rustdesk_tag: args.tag.filter(|s| !s.trim().is_empty()),
            rdcb_bin: args.rdcb_bin.filter(|s| !s.trim().is_empty()),
            local_rdcb: sidecar_rdcb(),
            output_dir: args.output_dir,
        };
        Ok(builder::run(&req, &|ev| {
            app.emit("build-event", ev).ok();
        })?)
    })
    .await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            locale_info,
            catalog,
            local_networks,
            discover,
            probe_server,
            make_config_string,
            generate_key,
            public_key_of,
            make_custom_txt,
            read_text_file,
            write_text_file,
            write_secret_file,
            run_build,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the application");
}

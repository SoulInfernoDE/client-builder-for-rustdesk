// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! The client profile: everything a user configures for one custom client.

use std::collections::BTreeMap;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Default ports of a RustDesk OSS server.
pub const DEFAULT_RENDEZVOUS_PORT: u16 = 21116;
pub const DEFAULT_RELAY_PORT: u16 = 21117;
pub const DEFAULT_API_PORT: u16 = 21114;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct ClientProfile {
    /// Application name shown in the client (`app-name` in custom.txt).
    pub app_name: String,
    /// Rendezvous server (hbbs), `host` or `host:port`.
    pub host: String,
    /// Public key of the server (content of `id_ed25519.pub`).
    pub key: String,
    /// API server URL (Server Pro / compatible API), optional.
    pub api: String,
    /// Relay server (hbbr), optional; derived from `host` when empty.
    pub relay: String,
    /// Settings the user may change later (`default-settings`).
    pub default_settings: BTreeMap<String, String>,
    /// Settings enforced by the client (`override-settings`).
    pub override_settings: BTreeMap<String, String>,
    /// Further keys that RustDesk treats as hard/built-in settings.
    pub hard_settings: BTreeMap<String, String>,
    /// Company shown as maintainer and added to the copyright notice.
    /// The upstream copyright notice is kept (AGPL section 7).
    pub company: String,
    /// Homepage of the custom client (package metadata).
    pub homepage: String,
    /// Where users get the source of the built client (AGPL sections 6, 13);
    /// shown in the about dialog.
    pub source_url: String,
    /// Application ID: Android application ID and macOS bundle ID; derived
    /// from the app name when empty. Accepts the former key `android-id`.
    #[serde(alias = "android-id")]
    pub app_id: String,
}

impl ClientProfile {
    /// Checks the fields that every output format needs.
    pub fn validate(&self) -> Result<()> {
        validate_app_name(self.app_name.trim())?;
        if !self.app_id.trim().is_empty() {
            validate_app_id(self.app_id.trim())?;
        }
        validate_text("company", self.company.trim())?;
        validate_url("homepage", self.homepage.trim())?;
        validate_url("source-url", self.source_url.trim())?;
        if self.host.trim().is_empty() {
            return Err(Error::InvalidProfile("host is empty".into()));
        }
        if self.host.contains(char::is_whitespace) {
            return Err(Error::InvalidProfile("host contains whitespace".into()));
        }
        if !self.key.is_empty() {
            validate_server_key(&self.key)?;
        }
        if !self.api.is_empty()
            && !(self.api.starts_with("http://") || self.api.starts_with("https://"))
        {
            return Err(Error::InvalidProfile(
                "api must start with http:// or https://".into(),
            ));
        }
        Ok(())
    }

    /// True when the client gets its own name (full rebranding).
    pub fn is_rebranded(&self) -> bool {
        let n = self.app_name.trim();
        !n.is_empty() && n != "RustDesk"
    }

    /// Package, binary and service name. Upstream derives these at runtime
    /// from the lower-cased app name, so they must match it exactly.
    pub fn package_name(&self) -> String {
        if self.is_rebranded() {
            self.app_name.trim().to_lowercase()
        } else {
            "rustdesk".into()
        }
    }

    /// Application ID (Android, macOS): the configured one, otherwise derived from the
    /// package name (`com.<name>.client`, invalid characters replaced).
    pub fn effective_app_id(&self) -> String {
        if !self.app_id.trim().is_empty() {
            return self.app_id.trim().to_owned();
        }
        let mut seg: String = self
            .package_name()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if !seg.starts_with(|c: char| c.is_ascii_alphabetic()) {
            seg.insert(0, 'a');
        }
        format!("com.{seg}.client")
    }

    /// Host without port, as used for the compiled-in rendezvous server list.
    pub fn host_without_port(&self) -> &str {
        split_host_port(self.host.trim()).0
    }
}

/// RustDesk uses the lower-cased app name for the package, the binary, the
/// systemd unit and the URL scheme, so only characters valid in all of them
/// are allowed (Debian package names: letters, digits, `+`, `-`, `.`).
pub fn validate_app_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Ok(());
    }
    let ok = name.len() >= 2
        && name.len() <= 40
        && name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '+'));
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidProfile(format!(
            "app name {name:?}: use 2-40 letters, digits, '-', '.', '+', starting with a letter or digit"
        )))
    }
}

/// Characters that free-text fields must not contain: they end up in shell,
/// cmd.exe, PowerShell, sed, RTF, TOML, Dart and MSI strings.
const FORBIDDEN_TEXT: &[char] = &['"', '\\', '`', '$', '%', '&', '|', '<', '>', '^', ';'];

/// Company and similar free text: printable, single line, no quoting
/// characters (see `FORBIDDEN_TEXT`), at most 100 characters.
pub fn validate_text(field: &str, v: &str) -> Result<()> {
    if v.chars().count() > 100
        || v.chars().any(|c| c.is_control() || FORBIDDEN_TEXT.contains(&c))
    {
        return Err(Error::InvalidProfile(format!(
            "{field}: at most 100 characters, no line breaks and none of {}",
            FORBIDDEN_TEXT.iter().collect::<String>()
        )));
    }
    Ok(())
}

/// Optional http(s) URL without whitespace or quoting characters.
pub fn validate_url(field: &str, v: &str) -> Result<()> {
    if v.is_empty() {
        return Ok(());
    }
    let ok = (v.starts_with("https://") || v.starts_with("http://"))
        && v.len() <= 300
        && !v.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '"' | '\\' | '`' | '<' | '>' | '|' | '^')
        });
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidProfile(format!("{field}: expected an http(s) URL without spaces or quotes")))
    }
}

/// Application ID (Android/macOS): at least two dot-separated segments, each starting
/// with a letter and containing letters, digits or `_`.
pub fn validate_app_id(id: &str) -> Result<()> {
    let segs: Vec<&str> = id.split('.').collect();
    let ok = segs.len() >= 2
        && segs.iter().all(|s| {
            s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
    if ok {
        Ok(())
    } else {
        Err(Error::InvalidProfile(format!("app id {id:?}: use e.g. com.example.desk")))
    }
}

/// Validates a RustDesk server public key (base64 of 32 bytes).
pub fn validate_server_key(key: &str) -> Result<[u8; 32]> {
    let raw = STANDARD
        .decode(key.trim())
        .map_err(|e| Error::InvalidKey(e.to_string()))?;
    raw.as_slice()
        .try_into()
        .map_err(|_| Error::InvalidKey(format!("expected 32 bytes, got {}", raw.len())))
}

/// Splits `host[:port]`, honouring bracketed IPv6 literals.
pub fn split_host_port(s: &str) -> (&str, Option<u16>) {
    if let Some(rest) = s.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            let host = &rest[..end];
            let port = rest[end + 1..].strip_prefix(':').and_then(|p| p.parse().ok());
            return (host, port);
        }
    }
    match s.rsplit_once(':') {
        // A bare IPv6 address has several colons and no port.
        Some((h, p)) if !h.contains(':') => match p.parse() {
            Ok(port) => (h, Some(port)),
            Err(_) => (s, None),
        },
        _ => (s, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split() {
        assert_eq!(split_host_port("a.b"), ("a.b", None));
        assert_eq!(split_host_port("a.b:21116"), ("a.b", Some(21116)));
        assert_eq!(split_host_port("[::1]:5"), ("::1", Some(5)));
        assert_eq!(split_host_port("fe80::1"), ("fe80::1", None));
    }

    #[test]
    fn key_validation() {
        assert!(validate_server_key("OeVuKk5nlHiXp+APNn0Y3pC1Iwpwn44JGqrQCsWqmBw=").is_ok());
        assert!(validate_server_key("abc").is_err());
    }

    #[test]
    fn app_names() {
        assert!(validate_app_name("AcmeDesk").is_ok());
        assert!(validate_app_name("acme-desk.2").is_ok());
        assert!(validate_app_name("").is_ok());
        assert!(validate_app_name("Acme Desk").is_err());
        assert!(validate_app_name("-x").is_err());
        assert!(validate_app_name("a_b").is_err());
        let p = ClientProfile { app_name: "AcmeDesk".into(), ..Default::default() };
        assert_eq!(p.package_name(), "acmedesk");
        assert_eq!(ClientProfile::default().package_name(), "rustdesk");
        assert_eq!(p.effective_app_id(), "com.acmedesk.client");
        let q = ClientProfile { app_name: "9-Desk".into(), ..Default::default() };
        assert_eq!(q.effective_app_id(), "com.a9_desk.client");
        assert!(validate_app_id("com.example.desk").is_ok());
        assert!(validate_app_id("com.1x").is_err());
        assert!(validate_app_id("single").is_err());
        assert!(validate_text("company", "Müller GmbH & Co").is_err());
        assert!(validate_text("company", "Müller GmbH (Ost)").is_ok());
        assert!(validate_text("company", "a\nb").is_err());
        assert!(validate_url("homepage", "https://x.example/?a=1&b=2").is_ok());
        assert!(validate_url("homepage", "ftp://x").is_err());
        assert!(validate_url("homepage", "https://x y").is_err());
    }

    #[test]
    fn profile_validation() {
        let mut p = ClientProfile::default();
        assert!(p.validate().is_err());
        p.host = "rd.example.org".into();
        assert!(p.validate().is_ok());
        p.api = "ftp://x".into();
        assert!(p.validate().is_err());
    }
}

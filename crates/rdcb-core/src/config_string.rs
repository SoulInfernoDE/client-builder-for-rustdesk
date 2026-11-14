// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Zero-build output: the RustDesk "config string".
//!
//! Upstream (`src/custom_server.rs`) accepts the reversed URL-safe base64 of
//! an unsigned JSON object `{host,key,api,relay}`. It works with official
//! binaries, e.g. `rustdesk --config <string>` or as part of a Windows
//! executable name `<name>-licensed-<string>.exe`.

use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine as _,
};
use serde::{Deserialize, Serialize};

use crate::{ClientProfile, Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomServer {
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub api: String,
    #[serde(default)]
    pub relay: String,
}

impl From<&ClientProfile> for CustomServer {
    fn from(p: &ClientProfile) -> Self {
        CustomServer {
            host: p.host.trim().to_owned(),
            key: p.key.trim().to_owned(),
            api: p.api.trim().to_owned(),
            relay: p.relay.trim().to_owned(),
        }
    }
}

/// Encodes the config string for a profile.
pub fn encode(profile: &ClientProfile) -> Result<String> {
    profile.validate()?;
    let json = serde_json::to_vec(&CustomServer::from(profile))?;
    Ok(URL_SAFE_NO_PAD.encode(json).chars().rev().collect())
}

/// Decodes an unsigned config string (signed ones cannot be produced by us).
pub fn decode(s: &str) -> Result<CustomServer> {
    let tmp: String = s.trim().chars().rev().collect();
    let data = URL_SAFE_NO_PAD
        .decode(&tmp)
        .or_else(|_| URL_SAFE.decode(&tmp))
        .map_err(|e| Error::Protocol(e.to_string()))?;
    Ok(serde_json::from_slice(&data)?)
}

/// Windows executable name that makes an official RustDesk build pick up the
/// configuration on first start.
pub fn windows_exe_name(app_name: &str, profile: &ClientProfile) -> Result<String> {
    let base = if app_name.trim().is_empty() {
        "rustdesk"
    } else {
        app_name.trim()
    };
    Ok(format!("{}-licensed-{}.exe", sanitize_file_stem(base), encode(profile)?))
}

fn sanitize_file_stem(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = ClientProfile {
            host: "rd.example.org:21116".into(),
            key: "OeVuKk5nlHiXp+APNn0Y3pC1Iwpwn44JGqrQCsWqmBw=".into(),
            api: "https://rd.example.org".into(),
            ..Default::default()
        };
        let s = encode(&p).unwrap();
        // The string must be safe in file names.
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        let d = decode(&s).unwrap();
        assert_eq!(d.host, p.host);
        assert_eq!(d.key, p.key);
        assert_eq!(d.api, p.api);
    }

    #[test]
    fn exe_name() {
        let p = ClientProfile { host: "h".into(), ..Default::default() };
        let n = windows_exe_name("My Desk", &p).unwrap();
        assert!(n.starts_with("My_Desk-licensed-"));
        assert!(n.ends_with(".exe"));
    }
}

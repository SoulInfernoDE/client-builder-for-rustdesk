// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Signing of `custom.txt`.
//!
//! RustDesk reads `custom.txt` next to the executable (macOS: `../Resources`)
//! as base64(STANDARD) of a libsodium "combined" signature, i.e. the 64-byte
//! Ed25519 signature followed by the JSON message. Official binaries only
//! accept data signed by the RustDesk company key, so a free builder compiles
//! from source and replaces that verification key with the builder's own key
//! (see `patch`). Libsodium's Ed25519 is plain RFC 8032 Ed25519, so
//! `ed25519-dalek` produces compatible signatures.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use ed25519_dalek::{Signer, SigningKey, Verifier, VerifyingKey, SIGNATURE_LENGTH};
use serde_json::{Map, Value};

use crate::{ClientProfile, Error, Result};

/// Verification key hard-coded in upstream `read_custom_client`.
pub const UPSTREAM_CUSTOM_CLIENT_KEY: &str = "5Qbwsde3unUcJBtrx9ZkvUmwFNoExHzpryHuPUdqlWM=";

/// A builder signing key pair, stored as base64 of the 32-byte seed.
pub struct BuilderKey {
    signing: SigningKey,
}

impl BuilderKey {
    pub fn generate() -> Self {
        BuilderKey {
            signing: SigningKey::generate(&mut rand::rngs::OsRng),
        }
    }

    /// Accepts the 32-byte seed or a 64-byte libsodium secret key (seed || pk).
    pub fn from_base64(s: &str) -> Result<Self> {
        let raw = STANDARD
            .decode(s.trim())
            .map_err(|e| Error::InvalidSigningKey(e.to_string()))?;
        let seed: [u8; 32] = match raw.len() {
            32 | 64 => raw[..32].try_into().expect("length checked"),
            n => return Err(Error::InvalidSigningKey(format!("unexpected length {n}"))),
        };
        let key = BuilderKey {
            signing: SigningKey::from_bytes(&seed),
        };
        if raw.len() == 64 && raw[32..] != key.signing.verifying_key().to_bytes() {
            return Err(Error::InvalidSigningKey("public half does not match".into()));
        }
        Ok(key)
    }

    pub fn secret_base64(&self) -> String {
        STANDARD.encode(self.signing.to_bytes())
    }

    pub fn public_base64(&self) -> String {
        STANDARD.encode(self.signing.verifying_key().to_bytes())
    }

    /// libsodium `crypto_sign` combined mode: signature || message.
    pub fn sign_combined(&self, msg: &[u8]) -> Vec<u8> {
        let sig = self.signing.sign(msg);
        let mut out = Vec::with_capacity(SIGNATURE_LENGTH + msg.len());
        out.extend_from_slice(&sig.to_bytes());
        out.extend_from_slice(msg);
        out
    }
}

/// libsodium `crypto_sign_open` equivalent; returns the message.
pub fn verify_combined(data: &[u8], public_base64: &str) -> Result<Vec<u8>> {
    let pk = crate::profile::validate_server_key(public_base64)?;
    let vk = VerifyingKey::from_bytes(&pk).map_err(|e| Error::InvalidKey(e.to_string()))?;
    if data.len() < SIGNATURE_LENGTH {
        return Err(Error::Protocol("signed data too short".into()));
    }
    let sig = ed25519_dalek::Signature::from_bytes(
        data[..SIGNATURE_LENGTH].try_into().expect("length checked"),
    );
    let msg = &data[SIGNATURE_LENGTH..];
    vk.verify(msg, &sig)
        .map_err(|e| Error::Protocol(format!("signature: {e}")))?;
    Ok(msg.to_vec())
}

/// Builds the JSON that RustDesk expects inside `custom.txt`.
///
/// The server fields are placed into `override-settings` using RustDesk's
/// own option names, so the client is locked to the configured server.
pub fn custom_client_json(profile: &ClientProfile) -> Result<Value> {
    profile.validate()?;
    let mut root = Map::new();
    if !profile.app_name.trim().is_empty() {
        root.insert("app-name".into(), Value::String(profile.app_name.trim().into()));
    }

    let mut overrides: Map<String, Value> = profile
        .override_settings
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    // A custom client must not offer updates to the official RustDesk build.
    // Upstream already skips update checks for custom app names; enforcing
    // the options also hides the switches in the settings.
    if profile.is_rebranded() {
        for k in ["enable-check-update", "allow-auto-update"] {
            overrides.entry(k).or_insert_with(|| Value::String("N".into()));
        }
    }
    let server_opts = [
        ("custom-rendezvous-server", profile.host.trim()),
        ("key", profile.key.trim()),
        ("api-server", profile.api.trim()),
        ("relay-server", profile.relay.trim()),
    ];
    for (k, v) in server_opts {
        if !v.is_empty() {
            overrides.insert(k.into(), Value::String(v.into()));
        }
    }
    if !overrides.is_empty() {
        root.insert("override-settings".into(), Value::Object(overrides));
    }

    if !profile.default_settings.is_empty() {
        root.insert(
            "default-settings".into(),
            Value::Object(
                profile
                    .default_settings
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect(),
            ),
        );
    }
    for (k, v) in &profile.hard_settings {
        if matches!(k.as_str(), "app-name" | "default-settings" | "override-settings") {
            return Err(Error::InvalidProfile(format!("reserved hard setting key {k}")));
        }
        root.insert(k.clone(), Value::String(v.clone()));
    }
    Ok(Value::Object(root))
}

/// Produces the content of `custom.txt` for a profile.
pub fn sign_custom_txt(profile: &ClientProfile, key: &BuilderKey) -> Result<String> {
    let json = serde_json::to_vec(&custom_client_json(profile)?)?;
    Ok(STANDARD.encode(key.sign_combined(&json)))
}

/// Verifies a `custom.txt` and returns its JSON.
pub fn open_custom_txt(content: &str, public_base64: &str) -> Result<Value> {
    let data = STANDARD
        .decode(content.trim())
        .map_err(|e| Error::Protocol(e.to_string()))?;
    Ok(serde_json::from_slice(&verify_combined(&data, public_base64)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> ClientProfile {
        let mut p = ClientProfile {
            app_name: "AcmeDesk".into(),
            host: "rd.example.org".into(),
            key: "OeVuKk5nlHiXp+APNn0Y3pC1Iwpwn44JGqrQCsWqmBw=".into(),
            ..Default::default()
        };
        p.default_settings.insert("theme".into(), "dark".into());
        p.hard_settings.insert("conn-type".into(), "incoming".into());
        p
    }

    #[test]
    fn sign_and_open() {
        let k = BuilderKey::generate();
        let txt = sign_custom_txt(&profile(), &k).unwrap();
        let v = open_custom_txt(&txt, &k.public_base64()).unwrap();
        assert_eq!(v["app-name"], "AcmeDesk");
        assert_eq!(v["override-settings"]["custom-rendezvous-server"], "rd.example.org");
        assert_eq!(v["default-settings"]["theme"], "dark");
        assert_eq!(v["conn-type"], "incoming");
        // A different key must not verify.
        assert!(open_custom_txt(&txt, &BuilderKey::generate().public_base64()).is_err());
    }

    #[test]
    fn key_roundtrip() {
        let k = BuilderKey::generate();
        let k2 = BuilderKey::from_base64(&k.secret_base64()).unwrap();
        assert_eq!(k.public_base64(), k2.public_base64());
    }

    #[test]
    fn rfc8032_vector() {
        // RFC 8032, test 1 (empty message).
        fn hex(s: &str) -> Vec<u8> {
            (0..s.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
                .collect()
        }
        let seed = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
        let k = BuilderKey::from_base64(&STANDARD.encode(seed)).unwrap();
        assert_eq!(
            k.public_base64(),
            STANDARD.encode(hex(
                "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
            ))
        );
        let s = k.sign_combined(b"");
        assert_eq!(
            s,
            hex("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")
        );
    }
}

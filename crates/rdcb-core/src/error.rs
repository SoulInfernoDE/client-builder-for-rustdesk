// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
use std::io;

/// Errors of the core library. `code()` returns a stable identifier that the
/// frontends map to a translated message.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid public key: {0}")]
    InvalidKey(String),
    #[error("invalid signing key: {0}")]
    InvalidSigningKey(String),
    #[error("invalid profile: {0}")]
    InvalidProfile(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("source tree does not look like RustDesk: {0}")]
    SourceTree(String),
    #[error("patch anchor not found in {file}: {anchor}")]
    PatchAnchor { file: String, anchor: String },
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("build failed: {0}")]
    Build(String),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Io(_) => "io",
            Error::InvalidKey(_) => "invalid_key",
            Error::InvalidSigningKey(_) => "invalid_signing_key",
            Error::InvalidProfile(_) => "invalid_profile",
            Error::Protocol(_) => "protocol",
            Error::SourceTree(_) => "source_tree",
            Error::PatchAnchor { .. } => "patch_anchor",
            Error::Json(_) => "json",
            Error::Build(_) => "build",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

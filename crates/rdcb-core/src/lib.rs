// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Core library of Client Builder for RustDesk-based Apps.
//!
//! The crate is UI-agnostic: the CLI and the Tauri app both call into it.
//! All user-facing text lives in the frontends' locale catalogs; errors here
//! carry stable codes (`Error::code`) that frontends translate.

pub mod brand;
pub mod builder;
pub mod config_string;
pub mod discovery;
pub mod error;
pub mod i18n;
pub mod patch;
pub mod probe;
pub mod profile;
pub mod signing;
mod wire;

pub use error::{Error, Result};
pub use profile::ClientProfile;

// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Locale catalogs shared by the CLI and the app. English is the base and
//! the fallback for missing keys or unknown locales.

use std::collections::HashMap;
use std::sync::OnceLock;

const EN: &str = include_str!("../../../locales/en.json");
const DE: &str = include_str!("../../../locales/de.json");

/// Available catalogs as (locale, JSON).
pub const CATALOGS: &[(&str, &str)] = &[("en", EN), ("de", DE)];

fn parse(json: &str) -> HashMap<String, String> {
    serde_json::from_str(json).expect("locale catalog is valid JSON")
}

fn catalogs() -> &'static HashMap<&'static str, HashMap<String, String>> {
    static C: OnceLock<HashMap<&'static str, HashMap<String, String>>> = OnceLock::new();
    C.get_or_init(|| CATALOGS.iter().map(|(l, j)| (*l, parse(j))).collect())
}

/// Picks a supported locale from strings such as `de_DE.UTF-8` or `de-AT`.
pub fn negotiate(requested: &str) -> &'static str {
    let lang = requested
        .split(['_', '-', '.', '@'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    CATALOGS
        .iter()
        .map(|(l, _)| *l)
        .find(|l| *l == lang)
        .unwrap_or("en")
}

/// Locale from the environment (LC_ALL, LC_MESSAGES, LANG).
pub fn env_locale() -> &'static str {
    for var in ["RDCB_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(v) = std::env::var(var) {
            if !v.is_empty() {
                return negotiate(&v);
            }
        }
    }
    "en"
}

/// Translator bound to one locale.
#[derive(Clone, Copy)]
pub struct Tr {
    locale: &'static str,
}

impl Tr {
    pub fn new(locale: &str) -> Self {
        Tr { locale: negotiate(locale) }
    }

    pub fn from_env() -> Self {
        Tr { locale: env_locale() }
    }

    pub fn locale(&self) -> &'static str {
        self.locale
    }

    /// Looks up `key`; falls back to English, then to the key itself.
    pub fn t(&self, key: &str) -> String {
        let c = catalogs();
        c.get(self.locale)
            .and_then(|m| m.get(key))
            .or_else(|| c.get("en").and_then(|m| m.get(key)))
            .cloned()
            .unwrap_or_else(|| key.to_owned())
    }

    /// Like `t`, replacing `{name}` placeholders.
    pub fn f(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut s = self.t(key);
        for (k, v) in args {
            s = s.replace(&format!("{{{k}}}"), v);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation() {
        assert_eq!(negotiate("de_DE.UTF-8"), "de");
        assert_eq!(negotiate("fr-FR"), "en");
    }

    #[test]
    fn catalogs_have_same_keys() {
        let c = catalogs();
        let en = &c["en"];
        for (l, m) in c {
            for k in m.keys() {
                assert!(en.contains_key(k), "{l} has key {k} missing in en");
            }
            for k in en.keys() {
                assert!(m.contains_key(k), "{l} misses key {k}");
            }
        }
    }

    /// Every key referenced by the app UI must exist in the base catalog.
    #[test]
    fn ui_keys_exist() {
        let en = &catalogs()["en"];
        let html = include_str!("../../../app/ui/index.html");
        let js = include_str!("../../../app/ui/app.js");
        let mut keys = Vec::new();
        for (src, pat) in [(html, "data-i18n=\""), (js, "t(\"")] {
            for (i, _) in src.match_indices(pat) {
                // Skip e.g. createElement("tr") or split("\n").
                let before = src[..i].chars().last().unwrap_or(' ');
                if before.is_alphanumeric() || before == '_' || before == '.' {
                    continue;
                }
                let part = &src[i + pat.len()..];
                let key = &part[..part.find('"').unwrap_or(0)];
                if !key.is_empty() {
                    keys.push(key.to_owned());
                }
            }
        }
        // Dynamic keys: error codes and build steps.
        for code in ["io", "invalid_key", "invalid_signing_key", "invalid_profile", "protocol",
                     "source_tree", "patch_anchor", "json", "build", "internal"] {
            keys.push(format!("error.{code}"));
        }
        let recipe = include_str!("../../../builders/linux/build-deb.sh");
        for line in recipe.lines() {
            if let Some(s) = line.trim().strip_prefix("step ") {
                keys.push(format!("step.{}", s.trim()));
            }
        }
        let recipe = include_str!("../../../builders/macos/build-dmg.sh");
        for line in recipe.lines() {
            if let Some(s) = line.trim().strip_prefix("step ") {
                keys.push(format!("step.{}", s.trim()));
            }
        }
        let recipe = include_str!("../../../builders/android/build-apk.sh");
        for line in recipe.lines() {
            if let Some(s) = line.trim().strip_prefix("step ") {
                keys.push(format!("step.{}", s.trim()));
            }
        }
        let recipe = include_str!("../../../builders/windows/build-exe.ps1");
        for line in recipe.lines() {
            if let Some(s) = line.trim().strip_prefix("Step '") {
                keys.push(format!("step.{}", s.trim_end_matches('\'').trim()));
            }
        }
        for (l, _) in CATALOGS {
            keys.push(format!("lang.{l}"));
        }
        assert!(keys.len() > 50);
        let missing: Vec<_> = keys.iter().filter(|k| !en.contains_key(*k)).collect();
        assert!(missing.is_empty(), "missing catalog keys: {missing:?}");
    }

    #[test]
    fn fallback() {
        let t = Tr::new("de");
        assert_eq!(t.t("no.such.key"), "no.such.key");
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Rebranding of a RustDesk source tree: user-visible names in the
//! translation catalogs (`src/lang/*.rs`) and string escaping helpers for the
//! anchored brand patches in `patch`.
//!
//! The catalogs map a key to a translation; `template.rs` lists every key,
//! `en.rs` only those whose English text differs from the key. Replacing
//! "RustDesk" in keys would break lookups, so only values are changed, and
//! keys containing "RustDesk" get an explicit `en.rs` entry.

use std::collections::BTreeSet;
use std::path::Path;

use crate::patch::{PatchOutcome, PatchResult};
use crate::{Error, Result};

const LANG_DIR: &str = "src/lang";
const BRAND: &str = "RustDesk";
const EN_END: &str = "].iter().cloned().collect();";
/// Attribution texts that keep naming RustDesk ("Powered by RustDesk").
const KEEP_KEYS: &[&str] = &["powered_by_me"];

/// Byte ranges of key and value of a catalog line `("key", "value"),`.
struct Entry {
    key: (usize, usize),
    value: (usize, usize),
}

/// Finds the end of a double-quoted string body starting at `start`.
fn string_end(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

fn parse_entry(line: &str) -> Option<Entry> {
    let open = line.find("(\"")?;
    if !line[..open].trim().is_empty() {
        return None;
    }
    let k0 = open + 2;
    let k1 = string_end(line, k0)?;
    let rest = &line[k1 + 1..];
    let sep = rest.find('"')?;
    if rest[..sep].trim() != "," {
        return None;
    }
    let v0 = k1 + 1 + sep + 1;
    let v1 = string_end(line, v0)?;
    Some(Entry { key: (k0, k1), value: (v0, v1) })
}

/// Replaces the brand in translation values of one catalog.
fn brand_values(text: &str, app: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        match parse_entry(line) {
            Some(e)
                if line[e.value.0..e.value.1].contains(BRAND)
                    && !KEEP_KEYS.contains(&&line[e.key.0..e.key.1]) =>
            {
                out.push_str(&line[..e.value.0]);
                out.push_str(&line[e.value.0..e.value.1].replace(BRAND, app));
                out.push_str(&line[e.value.1..]);
            }
            _ => out.push_str(line),
        }
    }
    out
}

fn keys(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter_map(|l| parse_entry(l).map(|e| l[e.key.0..e.key.1].to_owned()))
        .collect()
}

/// Rebrands all translation catalogs below `root`.
pub fn brand_lang_files(root: &Path, app: &str) -> Result<Vec<PatchResult>> {
    let dir = root.join(LANG_DIR);
    let template = std::fs::read_to_string(dir.join("template.rs"))?;
    let branded_keys: Vec<String> = keys(&template)
        .into_iter()
        .filter(|k| k.contains(BRAND))
        .collect();

    let mut files: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .filter(|p| p.file_name().is_some_and(|n| n != "template.rs" && n != "mod.rs"))
        .collect();
    files.sort();

    let mut results = Vec::new();
    for path in files {
        let before = std::fs::read_to_string(&path)?;
        let mut after = brand_values(&before, app);
        if path.file_name().is_some_and(|n| n == "en.rs") {
            let present = keys(&after);
            let missing: String = branded_keys
                .iter()
                .filter(|k| !present.contains(*k))
                .map(|k| format!("        (\"{k}\", \"{}\"),\n", k.replace(BRAND, app)))
                .collect();
            if !missing.is_empty() {
                let pos = after.rfind(EN_END).ok_or_else(|| Error::PatchAnchor {
                    file: format!("{LANG_DIR}/en.rs"),
                    anchor: EN_END.into(),
                })?;
                // Insert before the indentation of the closing line.
                let line_start = after[..pos].rfind('\n').map_or(0, |i| i + 1);
                after.insert_str(line_start, &missing);
            }
        }
        let outcome = if after == before {
            PatchOutcome::AlreadyApplied
        } else {
            std::fs::write(&path, &after)?;
            PatchOutcome::Applied
        };
        results.push(PatchResult {
            file: format!(
                "{LANG_DIR}/{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            find: format!("{BRAND} (translations)"),
            outcome,
        });
    }
    Ok(results)
}

/// Today's date (UTC) as `YYYY-MM-DD`, without a date library.
pub fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    civil_date(secs / 86_400)
}

/// Days since 1970-01-01 to a proleptic Gregorian date (H. Hinnant).
fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Escapes text for a TOML basic string or a Rust string literal body.
pub fn escape_basic(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Escapes text for an XML attribute value.
pub fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Escapes text for a Windows resource script string (`""` for a quote).
pub fn escape_rc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\"\"")
}

/// Escapes text for the body of a Dart string literal (either quote style).
pub fn escape_dart(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('"', "\\\"")
        .replace('$', "\\$")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_parsing() {
        let l = r#"        ("About RustDesk", "Über \"RustDesk\""),"#;
        let e = parse_entry(l).unwrap();
        assert_eq!(&l[e.key.0..e.key.1], "About RustDesk");
        assert_eq!(&l[e.value.0..e.value.1], r#"Über \"RustDesk\""#);
        assert!(parse_entry("use std::x;").is_none());
    }

    #[test]
    fn attribution_is_kept() {
        let t = "        (\"powered_by_me\", \"Powered by RustDesk\"),\n";
        assert_eq!(brand_values(t, "AcmeDesk"), t);
    }

    #[test]
    fn values_only() {
        let t = "        (\"About RustDesk\", \"Über RustDesk\"),\n        (\"x\", \"y\"),\n";
        let b = brand_values(t, "AcmeDesk");
        assert_eq!(b, "        (\"About RustDesk\", \"Über AcmeDesk\"),\n        (\"x\", \"y\"),\n");
    }

    #[test]
    fn lang_dir() {
        let root = std::env::temp_dir().join(format!("rdcb-brand-{:x}", rand::random::<u64>()));
        let dir = root.join(LANG_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let wrap = |body: &str| format!("lazy_static! {{\n    let m = [\n{body}    {EN_END}\n}}\n");
        std::fs::write(
            dir.join("template.rs"),
            wrap("        (\"About RustDesk\", \"\"),\n        (\"OK\", \"\"),\n"),
        )
        .unwrap();
        std::fs::write(dir.join("en.rs"), wrap("        (\"OK\", \"Okay\"),\n")).unwrap();
        std::fs::write(dir.join("de.rs"), wrap("        (\"About RustDesk\", \"Über RustDesk\"),\n")).unwrap();
        std::fs::write(dir.join("mod.rs"), "RustDesk").unwrap();

        let r = brand_lang_files(&root, "AcmeDesk").unwrap();
        assert!(r.iter().all(|x| x.outcome == PatchOutcome::Applied), "{r:?}");
        let en = std::fs::read_to_string(dir.join("en.rs")).unwrap();
        assert!(en.contains("(\"About RustDesk\", \"About AcmeDesk\"),\n    ].iter()"), "{en}");
        let de = std::fs::read_to_string(dir.join("de.rs")).unwrap();
        assert!(de.contains("Über AcmeDesk"));
        assert_eq!(std::fs::read_to_string(dir.join("mod.rs")).unwrap(), "RustDesk");
        // Idempotent.
        let r2 = brand_lang_files(&root, "AcmeDesk").unwrap();
        assert!(r2.iter().all(|x| x.outcome == PatchOutcome::AlreadyApplied));
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(19_723), "2024-01-01");
        assert_eq!(civil_date(20_406), "2025-11-14");
        assert_eq!(civil_date(11_016), "2000-02-29");
    }

    #[test]
    fn escaping() {
        assert_eq!(escape_basic(r#"A "B" \ C"#), r#"A \"B\" \\ C"#);
        assert_eq!(escape_dart("O'Neil $5"), r"O\'Neil \$5");
        assert_eq!(escape_rc(r#"A "B" \"#), r#"A ""B"" \\"#);
    }
}

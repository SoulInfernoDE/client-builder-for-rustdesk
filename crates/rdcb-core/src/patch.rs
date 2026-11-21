// SPDX-License-Identifier: AGPL-3.0-only
// SPDX-FileCopyrightText: 2026 SoulInfernoDE
//! Applies a client profile to a RustDesk source tree.
//!
//! All edits are anchored text replacements. Each anchor must match exactly
//! once; otherwise the patch fails loudly instead of producing a client that
//! silently ignores its configuration. Re-applying is detected and skipped.
//! Purely cosmetic brand edits are `optional`: a missing anchor is reported
//! as skipped instead of failing the build.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::brand::{self, escape_basic, escape_dart, escape_rc, escape_xml};
use crate::profile::split_host_port;
use crate::signing::{self, BuilderKey, UPSTREAM_CUSTOM_CLIENT_KEY};
use crate::{ClientProfile, Error, Result};

const HBB_CONFIG: &str = "libs/hbb_common/src/config.rs";
const COMMON_RS: &str = "src/common.rs";
const UPSTREAM_SERVER: &str = r#"pub const RENDEZVOUS_SERVERS: &[&str] = &["rs-ny.rustdesk.com"];"#;
const UPSTREAM_RS_PUB_KEY: &str =
    r#"pub const RS_PUB_KEY: &str = "OeVuKk5nlHiXp+APNn0Y3pC1Iwpwn44JGqrQCsWqmBw=";"#;
const UPSTREAM_RENDEZVOUS_PORT: &str = "pub const RENDEZVOUS_PORT: i32 = 21116;";
const UPSTREAM_RELAY_PORT: &str = "pub const RELAY_PORT: i32 = 21117;";
const UPSTREAM_API: &str = r#""https://admin.rustdesk.com".to_owned()"#;
const LOAD_CUSTOM_CLIENT: &str = "pub fn load_custom_client() {";
const EMBED_MARKER: &str = "// rdcb: embedded custom client";
const CARGO_TOML: &str = "Cargo.toml";
const PORTABLE_TOML: &str = "libs/portable/Cargo.toml";
const PORTABLE_MAIN: &str = "libs/portable/src/main.rs";
const TABBAR_DART: &str = "flutter/lib/desktop/widgets/tabbar_widget.dart";
const SETTINGS_DART: &str = "flutter/lib/desktop/pages/desktop_setting_page.dart";
const RUNNER_RC: &str = "flutter/windows/runner/Runner.rc";
const INSTALL_DART: &str = "flutter/lib/desktop/pages/install_page.dart";
const MOBILE_SETTINGS_DART: &str = "flutter/lib/mobile/pages/settings_page.dart";
const MACOS_XCCONFIG: &str = "flutter/macos/Runner/Configs/AppInfo.xcconfig";
const BUILD_PY: &str = "build.py";
const MACOS_PBXPROJ: &str = "flutter/macos/Runner.xcodeproj/project.pbxproj";
const MACOS_INFO_PLIST: &str = "flutter/macos/Runner/Info.plist";
const ANDROID_GRADLE: &str = "flutter/android/app/build.gradle";
const ANDROID_MANIFEST: &str = "flutter/android/app/src/main/AndroidManifest.xml";

/// One anchored replacement.
#[derive(Debug, Clone, Serialize)]
pub struct PatchOp {
    pub file: String,
    pub find: String,
    pub replace: String,
    /// Cosmetic edit: skip instead of failing when the anchor is missing.
    #[serde(default)]
    pub optional: bool,
    /// Replace every occurrence instead of exactly one.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PatchOutcome {
    Applied,
    AlreadyApplied,
    /// Optional edit whose anchor no longer exists upstream.
    Skipped,
}

#[derive(Debug, Clone, Serialize)]
pub struct PatchResult {
    pub file: String,
    pub find: String,
    pub outcome: PatchOutcome,
}

/// What the patch should do.
pub struct PatchPlan<'a> {
    pub profile: &'a ClientProfile,
    /// When set, the custom.txt verification key is replaced by this key's
    /// public half and a signed config is embedded into the binary.
    pub builder_key: Option<&'a BuilderKey>,
}

/// Checks that `root` looks like a RustDesk checkout with submodules.
pub fn check_source_tree(root: &Path) -> Result<()> {
    for f in [HBB_CONFIG, COMMON_RS, "Cargo.toml", "build.py"] {
        if !root.join(f).is_file() {
            return Err(Error::SourceTree(format!("missing {f}")));
        }
    }
    Ok(())
}

fn rust_str(s: &str) -> String {
    // Debug formatting yields a valid Rust string literal with escapes.
    format!("{s:?}")
}

/// Computes the replacement list for a profile.
pub fn plan_ops(plan: &PatchPlan<'_>) -> Result<Vec<PatchOp>> {
    let p = plan.profile;
    p.validate()?;
    let mut ops = Vec::new();
    let op = |file: &str, find: &str, replace: String| PatchOp {
        file: file.into(),
        find: find.into(),
        replace,
        optional: false,
        all: false,
    };

    let (host, port) = split_host_port(p.host.trim());
    ops.push(op(
        HBB_CONFIG,
        UPSTREAM_SERVER,
        format!("pub const RENDEZVOUS_SERVERS: &[&str] = &[{}];", rust_str(host)),
    ));
    if let Some(port) = port.filter(|p| *p != 21116) {
        ops.push(op(
            HBB_CONFIG,
            UPSTREAM_RENDEZVOUS_PORT,
            format!("pub const RENDEZVOUS_PORT: i32 = {port};"),
        ));
        ops.push(op(
            HBB_CONFIG,
            UPSTREAM_RELAY_PORT,
            format!("pub const RELAY_PORT: i32 = {};", port as i32 + 1),
        ));
    }
    if !p.key.trim().is_empty() {
        ops.push(op(
            HBB_CONFIG,
            UPSTREAM_RS_PUB_KEY,
            format!("pub const RS_PUB_KEY: &str = {};", rust_str(p.key.trim())),
        ));
    }
    if !p.api.trim().is_empty() {
        ops.push(op(
            COMMON_RS,
            UPSTREAM_API,
            format!("{}.to_owned()", rust_str(p.api.trim().trim_end_matches('/'))),
        ));
    }
    // The embedded config carries the app name and the settings. Without a
    // builder key a one-time key is used: the client works the same, but it
    // cannot be re-configured with a custom.txt later.
    let one_time;
    let key = match plan.builder_key {
        Some(k) => Some(k),
        None if needs_embedded_config(p) => {
            one_time = BuilderKey::generate();
            Some(&one_time)
        }
        None => None,
    };
    if let Some(key) = key {
        ops.push(op(
            COMMON_RS,
            &format!("const KEY: &str = {};", rust_str(UPSTREAM_CUSTOM_CLIENT_KEY)),
            format!("const KEY: &str = {};", rust_str(&key.public_base64())),
        ));
        // The embedded config is always applied first; the upstream code that
        // follows then reads a custom.txt next to the executable, whose
        // values override the embedded ones. An invalid file is rejected by
        // upstream and leaves the embedded config in place.
        let signed = signing::sign_custom_txt(p, key)?;
        ops.push(op(
            COMMON_RS,
            LOAD_CUSTOM_CLIENT,
            format!(
                "{LOAD_CUSTOM_CLIENT}\n    {EMBED_MARKER}\n    read_custom_client({});",
                rust_str(&signed)
            ),
        ));
    }
    ops.extend(brand_ops(p));
    Ok(ops)
}

/// True when the profile has settings that only the embedded config carries
/// (server, key and API are compiled in separately).
pub fn needs_embedded_config(p: &ClientProfile) -> bool {
    p.is_rebranded()
        || !p.relay.trim().is_empty()
        || !p.default_settings.is_empty()
        || !p.override_settings.is_empty()
        || !p.hard_settings.is_empty()
}

/// Cosmetic rebranding: product metadata, window title, portable prefix and
/// an addition (never a replacement) to the upstream copyright notice.
fn brand_ops(p: &ClientProfile) -> Vec<PatchOp> {
    if !p.is_rebranded() {
        return Vec::new();
    }
    let app = p.app_name.trim();
    let pkg = p.package_name();
    // AGPL section 5(a): a prominent notice that the work was modified,
    // with the date; section 13: where to get the source. The upstream
    // copyright notice itself stays untouched.
    let who = if p.company.trim().is_empty() { app } else { p.company.trim() };
    let mut notice = format!("Modified by {who}, {}", brand::today_utc());
    if !p.source_url.trim().is_empty() {
        notice.push_str(&format!(". Source: {}", p.source_url.trim()));
    }
    let op = |file: &str, find: &str, replace: String| PatchOp {
        file: file.into(),
        find: find.into(),
        replace,
        optional: true,
        all: false,
    };
    let mut ops = Vec::new();
    for toml in [CARGO_TOML, PORTABLE_TOML] {
        ops.push(op(toml, r#"description = "RustDesk Remote Desktop""#,
            format!(r#"description = "{} Remote Desktop""#, escape_basic(app))));
        ops.push(op(toml, r#"ProductName = "RustDesk""#,
            format!(r#"ProductName = "{}""#, escape_basic(app))));
        ops.push(op(toml, r#"FileDescription = "RustDesk Remote Desktop""#,
            format!(r#"FileDescription = "{} Remote Desktop""#, escape_basic(app))));
        ops.push(op(toml, r#"OriginalFilename = "rustdesk.exe""#,
            format!(r#"OriginalFilename = "{pkg}.exe""#)));
        ops.push(op(toml, r#"All rights reserved.""#,
            format!(r#"All rights reserved. {}.""#, escape_basic(&notice))));
    }
    // Version info of the Windows Flutter runner (shown by Explorer and the
    // task manager). The installer renames the exe to <app name>.exe itself.
    let rc = |key: &str, from: &str, to: &str| {
        op(RUNNER_RC,
            &format!(r#"VALUE "{key}", "{from}" "\0""#),
            format!(r#"VALUE "{key}", "{}" "\0""#, escape_rc(to)))
    };
    ops.push(rc("FileDescription", "RustDesk Remote Desktop", &format!("{app} Remote Desktop")));
    ops.push(rc("InternalName", "rustdesk", &pkg));
    ops.push(rc("OriginalFilename", "rustdesk.exe", &format!("{pkg}.exe")));
    ops.push(rc("ProductName", "RustDesk", app));
    ops.push(op(RUNNER_RC,
        r#"Purslane Tech Pte. Ltd. All rights reserved." "\0""#,
        format!(r#"Purslane Tech Pte. Ltd. All rights reserved. {}." "\0""#, escape_rc(&notice))));
    if !p.company.trim().is_empty() {
        ops.push(rc("CompanyName", "Purslane Tech Pte. Ltd.", p.company.trim()));
    }
    // Website and privacy links point to the client's homepage: RustDesk's
    // privacy statement covers RustDesk's services, not a self-hosted
    // server. "Powered by RustDesk" keeps linking to rustdesk.com.
    let homepage = p.homepage.trim();
    if !homepage.is_empty() {
        let h = escape_dart(homepage);
        for (file, find) in [
            (SETTINGS_DART, "launchUrlString('https://rustdesk.com/privacy.html');"),
            (SETTINGS_DART, "launchUrlString('https://rustdesk.com');"),
            (MOBILE_SETTINGS_DART, "launchUrlString('https://rustdesk.com/privacy.html')"),
        ] {
            ops.push(op(file, find, find.replace(
                if find.contains("privacy") { "https://rustdesk.com/privacy.html" } else { "https://rustdesk.com" },
                &h,
            )));
        }
        for (file, find) in [
            (INSTALL_DART, "'https://rustdesk.com/privacy.html'"),
            (MOBILE_SETTINGS_DART, "const url = 'https://rustdesk.com/';"),
        ] {
            let mut o = op(file, find, find.replace(
                if find.contains("privacy") { "https://rustdesk.com/privacy.html" } else { "https://rustdesk.com/" },
                &h,
            ));
            o.all = true;
            ops.push(o);
        }
    }
    // macOS: app bundle name, bundle ID and the copyright line of the app.
    // In .xcconfig files "//" starts a comment, so URLs use the "/$()/" idiom.
    let xc = |v: &str| v.replace("//", "/$()/");
    ops.push(op(MACOS_XCCONFIG, "PRODUCT_NAME = RustDesk", format!("PRODUCT_NAME = {app}")));
    ops.push(op(MACOS_XCCONFIG, "PRODUCT_BUNDLE_IDENTIFIER = com.carriez.flutterHbb",
        format!("PRODUCT_BUNDLE_IDENTIFIER = {}", p.effective_app_id())));
    ops.push(op(MACOS_XCCONFIG, "All rights reserved.", format!("All rights reserved. {}.", xc(&notice))));
    // The Runner target sets its bundle ID again in the project file, which
    // wins over the .xcconfig. RustDesk derives its launch agent names from
    // the running bundle ID, so a custom ID is supported.
    let mut o = op(MACOS_PBXPROJ, "PRODUCT_BUNDLE_IDENTIFIER = com.carriez.rustdesk;",
        format!("PRODUCT_BUNDLE_IDENTIFIER = {};", p.effective_app_id()));
    o.all = true;
    ops.push(o);
    // URL scheme: the client expects "<lower-case name>://" (get_uri_prefix).
    ops.push(op(MACOS_INFO_PLIST, "<string>com.carriez.rustdesk</string>",
        format!("<string>{}</string>", escape_xml(&p.effective_app_id()))));
    ops.push(op(MACOS_INFO_PLIST, "<string>rustdesk</string>", format!("<string>{pkg}</string>")));
    ops.push(op(BUILD_PY, "./build/macos/Build/Products/Release/RustDesk.app/Contents/MacOS/",
        format!("./build/macos/Build/Products/Release/{app}.app/Contents/MacOS/")));
    // Android: own application ID (installs next to the official app) and
    // launcher labels. The Kotlin namespace stays com.carriez.flutter_hbb.
    ops.push(op(ANDROID_GRADLE, r#"applicationId "com.carriez.flutter_hbb""#,
        format!(r#"applicationId "{}""#, p.effective_app_id())));
    ops.push(op(ANDROID_MANIFEST, r#"android:label="RustDesk""#,
        format!(r#"android:label="{}""#, escape_xml(app))));
    ops.push(op(ANDROID_MANIFEST, r#"android:label="RustDesk Input""#,
        format!(r#"android:label="{} Input""#, escape_xml(app))));
    ops.push(op(PORTABLE_MAIN, r#"const APP_PREFIX: &str = "rustdesk";"#,
        format!(r#"const APP_PREFIX: &str = "{pkg}";"#)));
    ops.push(op(TABBAR_DART, r#""RustDesk","#, format!(r#""{}","#, escape_dart(app))));
    ops.push(op(SETTINGS_DART, r"Purslane Tech Pte. Ltd.\n$license'",
        format!(r"Purslane Tech Pte. Ltd.\n{}\n$license'", escape_dart(&notice))));
    ops
}

/// Applies the operations below `root`.
pub fn apply_ops(root: &Path, ops: &[PatchOp]) -> Result<Vec<PatchResult>> {
    // Validate everything first so a failing anchor leaves the tree untouched.
    let mut files: Vec<(PathBuf, String)> = Vec::new();
    let mut results = Vec::new();
    for o in ops {
        let path = root.join(&o.file);
        if o.optional && !path.is_file() {
            results.push(PatchResult {
                file: o.file.clone(),
                find: o.find.clone(),
                outcome: PatchOutcome::Skipped,
            });
            continue;
        }
        if !files.iter().any(|(p, _)| *p == path) {
            files.push((path.clone(), std::fs::read_to_string(&path)?));
        }
        let content = &mut files.iter_mut().find(|(p, _)| *p == path).unwrap().1;
        // Ed25519 signatures are deterministic, so re-running with the same
        // profile and key produces the very same replacement text.
        let found = content.matches(o.find.as_str()).count();
        if o.all && found > 0 {
            *content = content.replace(o.find.as_str(), &o.replace);
            results.push(PatchResult {
                file: o.file.clone(),
                find: o.find.clone(),
                outcome: PatchOutcome::Applied,
            });
            continue;
        }
        let outcome = match found {
            _ if content.contains(o.replace.as_str()) => PatchOutcome::AlreadyApplied,
            // A second embedded config would stack on the first one.
            _ if o.replace.contains(EMBED_MARKER) && content.contains(EMBED_MARKER) => {
                return Err(Error::PatchAnchor {
                    file: o.file.clone(),
                    anchor: "embedded config already present; start from a clean source tree".into(),
                })
            }
            1 => {
                *content = content.replacen(o.find.as_str(), &o.replace, 1);
                PatchOutcome::Applied
            }
            0 if o.optional => PatchOutcome::Skipped,
            n => {
                return Err(Error::PatchAnchor {
                    file: o.file.clone(),
                    anchor: format!("{} (matches: {n})", o.find),
                })
            }
        };
        results.push(PatchResult {
            file: o.file.clone(),
            find: o.find.clone(),
            outcome,
        });
    }
    for (path, content) in files {
        std::fs::write(path, content)?;
    }
    Ok(results)
}

/// Patches a source tree for a profile.
pub fn patch_source(root: &Path, plan: &PatchPlan<'_>) -> Result<Vec<PatchResult>> {
    check_source_tree(root)?;
    let mut results = apply_ops(root, &plan_ops(plan)?)?;
    if plan.profile.is_rebranded() {
        results.extend(brand::brand_lang_files(root, plan.profile.app_name.trim())?);
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_tree() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rdcb-patch-{:x}", rand::random::<u64>()));
        std::fs::create_dir_all(dir.join("libs/hbb_common/src")).unwrap();
        std::fs::create_dir_all(dir.join("src/lang")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package.metadata.winres]\nProductName = \"RustDesk\"\nLegalCopyright = \"Copyright Purslane. All rights reserved.\"\n",
        )
        .unwrap();
        let lang = "    let m = [\n        (\"About RustDesk\", \"\"),\n    ].iter().cloned().collect();\n";
        std::fs::write(dir.join("src/lang/template.rs"), lang).unwrap();
        std::fs::write(dir.join("src/lang/en.rs"), lang.replace("(\"About RustDesk\", \"\"),\n", "")).unwrap();
        std::fs::write(dir.join("build.py"), "").unwrap();
        std::fs::create_dir_all(dir.join("flutter/macos/Runner.xcodeproj")).unwrap();
        std::fs::create_dir_all(dir.join("flutter/macos/Runner")).unwrap();
        let ids = "\t\t\t\tPRODUCT_BUNDLE_IDENTIFIER = com.carriez.rustdesk;\n";
        std::fs::write(dir.join(MACOS_PBXPROJ), ids.repeat(3)).unwrap();
        std::fs::write(
            dir.join(MACOS_INFO_PLIST),
            "<key>CFBundleURLName</key>\n<string>com.carriez.rustdesk</string>\n<key>CFBundleURLSchemes</key>\n<array>\n<string>rustdesk</string>\n</array>\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(HBB_CONFIG),
            format!("{UPSTREAM_SERVER}\n{UPSTREAM_RS_PUB_KEY}\n\n{UPSTREAM_RENDEZVOUS_PORT}\n{UPSTREAM_RELAY_PORT}\n"),
        )
        .unwrap();
        std::fs::write(
            dir.join(COMMON_RS),
            format!(
                "fn api() -> String {{\n    {UPSTREAM_API}\n}}\n{LOAD_CUSTOM_CLIENT}\n}}\npub fn read_custom_client(config: &str) {{\n    const KEY: &str = \"{UPSTREAM_CUSTOM_CLIENT_KEY}\";\n}}\n"
            ),
        )
        .unwrap();
        dir
    }

    #[test]
    fn patch_and_reapply() {
        let dir = fake_tree();
        let server_key = BuilderKey::generate().public_base64();
        let profile = ClientProfile {
            app_name: "TestDesk".into(),
            host: "rd.example.org:31116".into(),
            key: server_key.clone(),
            api: "https://rd.example.org/".into(),
            company: "Test (Ltd)".into(),
            ..Default::default()
        };
        let key = BuilderKey::generate();
        let plan = PatchPlan { profile: &profile, builder_key: Some(&key) };
        let r = patch_source(&dir, &plan).unwrap();
        // Brand files missing from the fake tree are skipped, not fatal.
        assert!(r.iter().all(|x| x.outcome != PatchOutcome::AlreadyApplied), "{r:?}");
        assert!(r.iter().any(|x| x.outcome == PatchOutcome::Skipped));
        let toml = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(toml.contains(r#"ProductName = "TestDesk""#));
        assert!(toml.contains(r#"Copyright Purslane. All rights reserved. Modified by Test (Ltd), 20"#), "{toml}");
        let en = std::fs::read_to_string(dir.join("src/lang/en.rs")).unwrap();
        assert!(en.contains(r#"("About RustDesk", "About TestDesk")"#));
        let pbx = std::fs::read_to_string(dir.join(MACOS_PBXPROJ)).unwrap();
        assert_eq!(pbx.matches("PRODUCT_BUNDLE_IDENTIFIER = com.testdesk.client;").count(), 3, "{pbx}");
        let plist = std::fs::read_to_string(dir.join(MACOS_INFO_PLIST)).unwrap();
        assert!(plist.contains("<string>com.testdesk.client</string>"));
        assert!(plist.contains("<string>testdesk</string>") && !plist.contains("rustdesk"), "{plist}");
        let cfg = std::fs::read_to_string(dir.join(HBB_CONFIG)).unwrap();
        assert!(cfg.contains(r#"&["rd.example.org"]"#));
        assert!(cfg.contains("RENDEZVOUS_PORT: i32 = 31116;"));
        assert!(cfg.contains("RELAY_PORT: i32 = 31117;"));
        assert!(cfg.contains(&server_key));
        let common = std::fs::read_to_string(dir.join(COMMON_RS)).unwrap();
        assert!(common.contains(r#""https://rd.example.org".to_owned()"#));
        assert!(common.contains(&key.public_base64()));
        assert!(common.contains(EMBED_MARKER));

        // Second run: everything is detected as already applied, except the
        // signed blob which differs per run only if the key differs.
        let r2 = patch_source(&dir, &plan).unwrap();
        assert!(r2.iter().all(|x| x.outcome != PatchOutcome::Applied), "{r2:?}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn one_time_key_without_builder_key() {
        let dir = fake_tree();
        let profile = ClientProfile {
            app_name: "TestDesk".into(),
            host: "h".into(),
            ..Default::default()
        };
        let plan = PatchPlan { profile: &profile, builder_key: None };
        patch_source(&dir, &plan).unwrap();
        let common = std::fs::read_to_string(dir.join(COMMON_RS)).unwrap();
        assert!(common.contains(EMBED_MARKER));
        assert!(!common.contains(UPSTREAM_CUSTOM_CLIENT_KEY));
        // Patching again with another one-time key must not stack configs.
        assert!(matches!(patch_source(&dir, &plan), Err(Error::PatchAnchor { .. })));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn homepage_links() {
        let dir = fake_tree();
        std::fs::create_dir_all(dir.join("flutter/lib/desktop/pages")).unwrap();
        std::fs::write(
            dir.join(INSTALL_DART),
            "a('https://rustdesk.com/privacy.html'); b('https://rustdesk.com/privacy.html');",
        )
        .unwrap();
        let profile = ClientProfile {
            app_name: "TestDesk".into(),
            host: "h".into(),
            homepage: "https://testdesk.example/$x".into(),
            ..Default::default()
        };
        let key = BuilderKey::generate();
        patch_source(&dir, &PatchPlan { profile: &profile, builder_key: Some(&key) }).unwrap();
        let t = std::fs::read_to_string(dir.join(INSTALL_DART)).unwrap();
        assert_eq!(t, r"a('https://testdesk.example/\$x'); b('https://testdesk.example/\$x');");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_anchor_leaves_tree_untouched() {
        let dir = fake_tree();
        std::fs::write(dir.join(COMMON_RS), "nothing here").unwrap();
        let before = std::fs::read_to_string(dir.join(HBB_CONFIG)).unwrap();
        let profile = ClientProfile {
            host: "h".into(),
            api: "https://x".into(),
            ..Default::default()
        };
        let plan = PatchPlan { profile: &profile, builder_key: None };
        assert!(matches!(patch_source(&dir, &plan), Err(Error::PatchAnchor { .. })));
        assert_eq!(std::fs::read_to_string(dir.join(HBB_CONFIG)).unwrap(), before);
        std::fs::remove_dir_all(dir).ok();
    }
}

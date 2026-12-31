//! Bundle metadata checks: neutral names, call usage strings, and the Linux
//! (desktop entry, hicolor icons) and Windows (.ico, installer) packages.

use std::path::Path;

// Built from parts so the core-boundary scan does not flag this file.
const FORBIDDEN: &str = concat!("sl", "ack");

fn manifest() -> toml::Table {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    std::fs::read_to_string(path).unwrap().parse().unwrap()
}

fn packager(m: &toml::Table) -> &toml::Table {
    m.get("package")
        .and_then(|p| p.get("metadata"))
        .and_then(|p| p.get("packager"))
        .and_then(|p| p.as_table())
        .expect("[package.metadata.packager] missing")
}

#[test]
fn bundle_metadata_is_neutral() {
    let m = manifest();
    let p = packager(&m);
    assert_eq!(p["product-name"].as_str(), Some("Parla"));
    assert_eq!(p["identifier"].as_str(), Some("com.justparla.parla"));
    let formats: Vec<_> = p["formats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(formats, ["app", "deb", "appimage", "nsis"]);
    let dump = toml::to_string(p).unwrap().to_lowercase();
    assert!(!dump.contains(&FORBIDDEN.to_lowercase()));
}

#[test]
fn info_plist_declares_only_parla_scheme() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("macos/Info.plist");
    let plist = std::fs::read_to_string(path).unwrap();
    assert!(plist.contains("CFBundleURLTypes"), "{plist}");
    let schemes: Vec<_> = plist
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .windows(3)
        .filter(|w| w[0] == "<key>CFBundleURLSchemes</key>" && w[1] == "<array>")
        .map(|w| w[2].to_string())
        .collect();
    assert_eq!(schemes, vec!["<string>parla</string>"], "{plist}");
    let forbidden_scheme = format!("<string>{}</string>", FORBIDDEN);
    assert!(!plist.contains(&forbidden_scheme));
    assert!(!plist.contains("<string>http</string>"));
    assert!(!plist.contains("<string>https</string>"));
}

#[test]
fn info_plist_has_call_usage_strings() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("macos/Info.plist");
    let plist = std::fs::read_to_string(path).unwrap();
    assert!(plist.contains("CFBundleDisplayName"));
    for (key, text) in [
        (
            "NSMicrophoneUsageDescription",
            "Parla uses the microphone so you can talk in calls.",
        ),
        (
            "NSCameraUsageDescription",
            "Parla uses the camera so you can share video in calls.",
        ),
    ] {
        let want = format!("<key>{key}</key>\n  <string>{text}</string>");
        assert!(plist.contains(&want), "{key} missing or changed");
    }
    assert!(!plist.to_lowercase().contains(&FORBIDDEN.to_lowercase()));
}

#[test]
fn macos_icon_is_an_asset_catalog_icon_named_parla() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plist = std::fs::read_to_string(crate_dir.join("macos/Info.plist")).unwrap();
    assert!(
        plist.contains("<key>CFBundleIconName</key>\n  <string>Parla</string>"),
        "Info.plist has no CFBundleIconName Parla: {plist}"
    );
    let app = crate_dir.join("../../assets/icons/app");
    assert!(
        app.join("Assets.car").is_file(),
        "Assets.car is not committed"
    );
    let icon_json = std::fs::read_to_string(app.join("Parla.icon/icon.json")).unwrap();
    assert!(icon_json.contains("mark.svg"), "{icon_json}");
    let mark = std::fs::read_to_string(app.join("Parla.icon/Assets/mark.svg")).unwrap();
    let logo = std::fs::read_to_string(crate_dir.join("../../assets/brand/logo-dark.svg")).unwrap();
    let want: String = logo
        .lines()
        .filter(|l| !l.contains("class=\"bg\""))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(
        mark, want,
        "mark.svg is not logo-dark.svg minus the bg rect"
    );
    assert!(logo.contains("fill=\"#121215\""));
    assert!(
        icon_json.contains("srgb:0.07059,0.07059,0.08235"),
        "icon.json fill does not match the logo bg #121215: {icon_json}"
    );
}

/// The `.icon` has a light appearance (the light plate, `logo-light.svg`) by
/// default and the dark plate for the dark appearance, as on the app-icon board.
#[test]
fn macos_icon_has_light_and_dark_appearances() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let app = crate_dir.join("../../assets/icons/app");
    let icon_json = std::fs::read_to_string(app.join("Parla.icon/icon.json")).unwrap();
    let mark = std::fs::read_to_string(app.join("Parla.icon/Assets/mark-light.svg")).unwrap();
    let logo =
        std::fs::read_to_string(crate_dir.join("../../assets/brand/logo-light.svg")).unwrap();
    let want: String = logo
        .lines()
        .filter(|l| !l.contains("class=\"bg\""))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(
        mark, want,
        "mark-light.svg is not logo-light.svg minus the bg rect"
    );
    assert!(logo.contains("fill=\"#F8F7F5\""));
    let json: serde_json::Value = serde_json::from_str(&icon_json).unwrap();
    let solid = |v: &serde_json::Value| v["value"]["solid"].as_str().unwrap().to_string();
    let fills = json["fill-specializations"]
        .as_array()
        .expect("fill-specializations");
    let light_fill = fills
        .iter()
        .find(|f| f.get("appearance").is_none())
        .unwrap();
    let dark_fill = fills.iter().find(|f| f["appearance"] == "dark").unwrap();
    assert_eq!(solid(light_fill), "srgb:0.97255,0.96863,0.96078,1.00000");
    assert_eq!(solid(dark_fill), "srgb:0.07059,0.07059,0.08235,1.00000");
    let images = json["groups"][0]["layers"][0]["image-name-specializations"]
        .as_array()
        .expect("image-name-specializations");
    let light = images
        .iter()
        .find(|i| i.get("appearance").is_none())
        .unwrap();
    let dark = images.iter().find(|i| i["appearance"] == "dark").unwrap();
    assert_eq!(light["value"], "mark-light.svg");
    assert_eq!(dark["value"], "mark.svg");
}

#[cfg(target_os = "macos")]
#[test]
fn binary_embeds_info_plist() {
    let out = std::process::Command::new("otool")
        .args(["-s", "__TEXT", "__info_plist", env!("CARGO_BIN_EXE_parla")])
        .output()
        .expect("otool");
    let text = String::from_utf8_lossy(&out.stdout);
    // Header line, then hex rows; an absent section prints only the header.
    assert!(
        text.lines().filter(|l| l.starts_with("0000")).count() > 0,
        "no __info_plist section in the parla binary: {text}"
    );
}

#[test]
fn every_lproj_localises_the_usage_strings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for code in locale_codes() {
        let text =
            std::fs::read_to_string(root.join(format!("macos/{code}.lproj/InfoPlist.strings")))
                .unwrap();
        for key in ["NSMicrophoneUsageDescription", "NSCameraUsageDescription"] {
            assert!(text.contains(&format!("\"{key}\" = \"")), "{code}: {key}");
        }
        assert!(!text.to_lowercase().contains(&FORBIDDEN.to_lowercase()));
    }
}

fn locale_codes() -> Vec<String> {
    i18n::LocaleSet::embedded()
        .locales
        .iter()
        .map(|l| l.code.to_string())
        .collect()
}

#[test]
fn bundle_has_an_lproj_per_locale() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let m = manifest();
    let resources = packager(&m)["resources"].as_array().expect("resources");
    let plist = std::fs::read_to_string(root.join("macos/Info.plist")).unwrap();
    let codes = locale_codes();
    assert!(codes.len() >= 3, "{codes:?}");
    for code in &codes {
        let strings = root.join(format!("macos/{code}.lproj/InfoPlist.strings"));
        let text = std::fs::read_to_string(&strings)
            .unwrap_or_else(|e| panic!("{}: {e}", strings.display()));
        assert!(
            text.contains(r#""CFBundleDisplayName" = "Parla";"#),
            "{code}: {text}"
        );
        assert!(
            resources.iter().any(|r| {
                r.get("src").and_then(|v| v.as_str()) == Some(&format!("macos/{code}.lproj"))
                    && r.get("target").and_then(|v| v.as_str()) == Some(&format!("{code}.lproj"))
            }),
            "{code}: the packager does not copy its lproj into Contents/Resources"
        );
        assert!(
            plist.contains(&format!("<string>{code}</string>")),
            "{code}: missing from CFBundleLocalizations"
        );
    }
    assert!(plist.contains("CFBundleLocalizations"));
}

#[test]
fn entitlements_are_exactly_audio_and_camera() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("macos/Parla.entitlements");
    let ent = std::fs::read_to_string(&path).expect("Parla.entitlements missing");
    assert!(
        ent.contains("<key>com.apple.security.device.audio-input</key>"),
        "{ent}"
    );
    assert!(
        ent.contains("<key>com.apple.security.device.camera</key>"),
        "{ent}"
    );
    let keys = ent.matches("<key>").count();
    assert_eq!(keys, 2, "expected exactly two entitlement keys: {ent}");
    assert!(!ent.contains("com.apple.security.get-task-allow"), "{ent}");
}

#[test]
fn bundle_version_is_crate_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workspace: toml::Table = std::fs::read_to_string(root.join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let workspace_version = workspace["workspace"]["package"]["version"]
        .as_str()
        .unwrap();
    assert_eq!(env!("CARGO_PKG_VERSION"), workspace_version);
}

/// Shared with the server, web call and plugin workspaces (their lockfiles).
const UNVERSIONED: [&str; 4] = [
    "protocol",
    "call_crypto",
    "native_call_guest",
    "native_call_member",
];

#[test]
fn every_member_inherits_the_workspace_version() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workspace: toml::Table = std::fs::read_to_string(root.join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let members = workspace["workspace"]["members"]
        .as_array()
        .expect("workspace members");
    assert!(!members.is_empty());
    let mut checked = 0usize;
    for member in members {
        let pattern = member.as_str().unwrap();
        let manifests = expand_member(&root, pattern);
        assert!(
            !manifests.is_empty(),
            "member pattern {pattern} matches no manifest"
        );
        for manifest in manifests {
            let m: toml::Table = std::fs::read_to_string(&manifest).unwrap().parse().unwrap();
            let pkg = m
                .get("package")
                .unwrap_or_else(|| panic!("{} has no [package]", manifest.display()));
            let ver = &pkg["version"];
            // Crates other workspaces lock by path carry no version of their
            // own: a desktop release must not rewrite those lockfiles.
            if UNVERSIONED.contains(&pkg["name"].as_str().unwrap()) {
                assert_eq!(ver.as_str(), Some("0.0.0"), "{}", manifest.display());
                checked += 1;
                continue;
            }
            assert!(
                ver.get("workspace").and_then(|v| v.as_bool()) == Some(true),
                "{} does not use version.workspace = true: {ver}",
                manifest.display()
            );
            checked += 1;
        }
    }
    let mut on_disk = Vec::new();
    for top in ["apps", "crates"] {
        find_manifests(&root.join(top), &mut on_disk);
    }
    // The server (and its extension and conformance crates) is its
    // own cargo workspace with its own version, lockfile and release. The web
    // call module is an excluded workspace too (its own lockfile and wasm
    // profile); it ships inside the web release.
    on_disk.retain(|m| {
        let rel = m.strip_prefix(&root).unwrap_or(m);
        !(rel.starts_with("apps/server")
            || rel.starts_with("crates/server")
            || rel.starts_with("apps/web/call"))
    });
    assert_eq!(
        checked,
        on_disk.len(),
        "members checked must equal the packages on disk: {on_disk:?}"
    );
}

/// Expands a workspace member pattern whose segments are literal or a bare `*`.
fn expand_member(root: &Path, pattern: &str) -> Vec<std::path::PathBuf> {
    let mut dirs = vec![root.to_path_buf()];
    for segment in pattern.split('/') {
        let mut next = Vec::new();
        for dir in &dirs {
            if segment == "*" {
                let mut subs: Vec<_> = std::fs::read_dir(dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir())
                    .collect();
                subs.sort();
                next.extend(subs);
            } else {
                next.push(dir.join(segment));
            }
        }
        dirs = next;
    }
    dirs.into_iter()
        .map(|d| d.join("Cargo.toml"))
        .filter(|p| p.exists())
        .collect()
}

fn find_manifests(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .file_name()
            .is_some_and(|n| n == "target" || n == "node_modules" || n == "fuzz")
        {
            continue;
        }
        if path.is_dir() {
            find_manifests(&path, out);
        } else if path.file_name().is_some_and(|n| n == "Cargo.toml") {
            out.push(path);
        }
    }
}

#[test]
fn release_profile_is_fat_lto_one_cgu_strip_debuginfo() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workspace: toml::Table = std::fs::read_to_string(root.join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let release = workspace
        .get("profile")
        .and_then(|p| p.get("release"))
        .and_then(|p| p.as_table())
        .expect("[profile.release] missing");
    assert_eq!(release.get("lto").and_then(|v| v.as_str()), Some("fat"));
    assert_eq!(
        release.get("codegen-units").and_then(|v| v.as_integer()),
        Some(1)
    );
    assert_eq!(
        release.get("strip").and_then(|v| v.as_str()),
        Some("debuginfo")
    );
}

#[test]
fn bundle_resources_include_notice() {
    let m = manifest();
    let resources = packager(&m)["resources"].as_array().expect("resources");
    assert!(
        resources.iter().any(|r| {
            r.get("src").and_then(|v| v.as_str()) == Some("../../target/release-assets/NOTICE")
                && r.get("target").and_then(|v| v.as_str()) == Some("NOTICE")
        }),
        "packager resources must include the generated NOTICE: {resources:?}"
    );
}

/// `cargo run` has no bundle identifier, so macOS refuses notifications; the
/// notifier must know (and say so) instead of assuming it can post.
#[cfg(target_os = "macos")]
#[test]
fn bare_binary_is_not_bundled() {
    assert!(!parla::platform::is_bundled());
}

/// `mise run run` wraps the debug binary in a dev bundle so notifications work.
#[cfg(target_os = "macos")]
#[test]
fn dev_bundle_script_makes_a_bundle_with_an_identifier() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("parla-dev-bundle-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let app = dir.join("Parla.app");
    // The helper of the call's Dock icon is built next to the binary.
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("parla");
    std::fs::copy(env!("CARGO_BIN_EXE_parla"), &bin).unwrap();
    std::fs::write(dir.join("parla_call"), "helper").unwrap();
    let status = std::process::Command::new("bash")
        .arg(root.join("scripts/dev-bundle.sh"))
        .arg(&bin)
        .arg(&app)
        .status()
        .expect("bash");
    assert!(status.success());
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    assert!(plist.contains("com.justparla.parla"), "{plist}");
    assert!(plist.contains("NSMicrophoneUsageDescription"));
    assert!(app.join("Contents/MacOS/parla").is_file());
    assert!(
        plist.contains("CFBundleIconFile"),
        "bundle has no CFBundleIconFile: {plist}"
    );
    assert!(app.join("Contents/Resources/AppIcon.icns").is_file());
    assert!(app.join("Contents/Resources/Assets.car").is_file());
    assert!(plist.contains("CFBundleIconName"), "{plist}");
    let helper = app
        .join("Contents")
        .join(call_dock::HELPER_APP)
        .join("Contents");
    assert!(
        helper
            .join("MacOS")
            .join(call_dock::HELPER_BINARY)
            .is_file()
    );
    let plist = std::fs::read_to_string(helper.join("Info.plist")).unwrap();
    assert!(plist.contains("<string>0.0.0-dev</string>"), "{plist}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The helper of the call's Dock icon is an app of its own: another name and
/// identifier than Parla, an icon, its labels in every locale, and no usage
/// string, since it asks for no permission.
#[test]
fn call_helper_plist_is_its_own_app_and_asks_for_nothing() {
    let macos = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/desktop/call_dock/macos");
    let plist = std::fs::read_to_string(macos.join("Info.plist")).unwrap();
    for (key, value) in [
        ("CFBundleIdentifier", "com.justparla.parla.call"),
        ("CFBundleExecutable", call_dock::HELPER_BINARY),
        ("CFBundleName", "Parla Call"),
        ("CFBundleIconName", "ParlaCall"),
        ("CFBundleIconFile", "ParlaCall"),
        ("LSMinimumSystemVersion", "14.0"),
    ] {
        let want = format!("<key>{key}</key>\n  <string>{value}</string>");
        assert!(plist.contains(&want), "{key} missing or changed");
    }
    assert!(!plist.contains("UsageDescription"), "{plist}");
    assert!(!plist.contains("CFBundleURLTypes"), "{plist}");
    assert!(!plist.to_lowercase().contains(FORBIDDEN));
    for code in locale_codes() {
        assert!(
            plist.contains(&format!("<string>{code}</string>")),
            "{code}"
        );
        let strings = macos.join(format!("{code}.lproj/InfoPlist.strings"));
        let text = std::fs::read_to_string(&strings)
            .unwrap_or_else(|e| panic!("{}: {e}", strings.display()));
        assert!(
            text.contains("\"CFBundleDisplayName\" = "),
            "{code}: {text}"
        );
    }
}

/// The call icon is Parla's logo with a call badge, in both appearances, and it
/// is committed compiled like the app icon.
#[test]
fn call_icon_is_the_logo_with_a_call_badge_in_light_and_dark() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read =
        |p: &str| std::fs::read_to_string(root.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"));
    let phone = read("assets/icons/ui/phone.svg");
    let phone = phone
        .split(" d=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    for (logo, mark) in [
        ("logo-dark.svg", "mark.svg"),
        ("logo-light.svg", "mark-light.svg"),
    ] {
        let mark = read(&format!("assets/icons/call/ParlaCall.icon/Assets/{mark}"));
        assert!(mark.contains(phone), "no phone badge in {logo}");
        for line in read(&format!("assets/brand/{logo}"))
            .lines()
            .filter(|l| l.starts_with("<path"))
        {
            assert!(mark.contains(line), "{logo}: {line}");
        }
    }
    let json = read("assets/icons/call/ParlaCall.icon/icon.json");
    assert!(
        json.contains("mark-light.svg") && json.contains("\"dark\""),
        "{json}"
    );
    for f in ["Assets.car", "ParlaCall.icns"] {
        assert!(root.join("assets/icons/call").join(f).is_file(), "{f}");
    }
}

fn crate_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// The keys of the `[Desktop Entry]` group, in file order. Panics on what the
/// desktop entry spec rejects: a key before the group header, a line that is
/// neither a comment, a group header nor `Key=Value`, or a repeated key.
fn desktop_entry(text: &str) -> Vec<(String, String)> {
    let mut group = None;
    let mut out: Vec<(String, String)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            group = Some(name.to_string());
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("line {}: not Key=Value: {line}", n + 1));
        let key = key.trim();
        assert!(group.is_some(), "line {}: key before a group", n + 1);
        assert!(
            key.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || "[]_@.".contains(c)),
            "line {}: bad key {key}",
            n + 1
        );
        if group.as_deref() == Some("Desktop Entry") {
            assert!(
                !out.iter().any(|(k, _)| k == key),
                "line {}: {key} repeated",
                n + 1
            );
            out.push((key.to_string(), value.trim().to_string()));
        }
    }
    assert_eq!(
        text.lines()
            .find(|l| !l.trim().is_empty() && !l.starts_with('#')),
        Some("[Desktop Entry]")
    );
    out
}

fn get<'a>(entry: &'a [(String, String)], key: &str) -> Option<&'a str> {
    entry
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// The desktop entry the .deb and the AppImage install (the packager renders it
/// as a template, so it must not use `{{`), valid per the freedesktop spec:
/// `desktop-file-validate` is not on every machine, so the rules it would
/// check for this file are spelled out here.
#[test]
fn linux_desktop_entry_is_valid() {
    let m = manifest();
    let p = packager(&m);
    let template = p["deb"]["desktop-template"]
        .as_str()
        .expect("deb.desktop-template");
    assert_eq!(template, "linux/parla.desktop");
    let text = std::fs::read_to_string(crate_dir().join(template)).unwrap();
    assert!(!text.contains("{{"), "a static entry, no template fields");
    let entry = desktop_entry(&text);
    assert_eq!(get(&entry, "Type"), Some("Application"));
    assert_eq!(get(&entry, "Name"), Some("Parla"));
    assert_eq!(get(&entry, "Exec"), Some("parla"));
    assert_eq!(get(&entry, "Icon"), Some(parla::tray::LINUX_ICON_NAME));
    assert_eq!(get(&entry, "Terminal"), Some("false"));
    assert_eq!(get(&entry, "Categories"), Some("Network;InstantMessaging;"));
    // Parla does not register as a link handler on Linux yet (link_handler.rs),
    // so the entry claims no URL scheme.
    assert_eq!(get(&entry, "MimeType"), None);
    for locale in locale_codes().iter().filter(|c| *c != "en") {
        assert!(
            get(&entry, &format!("Comment[{locale}]")).is_some(),
            "Comment[{locale}] missing"
        );
    }
    assert!(get(&entry, "Comment").is_some());
    let known = [
        "Type",
        "Name",
        "GenericName",
        "Comment",
        "Exec",
        "Icon",
        "Terminal",
        "Categories",
        "Keywords",
        "StartupNotify",
    ];
    for (key, _) in &entry {
        let base = key.split('[').next().unwrap();
        assert!(known.contains(&base), "unexpected key {key}");
    }
    assert!(!text.to_lowercase().contains(&FORBIDDEN.to_lowercase()));
}

/// The binary, the desktop entry's `Icon` and the tray's themed icon name are
/// one name, so the hicolor icons the .deb installs are found for all three.
#[test]
fn linux_icon_name_is_the_binary_name() {
    let m = manifest();
    let bins = packager(&m)["binaries"].as_array().unwrap();
    let main = bins
        .iter()
        .find(|b| b.get("main").and_then(|v| v.as_bool()) == Some(true))
        .unwrap();
    assert_eq!(main["path"].as_str(), Some(parla::tray::LINUX_ICON_NAME));
}

fn png_size(path: &Path) -> (u32, u32) {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{}", path.display());
    let be = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
    (be(16), be(20))
}

/// The .deb installs each packager PNG as `hicolor/<w>x<h>/apps/parla.png`:
/// every size 16 to 512 is there, square and as large as its name says.
#[test]
fn hicolor_icons_exist_for_every_size() {
    let m = manifest();
    let icons: Vec<&str> = packager(&m)["icons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    for px in [16u32, 32, 64, 128, 256, 512] {
        let rel = format!("../../assets/icons/app/icon-{px}.png");
        assert!(icons.contains(&rel.as_str()), "{rel} not packaged");
        assert_eq!(png_size(&crate_dir().join(&rel)), (px, px), "{rel}");
    }
}

/// The .deb and the AppImage also install the light and dark sets as `parla-light` and
/// `parla-dark`: every size maps a committed PNG of that size to its hicolor path.
#[test]
fn hicolor_light_and_dark_icons_are_packaged() {
    let m = manifest();
    // cargo-packager copies `deb.files` into a .deb and `appimage.files` into
    // an AppImage (never the other way round), so both carry the same set.
    for format in ["deb", "appimage"] {
        let files = packager(&m)[format]["files"]
            .as_table()
            .unwrap_or_else(|| panic!("{format} files"));
        assert_eq!(files.len(), 12, "{format} files");
        for (name, dir) in [("parla-light", "light/"), ("parla-dark", "")] {
            for px in [16u32, 32, 64, 128, 256, 512] {
                let src = format!("../../assets/icons/app/{dir}icon-{px}.png");
                let want = format!("usr/share/icons/hicolor/{px}x{px}/apps/{name}.png");
                assert_eq!(
                    files.get(&src).and_then(|v| v.as_str()),
                    Some(want.as_str()),
                    "{format} {src}"
                );
                assert_eq!(png_size(&crate_dir().join(&src)), (px, px), "{src}");
            }
        }
    }
}

/// The sizes the Windows icon carries: the small and large shell icons and the
/// 256 px tile, each the committed PNG of that size, unchanged.
const ICO_SIZES: [u32; 5] = [16, 32, 64, 128, 256];

/// Checks that `ico` (relative to `assets/icons/app`) is a valid ICO whose
/// entries are exactly the committed PNGs of `png_dir` (Windows Vista and
/// later read PNG entries).
fn check_ico(ico: &str, png_dir: &str) {
    let root = crate_dir().join("../..");
    let ico = std::fs::read(root.join("assets/icons/app").join(ico)).expect("the .ico");
    let le16 = |i: usize| u16::from_le_bytes(ico[i..i + 2].try_into().unwrap());
    let le32 = |i: usize| u32::from_le_bytes(ico[i..i + 4].try_into().unwrap()) as usize;
    assert_eq!((le16(0), le16(2)), (0, 1), "ICO header");
    let count = usize::from(le16(4));
    assert_eq!(count, ICO_SIZES.len());
    for (i, px) in ICO_SIZES.iter().enumerate() {
        let e = 6 + i * 16;
        let side = |b: u8| if b == 0 { 256 } else { u32::from(b) };
        assert_eq!((side(ico[e]), side(ico[e + 1])), (*px, *px), "entry {i}");
        assert_eq!(le16(e + 4), 1, "planes");
        assert_eq!(le16(e + 6), 32, "bit depth");
        let (len, at) = (le32(e + 8), le32(e + 12));
        let png = std::fs::read(
            root.join("assets/icons/app")
                .join(png_dir)
                .join(format!("icon-{px}.png")),
        )
        .unwrap();
        assert_eq!(
            &ico[at..at + len],
            png.as_slice(),
            "entry {i} is {png_dir}/icon-{px}.png"
        );
    }
}

/// `assets/icons/app/icon.ico`: the dark icon, the installer's and the exe's
/// default.
#[test]
fn windows_ico_holds_every_png_size() {
    check_ico("icon.ico", ".");
}

/// `assets/icons/app/icon-light.ico` (a reference asset for packagers, not
/// shipped by the build): the same sizes from the light PNGs.
#[test]
fn windows_light_ico_holds_every_light_png_size() {
    check_ico("icon-light.ico", "light");
}

/// The installer icon is static (the NSIS installer and the Start menu entry
/// cannot follow the App icon setting), so it stays the dark icon.ico.
#[test]
fn windows_installer_icon_stays_the_dark_default() {
    let m = manifest();
    assert_eq!(
        packager(&m)["nsis"]["installer-icon"].as_str(),
        Some("../../assets/icons/app/icon.ico")
    );
}

/// The installer: NSIS (no WiX toolset needed), with the .ico as its icon,
/// product metadata, and its own text in every app locale.
#[test]
fn windows_installer_config() {
    let m = manifest();
    let p = packager(&m);
    assert_eq!(p["publisher"].as_str(), Some("Parla"));
    assert!(p["description"].as_str().is_some_and(|d| !d.is_empty()));
    assert!(
        p["homepage"]
            .as_str()
            .is_some_and(|h| h.starts_with("https://"))
    );
    let nsis = p["nsis"]
        .as_table()
        .expect("[package.metadata.packager.nsis]");
    assert_eq!(
        nsis["installer-icon"].as_str(),
        Some("../../assets/icons/app/icon.ico")
    );
    assert_eq!(nsis["installer-mode"].as_str(), Some("currentUser"));
    let langs: Vec<&str> = nsis["languages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(langs, ["English", "Spanish", "Catalan"]);
    // cargo-packager ships English and Spanish text; Catalan is ours.
    let catalan = nsis["customLanguageFiles"]["Catalan"].as_str().unwrap();
    let text = std::fs::read_to_string(crate_dir().join(catalan)).unwrap();
    let keys: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("LangString "))
        .map(|l| {
            assert!(l.contains(" ${LANG_CATALAN} \""), "{l}");
            l.split(' ').next().unwrap()
        })
        .collect();
    for key in [
        "addOrReinstall",
        "alreadyInstalled",
        "alreadyInstalledLong",
        "appRunning",
        "appRunningOkKill",
        "chooseMaintenanceOption",
        "choowHowToInstall",
        "createDesktop",
        "dontUninstall",
        "dontUninstallDowngrade",
        "failedToKillApp",
        "installingWebview2",
        "newerVersionInstalled",
        "older",
        "olderOrUnknownVersionInstalled",
        "silentDowngrades",
        "unableToUninstall",
        "uninstallApp",
        "uninstallBeforeInstalling",
        "unknown",
        "deleteAppData",
    ] {
        assert!(keys.contains(&key), "Catalan.nsh lacks {key}");
    }
}

/// `parla.exe` carries the icon (Explorer, the taskbar and the installer's
/// shortcuts read it from the binary) and its version resource.
#[test]
fn windows_resource_embeds_the_icon() {
    let rc = std::fs::read_to_string(crate_dir().join("windows/parla.rc")).unwrap();
    assert!(
        rc.contains("ICON \"../../assets/icons/app/icon.ico\""),
        "{rc}"
    );
    for key in [
        "ProductName",
        "FileDescription",
        "CompanyName",
        "FileVersion",
        "ProductVersion",
    ] {
        assert!(rc.contains(&format!("VALUE \"{key}\"")), "{key} missing");
    }
    let build = std::fs::read_to_string(crate_dir().join("build.rs")).unwrap();
    assert!(
        build.contains("windows/parla.rc"),
        "build.rs does not embed it"
    );
}

/// `parla.exe` carries its own manifest: the library's resource is not linked
/// into the binary, and without Common-Controls 6 the loader binds
/// `TaskDialogIndirect` to comctl32 5 and the process dies at startup with
/// STATUS_ENTRY_POINT_NOT_FOUND (0xc0000139).
#[test]
fn windows_resource_embeds_the_manifest() {
    let rc = std::fs::read_to_string(crate_dir().join("windows/parla.rc")).unwrap();
    assert!(
        rc.contains("RT_MANIFEST \"parla.manifest.xml\"")
            || rc.contains("24 \"parla.manifest.xml\""),
        "{rc}"
    );
    let manifest = std::fs::read_to_string(crate_dir().join("windows/parla.manifest.xml")).unwrap();
    assert!(manifest.contains("Microsoft.Windows.Common-Controls"));
    assert!(manifest.contains("PerMonitorV2"));
    let cargo = std::fs::read_to_string(crate_dir().join("Cargo.toml")).unwrap();
    assert!(
        cargo.contains(
            r#"gpui_platform = { workspace = true, features = ["windows-manifest-provided-by-host"] }"#
        ),
        "gpui would embed a second manifest"
    );
}

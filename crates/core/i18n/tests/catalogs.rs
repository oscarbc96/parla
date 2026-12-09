use std::path::{Path, PathBuf};

use i18n::LocaleSet;
use i18n::check::{check_crate, check_workspace};

fn case(name: &str) -> Vec<String> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/catalogs")
        .join(name);
    let locales =
        LocaleSet::parse(&std::fs::read_to_string(dir.join("locales.toml")).unwrap()).unwrap();
    check_crate(&dir, &locales)
}

#[test]
fn ok_case_is_clean() {
    assert_eq!(case("ok"), Vec::<String>::new());
}

#[test]
fn a_split_catalog_is_clean() {
    assert_eq!(case("split"), Vec::<String>::new());
}

#[test]
fn missing_id() {
    assert_eq!(case("missing-id"), ["i18n/es.ftl: missing message \"b\""]);
}

#[test]
fn orphan_id() {
    assert_eq!(
        case("orphan-id"),
        ["i18n/es.ftl: message \"c\" is not in en.ftl"]
    );
}

#[test]
fn orphan_locale_file() {
    assert_eq!(
        case("orphan-locale-file"),
        ["i18n/fr.ftl: locale is not listed in locales.toml"]
    );
}

#[test]
fn missing_locale_file() {
    assert_eq!(
        case("missing-locale-file"),
        ["i18n/es.ftl: file is missing"]
    );
}

#[test]
fn unknown_variable() {
    assert_eq!(
        case("unknown-variable"),
        ["i18n/es.ftl: message \"a\" uses unknown variable \"$who\""]
    );
}

#[test]
fn parse_error() {
    let errs = case("parse-error");
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert!(
        errs[0].starts_with("i18n/es.ftl: parse error at line 1: "),
        "{errs:?}"
    );
}

#[test]
fn missing_attribute() {
    assert_eq!(
        case("missing-attribute"),
        ["i18n/es.ftl: message \"a\" is missing attribute \".title\""]
    );
}

#[test]
fn unknown_t_id() {
    assert_eq!(
        case("unknown-t-id"),
        ["src/lib.rs: t! id \"nope\" is not in en.ftl"]
    );
}

#[test]
fn unused_id() {
    assert_eq!(
        case("unused-id"),
        ["i18n/en.ftl: message \"spare\" is never used (add it to `# unused-ok:` if intended)"]
    );
}

#[test]
fn unused_ok_silences_unused() {
    assert_eq!(case("unused-ok"), Vec::<String>::new());
}

#[test]
fn real_workspace_is_complete() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    // The scan must not silently lose the app crate.
    assert!(
        root.join("apps/desktop/i18n").is_dir()
            && root.join("crates/desktop/components/i18n").is_dir(),
        "expected apps/desktop/i18n and crates/desktop/components/i18n under {}",
        root.display()
    );
    let errs = check_workspace(&root);
    assert!(errs.is_empty(), "{}", errs.join("\n"));
}

#[test]
fn a_localized_text_counts_as_a_use() {
    assert_eq!(case("localized-text"), Vec::<String>::new());
}

#[test]
fn a_split_catalog_is_found_by_the_workspace_scan() {
    let root = std::env::temp_dir().join(format!("parla-i18n-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let krate = root.join("crates/x");
    std::fs::create_dir_all(krate.join("i18n")).unwrap();
    std::fs::create_dir_all(krate.join("src")).unwrap();
    std::fs::create_dir_all(root.join("i18n")).unwrap();
    std::fs::write(
        root.join("i18n/locales.toml"),
        "source = \"en\"\n\n[[locales]]\ncode = \"en\"\nname = \"English\"\n\n[[locales]]\ncode = \"es\"\nname = \"Espanol\"\n",
    )
    .unwrap();
    std::fs::write(krate.join("i18n/en.app.ftl"), "hello = Hello\n").unwrap();
    std::fs::write(krate.join("i18n/es.app.ftl"), "").unwrap();
    std::fs::write(
        krate.join("src/lib.rs"),
        "i18n::namespace!(\"x\");\nfn f() { t!(cx, \"hello\"); }\n",
    )
    .unwrap();
    let errs = check_workspace(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(errs, ["crates/x/i18n/es.ftl: missing message \"hello\""]);
}

#[test]
fn another_crate_using_the_namespace_counts_and_is_checked() {
    let root = std::env::temp_dir().join(format!("parla-i18n-foreign-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let owner = root.join("apps/app");
    let user = root.join("crates/window");
    for d in [
        owner.join("i18n"),
        owner.join("src"),
        user.join("src"),
        root.join("i18n"),
    ] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(
        root.join("i18n/locales.toml"),
        "source = \"en\"\n\n[[locales]]\ncode = \"en\"\nname = \"English\"\n",
    )
    .unwrap();
    std::fs::write(
        owner.join("i18n/en.app.ftl"),
        "own = Own\nshared = Shared\nnamed = Named\nspare = Spare\n",
    )
    .unwrap();
    std::fs::write(
        owner.join("src/lib.rs"),
        "i18n::namespace!(\"app\");\nfn f() { t!(cx, \"own\"); }\n",
    )
    .unwrap();
    std::fs::write(
        user.join("src/lib.rs"),
        "macro_rules! t { ($cx:expr, $id:literal) => { ($cx).localizer().format(\"app\", $id, None) }; }\n\
         fn g() { t!(cx, \"shared\"); t!(cx, \"nope\"); l.format(\"app\", \"named\", None); }\n",
    )
    .unwrap();
    let errs = check_workspace(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        errs,
        [
            "apps/app/i18n/en.ftl: message \"spare\" is never used (add it to `# unused-ok:` if intended)",
            "crates/window/src/lib.rs: t! id \"nope\" is not in en.ftl",
        ]
    );
}

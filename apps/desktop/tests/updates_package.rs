use std::io::Cursor;

use parla::updates::ReleaseAsset;
use parla::updates::package::{
    DESKTOP_TAG_PREFIX, DOWNLOAD_PREFIX, UpdatePackage, VerifyError, desktop_tag,
    desktop_tag_version, package_for, package_for_arch, release_download_url, trusted_comment,
    update_public_key, verify, verify_file,
};

fn version() -> semver::Version {
    semver::Version::parse("0.6.0").unwrap()
}

const TAG: &str = "desktop-v0.6.0";
const DMG: &str = "Parla-0.6.0-macos-universal.dmg";
const SIG: &str = "Parla-0.6.0-macos-universal.dmg.minisig";

fn asset(name: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.to_string(),
        browser_download_url: format!("{DOWNLOAD_PREFIX}{TAG}/{name}"),
        size: 42,
    }
}

fn assets() -> Vec<ReleaseAsset> {
    vec![
        asset("Parla-0.6.0-linux-x86_64.tar.gz"),
        asset(DMG),
        asset("SHA256SUMS"),
        asset(SIG),
    ]
}

fn package() -> UpdatePackage {
    package_for(&version(), TAG, &assets()).expect("package")
}

#[test]
fn picks_the_dmg_and_signature() {
    let pkg = package();
    assert_eq!(pkg.dmg.name, DMG);
    assert_eq!(pkg.signature.name, SIG);
    assert_eq!(pkg.tag, TAG);
    assert_eq!(pkg.version, version());
    assert_eq!(pkg.dmg.size, 42);
    assert_eq!(
        pkg.dmg.url.as_str(),
        format!("{DOWNLOAD_PREFIX}{TAG}/{DMG}")
    );
}

#[test]
fn ignores_other_assets() {
    let only_others = vec![
        asset("Parla-0.6.0-macos-universal.zip"),
        asset("Parla-0.5.0-macos-universal.dmg"),
        asset("Parla-0.5.0-macos-universal.dmg.minisig"),
    ];
    assert!(package_for(&version(), TAG, &only_others).is_none());
}

#[test]
fn none_when_signature_missing() {
    let list: Vec<_> = assets().into_iter().filter(|a| a.name != SIG).collect();
    assert!(package_for(&version(), TAG, &list).is_none());
}

#[test]
fn rejects_other_host_or_other_tag() {
    let mut list = assets();
    for a in &mut list {
        if a.name == DMG {
            a.browser_download_url = format!("https://evil.example/releases/download/{TAG}/{DMG}");
        }
    }
    assert!(package_for(&version(), TAG, &list).is_none());

    let mut list = assets();
    for a in &mut list {
        if a.name == SIG {
            a.browser_download_url = format!("{DOWNLOAD_PREFIX}desktop-v0.5.0/{SIG}");
        }
    }
    assert!(package_for(&version(), TAG, &list).is_none());
}

#[test]
fn desktop_tag_carries_its_version() {
    assert_eq!(desktop_tag_version("desktop-v0.6.0"), Some(version()));
}

#[test]
fn legacy_client_tags_still_name_their_version_but_v_tags_do_not() {
    assert_eq!(desktop_tag_version("client-v0.6.0"), Some(version()));
    // `v0.0.7` and older predate the component tags and are never updates.
    assert_eq!(desktop_tag_version("v0.6.0"), None);
}

#[test]
fn other_tags_are_not_client_releases() {
    for tag in [
        "client-plugin-giphy-v1.0.0",
        "giphy-v1.0.0",
        "client-plugins-index",
        "nightly",
        "desktop-v",
        "client-v",
        "v",
        "0.6.0",
        "desktop-0.6.0",
        "vv0.6.0",
        "desktop-vv0.6.0",
        "client-vv0.6.0",
        "plugin-v1.0.0",
    ] {
        assert_eq!(desktop_tag_version(tag), None, "{tag}");
    }
}

#[test]
fn new_desktop_tags_use_the_one_prefix() {
    assert_eq!(DESKTOP_TAG_PREFIX, "desktop-v");
    assert_eq!(
        desktop_tag(&version()),
        format!("{DESKTOP_TAG_PREFIX}0.6.0")
    );
    assert_eq!(
        desktop_tag_version(&desktop_tag(&version())),
        Some(version())
    );
}

#[test]
fn plugin_packages_download_from_the_client_release() {
    assert_eq!(
        release_download_url("0.6.0", "giphy.wasm"),
        format!("{DOWNLOAD_PREFIX}{DESKTOP_TAG_PREFIX}0.6.0/giphy.wasm")
    );
}

fn assets_under(tag: &str) -> Vec<ReleaseAsset> {
    let mut list = assets();
    for a in &mut list {
        a.browser_download_url = format!("{DOWNLOAD_PREFIX}{tag}/{}", a.name);
    }
    list
}

#[test]
fn assets_must_sit_under_the_release_own_tag() {
    assert!(package_for(&version(), TAG, &assets_under("v0.6.0")).is_none());
}

#[test]
fn no_package_for_a_tag_that_is_not_this_client_version() {
    for tag in [
        "client-plugin-giphy-v0.6.0",
        "v0.6.0",
        "desktop-v0.5.0",
        "desktop-v0.7.0",
    ] {
        assert!(
            package_for(&version(), tag, &assets_under(tag)).is_none(),
            "{tag}"
        );
    }
}

struct Keys {
    pk: String,
    sk: minisign::SecretKey,
    pkey: minisign::PublicKey,
}

fn keys() -> Keys {
    let kp =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519).unwrap();
    Keys {
        pk: kp.pk.to_base64(),
        sk: kp.sk,
        pkey: kp.pk,
    }
}

fn sign(k: &Keys, data: &[u8], comment: &str) -> String {
    minisign::sign(Some(&k.pkey), &k.sk, Cursor::new(data), Some(comment), None)
        .unwrap()
        .into_string()
}

const BYTES: &[u8] = b"pretend this is a disk image";

#[test]
fn good_signature_accepted() {
    let k = keys();
    let pkg = package();
    let sig = sign(&k, BYTES, &trusted_comment(&version(), DMG));
    assert_eq!(verify(&pkg, BYTES, &sig, &k.pk), Ok(()));
}

#[test]
fn good_signature_accepted_from_a_file() {
    let k = keys();
    let pkg = package();
    let sig = sign(&k, BYTES, &trusted_comment(&version(), DMG));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(DMG);
    std::fs::write(&path, BYTES).unwrap();
    assert_eq!(verify_file(&pkg, &path, &sig, &k.pk), Ok(()));
    std::fs::write(&path, b"tampered").unwrap();
    assert_eq!(
        verify_file(&pkg, &path, &sig, &k.pk),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn wrong_key_rejected() {
    let k = keys();
    let other = keys();
    let pkg = package();
    let sig = sign(&k, BYTES, &trusted_comment(&version(), DMG));
    assert!(verify(&pkg, BYTES, &sig, &other.pk).is_err());
    assert_eq!(
        verify(&pkg, BYTES, &sig, "not a key"),
        Err(VerifyError::BadKey)
    );
}

#[test]
fn flipped_byte_rejected() {
    let k = keys();
    let pkg = package();
    let sig = sign(&k, BYTES, &trusted_comment(&version(), DMG));
    let mut bad = BYTES.to_vec();
    bad[3] ^= 1;
    assert_eq!(
        verify(&pkg, &bad, &sig, &k.pk),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn trusted_comment_for_another_version_rejected() {
    let k = keys();
    let pkg = package();
    let other = semver::Version::parse("0.5.0").unwrap();
    let sig = sign(&k, BYTES, &trusted_comment(&other, DMG));
    assert_eq!(
        verify(&pkg, BYTES, &sig, &k.pk),
        Err(VerifyError::WrongTrustedComment)
    );
}

#[test]
fn trusted_comment_for_another_file_rejected() {
    let k = keys();
    let pkg = package();
    let sig = sign(
        &k,
        BYTES,
        &trusted_comment(&version(), "Parla-0.6.0-macos-arm64.dmg"),
    );
    assert_eq!(
        verify(&pkg, BYTES, &sig, &k.pk),
        Err(VerifyError::WrongTrustedComment)
    );
}

#[test]
fn edited_trusted_comment_rejected() {
    let k = keys();
    let pkg = package();
    let good = trusted_comment(&version(), DMG);
    let sig = sign(
        &k,
        BYTES,
        &trusted_comment(&semver::Version::parse("0.5.0").unwrap(), DMG),
    );
    let edited = sig.replace(
        &trusted_comment(&semver::Version::parse("0.5.0").unwrap(), DMG),
        &good,
    );
    assert_ne!(edited, sig);
    assert_eq!(
        verify(&pkg, BYTES, &edited, &k.pk),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn trusted_comment_format() {
    assert_eq!(
        trusted_comment(&version(), DMG),
        format!("parla 0.6.0 {DMG}")
    );
}

#[test]
fn public_key_unset_in_tests() {
    assert_eq!(update_public_key(), None);
}

fn arch_assets() -> Vec<ReleaseAsset> {
    let mut list = assets();
    for variant in ["arm64", "x86_64"] {
        list.push(asset(&format!("Parla-0.6.0-macos-{variant}.dmg")));
        list.push(asset(&format!("Parla-0.6.0-macos-{variant}.dmg.minisig")));
    }
    list
}

#[test]
fn picks_the_dmg_and_signature_of_the_running_architecture() {
    for (arch, variant) in [("aarch64", "arm64"), ("x86_64", "x86_64")] {
        let pkg = package_for_arch(&version(), TAG, &arch_assets(), arch).expect("package");
        assert_eq!(
            pkg.dmg.name,
            format!("Parla-0.6.0-macos-{variant}.dmg"),
            "{arch}"
        );
        assert_eq!(
            pkg.signature.name,
            format!("{}.minisig", pkg.dmg.name),
            "{arch}"
        );
        assert_eq!(
            pkg.dmg.url.as_str(),
            format!("{DOWNLOAD_PREFIX}{TAG}/{}", pkg.dmg.name)
        );
    }
}

#[test]
fn falls_back_to_universal_when_the_architecture_asset_is_missing() {
    for arch in ["aarch64", "x86_64"] {
        let pkg = package_for_arch(&version(), TAG, &assets(), arch).expect("package");
        assert_eq!(pkg.dmg.name, DMG, "{arch}");
        assert_eq!(pkg.signature.name, SIG, "{arch}");
    }
}

#[test]
fn falls_back_to_universal_when_only_the_architecture_signature_is_missing() {
    // The signature must match the dmg it is offered with: never the arm64
    // dmg with the universal signature.
    let list: Vec<_> = arch_assets()
        .into_iter()
        .filter(|a| a.name != "Parla-0.6.0-macos-arm64.dmg.minisig")
        .collect();
    let pkg = package_for_arch(&version(), TAG, &list, "aarch64").expect("package");
    assert_eq!(pkg.dmg.name, DMG);
    assert_eq!(pkg.signature.name, SIG);
    // The other architecture still gets its own.
    let intel = package_for_arch(&version(), TAG, &list, "x86_64").expect("package");
    assert_eq!(intel.dmg.name, "Parla-0.6.0-macos-x86_64.dmg");
    assert_eq!(intel.signature.name, "Parla-0.6.0-macos-x86_64.dmg.minisig");
}

#[test]
fn an_unknown_architecture_takes_the_universal_dmg() {
    let pkg = package_for_arch(&version(), TAG, &arch_assets(), "riscv64").expect("package");
    assert_eq!(pkg.dmg.name, DMG);
}

#[test]
fn none_when_neither_the_architecture_nor_the_universal_package_is_complete() {
    let list: Vec<_> = arch_assets()
        .into_iter()
        .filter(|a| a.name != SIG && a.name != "Parla-0.6.0-macos-arm64.dmg.minisig")
        .collect();
    assert!(package_for_arch(&version(), TAG, &list, "aarch64").is_none());
}

#[test]
fn an_architecture_asset_from_another_host_falls_back_to_universal() {
    let mut list = arch_assets();
    for a in &mut list {
        if a.name == "Parla-0.6.0-macos-arm64.dmg" {
            a.browser_download_url =
                format!("https://evil.example/releases/download/{TAG}/{}", a.name);
        }
    }
    let pkg = package_for_arch(&version(), TAG, &list, "aarch64").expect("package");
    assert_eq!(pkg.dmg.name, DMG);
}

#[test]
fn the_signed_trusted_comment_must_name_the_chosen_dmg() {
    // A signature made for the universal dmg does not verify the arm64 one.
    let pkg = package_for_arch(&version(), TAG, &arch_assets(), "aarch64").expect("package");
    assert_eq!(
        trusted_comment(&pkg.version, &pkg.dmg.name),
        "parla 0.6.0 Parla-0.6.0-macos-arm64.dmg"
    );
}

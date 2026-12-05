//! The update package of a release and its signature check (pure, no UI).

use std::io::Read as _;
use std::path::Path;

use super::ReleaseAsset;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: url::Url,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatePackage {
    pub version: semver::Version,
    pub tag: String,
    pub dmg: Asset,
    pub signature: Asset,
}

pub const DOWNLOAD_PREFIX: &str = "https://github.com/oscarbc96/parla/releases/download/";

/// The prefix of the app's own release tags (`desktop-v0.6.0`). Plugin
/// releases use other tags (`client-plugin-<id>-v1.0.0`), so they never count
/// as an app update.
pub const DESKTOP_TAG_PREFIX: &str = "desktop-v";

/// Prefixes the app's release tags used before `desktop-v`, still accepted
/// when reading a tag: `client-v0.0.8`, and `v0.0.7` before that.
pub const LEGACY_TAG_PREFIXES: [&str; 2] = ["client-v", "v"];

/// `tag` without its app release prefix (`desktop-v`, `client-v` or `v`).
pub fn strip_tag_prefix(tag: &str) -> Option<&str> {
    std::iter::once(DESKTOP_TAG_PREFIX)
        .chain(LEGACY_TAG_PREFIXES)
        .find_map(|prefix| tag.strip_prefix(prefix))
}

/// The release tag of app `version`.
pub fn desktop_tag(version: &semver::Version) -> String {
    format!("{DESKTOP_TAG_PREFIX}{version}")
}

/// The app version an app release tag names; `None` for any other tag.
pub fn desktop_tag_version(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(strip_tag_prefix(tag)?).ok()
}

/// Where `file` is published in the release of app `app_version`.
pub fn release_download_url(app_version: &str, file: &str) -> String {
    format!("{DOWNLOAD_PREFIX}{DESKTOP_TAG_PREFIX}{app_version}/{file}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    BadKey,
    BadSignature,
    WrongTrustedComment,
    Invalid,
}

/// The macOS download variant for a Rust `std::env::consts::ARCH` value:
/// the name part of `Parla-<version>-macos-<variant>.dmg`. `None` for an
/// architecture with no dedicated download (it takes the universal one).
pub fn macos_variant(arch: &str) -> Option<&'static str> {
    match arch {
        "aarch64" => Some("arm64"),
        "x86_64" => Some("x86_64"),
        _ => None,
    }
}

/// The update package of the release `tag` for the running architecture.
pub fn package_for(
    version: &semver::Version,
    tag: &str,
    assets: &[ReleaseAsset],
) -> Option<UpdatePackage> {
    package_for_arch(version, tag, assets, std::env::consts::ARCH)
}

/// Like [`package_for`] for an explicit `arch` (a `std::env::consts::ARCH`
/// value). Picks the dmg built for `arch` with its own signature, and falls
/// back to the universal dmg and its signature when either of the pair is
/// missing or not hosted by the release, so a signature is never paired with
/// a dmg it does not cover.
pub fn package_for_arch(
    version: &semver::Version,
    tag: &str,
    assets: &[ReleaseAsset],
    arch: &str,
) -> Option<UpdatePackage> {
    if desktop_tag_version(tag).as_ref() != Some(version) {
        return None;
    }
    let prefix = format!("{DOWNLOAD_PREFIX}{tag}/");
    let pick = |name: &str| -> Option<Asset> {
        let a = assets.iter().find(|a| a.name == name)?;
        if !a.browser_download_url.starts_with(&prefix) {
            return None;
        }
        let url = url::Url::parse(&a.browser_download_url).ok()?;
        Some(Asset {
            name: a.name.clone(),
            url,
            size: a.size,
        })
    };
    let pair = |variant: &str| -> Option<(Asset, Asset)> {
        let dmg_name = format!("Parla-{version}-macos-{variant}.dmg");
        let signature = pick(&format!("{dmg_name}.minisig"))?;
        Some((pick(&dmg_name)?, signature))
    };
    let (dmg, signature) = macos_variant(arch)
        .and_then(pair)
        .or_else(|| pair("universal"))?;
    Some(UpdatePackage {
        version: version.clone(),
        tag: tag.to_string(),
        dmg,
        signature,
    })
}

/// The release signing public key (base64 line of `minisign.pub`), baked in
/// at build time from `PARLA_UPDATE_PUBLIC_KEY`; `None` in builds without one.
pub fn update_public_key() -> Option<&'static str> {
    option_env!("PARLA_UPDATE_PUBLIC_KEY")
        .map(str::trim)
        .filter(|k| !k.is_empty())
}

/// The trusted comment the release signs into each signature.
pub fn trusted_comment(version: &semver::Version, dmg_name: &str) -> String {
    format!("parla {version} {dmg_name}")
}

fn check(
    pkg: &UpdatePackage,
    minisig: &str,
    public_key: &str,
    feed: impl FnOnce(&mut minisign_verify::StreamVerifier<'_>) -> std::io::Result<()>,
) -> Result<(), VerifyError> {
    let key = minisign_verify::PublicKey::from_base64(public_key.trim())
        .map_err(|_| VerifyError::BadKey)?;
    let sig = minisign_verify::Signature::decode(minisig).map_err(|_| VerifyError::Invalid)?;
    let mut stream = key.verify_stream(&sig).map_err(|e| match e {
        minisign_verify::Error::UnexpectedKeyId => VerifyError::BadSignature,
        _ => VerifyError::Invalid,
    })?;
    feed(&mut stream).map_err(|_| VerifyError::Invalid)?;
    stream.finalize().map_err(|_| VerifyError::BadSignature)?;
    if sig.trusted_comment() != trusted_comment(&pkg.version, &pkg.dmg.name) {
        return Err(VerifyError::WrongTrustedComment);
    }
    Ok(())
}

/// Verifies `dmg_bytes` against the minisign signature text and key, and that
/// the signed trusted comment names this package.
pub fn verify(
    pkg: &UpdatePackage,
    dmg_bytes: &[u8],
    minisig: &str,
    public_key: &str,
) -> Result<(), VerifyError> {
    check(pkg, minisig, public_key, |s| {
        s.update(dmg_bytes);
        Ok(())
    })
}

/// Like [`verify`], streaming the file from disk in chunks.
pub fn verify_file(
    pkg: &UpdatePackage,
    dmg_path: &Path,
    minisig: &str,
    public_key: &str,
) -> Result<(), VerifyError> {
    check(pkg, minisig, public_key, |s| {
        let mut f = std::fs::File::open(dmg_path)?;
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            s.update(&buf[..n]);
        }
    })
}

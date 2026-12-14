//! The signed index of official client plugins.
//!
//! `release-client-plugin.yml` publishes `index.json` and its minisign
//! signature `index.json.minisig` on the permanent release
//! `client-plugins-index` (`scripts/client-plugin-index.ts` writes both).
//! The signature's trusted comment is `parla-client-plugin-index <sequence>`
//! and must name the JSON's own `sequence`, so an old signed index cannot be
//! replayed under a newer number. A sequence lower than the last one this
//! app accepted is refused (rollback).
//!
//! Pure: parsing, verification and selection only. Fetching, the on-disk
//! cache and the install live in [`super::manager`].

use std::collections::BTreeMap;

use semver::Version;
use serde::Deserialize;
use settings::PluginChannel;

/// The release that holds the index.
pub const INDEX_TAG: &str = "client-plugins-index";
pub const INDEX_FILE: &str = "index.json";
pub const SIG_FILE: &str = "index.json.minisig";
/// The schema this app reads.
pub const SCHEMA: u64 = 1;

/// The index's public keys (base64 lines of `minisign.pub`), `;`-separated
/// so a key can rotate; baked in from `PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY`.
/// Empty in builds without one: such a build has no index.
pub fn public_keys() -> Vec<String> {
    split_keys(option_env!("PARLA_CLIENT_PLUGIN_INDEX_PUBLIC_KEY").unwrap_or(""))
}

/// `a; b;` as `["a", "b"]`.
pub fn split_keys(keys: &str) -> Vec<String> {
    keys.split(';')
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Where `file` of the index release is downloaded from.
pub fn index_url(file: &str) -> String {
    format!("{}{INDEX_TAG}/{file}", app_core::release::DOWNLOAD_PREFIX)
}

/// The first word of the index signature's trusted comment.
const TRUSTED_COMMENT_TAG: &str = "parla-client-plugin-index";

/// The trusted comment the index signature carries: the tag, a space and
/// the sequence (a wire format, not text for people).
pub fn trusted_comment(sequence: u64) -> String {
    [TRUSTED_COMMENT_TAG, &sequence.to_string()].join(" ")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IndexError {
    #[error("no public key")]
    NoKey,
    #[error("bad public key")]
    BadKey,
    #[error("bad signature")]
    BadSignature,
    #[error("wrong trusted comment")]
    WrongTrustedComment,
    #[error("malformed index")]
    Malformed,
    #[error("unsupported schema")]
    Schema,
    #[error("sequence lower than the last accepted")]
    Rollback,
}

/// One released package of a plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub version: Version,
    /// `client-plugin-<id>-v<version>`.
    pub tag: String,
    /// The `.parlaclientplugin` asset name on that release.
    pub file: String,
    pub sha256: [u8; 32],
    pub size: u64,
    /// `(major, minor)` of the plugin API.
    pub api: (u16, u16),
    pub min_app: Option<Version>,
    /// The package's `plugin.toml`, verbatim.
    pub manifest: String,
}

impl Entry {
    /// Where the package is downloaded from: its own plugin release.
    pub fn url(&self) -> String {
        format!(
            "{}{}/{}",
            app_core::release::DOWNLOAD_PREFIX,
            self.tag,
            self.file
        )
    }
}

/// A blocked plugin release: `version` absent blocks every version of `id`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocked {
    pub id: String,
    pub version: Option<Version>,
    /// Why, in the index's words (English); empty when it gives none.
    pub reason: String,
    /// The advisory to link: an `https` URL only.
    pub advisory: Option<String>,
    /// Flagged malicious.
    pub malicious: bool,
}

impl Blocked {
    /// Whether this block names `id` at `version` (`None`: a version that
    /// is not semver, which only a block of every version names).
    pub fn names(&self, id: &str, version: Option<&Version>) -> bool {
        self.id == id
            && match &self.version {
                None => true,
                Some(blocked) => version == Some(blocked),
            }
    }
}

/// A verified index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub sequence: u64,
    /// Valid entries per plugin id; a malformed entry is dropped.
    pub plugins: BTreeMap<String, Vec<Entry>>,
    /// Valid prerelease entries per plugin id (`X.Y.Z-<pre>` only).
    pub prereleases: BTreeMap<String, Vec<Entry>>,
    pub blocked: Vec<Blocked>,
    /// When the signed list stops being fresh; `None` (an index from before
    /// the field existed) never expires.
    pub expires: Option<jiff::Timestamp>,
}

impl Index {
    /// Whether the index is past its `expires` at `now`. An expired index
    /// still blocks plugins; it only stops installs and updates.
    pub fn expired_at(&self, now: jiff::Timestamp) -> bool {
        self.expires.is_some_and(|e| now > e)
    }

    /// The block naming `id` at `version`, if any; a malicious one wins
    /// over another.
    pub fn block_for(&self, id: &str, version: Option<&Version>) -> Option<&Blocked> {
        let mut named = self.blocked.iter().filter(|b| b.names(id, version));
        let first = named.next()?;
        if first.malicious {
            return Some(first);
        }
        Some(named.find(|b| b.malicious).unwrap_or(first))
    }
}

#[derive(Deserialize)]
struct RawIndex {
    schema: u64,
    sequence: u64,
    #[serde(default)]
    plugins: BTreeMap<String, Vec<serde_json::Value>>,
    #[serde(default)]
    prereleases: BTreeMap<String, Vec<serde_json::Value>>,
    #[serde(default)]
    blocked: Vec<serde_json::Value>,
    /// Absent: `None`. Present, it must be a string (a `null` is refused).
    #[serde(default, deserialize_with = "present")]
    expires: Option<serde_json::Value>,
}

/// Keeps a present field, `null` included, as `Some`.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}

#[derive(Deserialize)]
struct RawEntry {
    version: String,
    tag: String,
    file: String,
    sha256: String,
    #[serde(default)]
    size: u64,
    api: String,
    #[serde(default)]
    min_app: Option<String>,
    #[serde(default)]
    manifest: String,
}

#[derive(Deserialize)]
struct RawBlocked {
    id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    advisory: Option<String>,
    #[serde(default)]
    malicious: bool,
}

/// Parses `index.json` without checking a signature. Entries that do not
/// hold together (tag, version, file, checksum, api) are dropped, so one bad
/// entry does not hide the others.
pub fn parse(bytes: &[u8]) -> Result<Index, IndexError> {
    let raw: RawIndex = serde_json::from_slice(bytes).map_err(|_| IndexError::Malformed)?;
    if raw.schema != SCHEMA {
        return Err(IndexError::Schema);
    }
    // Signed data: a present but unreadable `expires` voids the index.
    let expires = match raw.expires {
        None => None,
        Some(serde_json::Value::String(s)) => Some(
            s.parse::<jiff::Timestamp>()
                .map_err(|_| IndexError::Malformed)?,
        ),
        Some(_) => return Err(IndexError::Malformed),
    };
    let plugins = entries(raw.plugins, false);
    let prereleases = entries(raw.prereleases, true);
    let blocked = raw
        .blocked
        .into_iter()
        .filter_map(|v| serde_json::from_value::<RawBlocked>(v).ok())
        .filter_map(|b| {
            let version = match b.version {
                Some(v) => Some(Version::parse(&v).ok()?),
                None => None,
            };
            let advisory = b
                .advisory
                .filter(|a| a.starts_with("https://") && a.len() > 8);
            Some(Blocked {
                id: b.id,
                version,
                reason: b.reason,
                advisory,
                malicious: b.malicious,
            })
        })
        .collect();
    Ok(Index {
        sequence: raw.sequence,
        plugins,
        prereleases,
        blocked,
        expires,
    })
}

/// Valid entries per id. `prerelease` says which map this is: a version of
/// the other kind is dropped, so a mis-indexed beta never reaches stable
/// users.
fn entries(
    raw: BTreeMap<String, Vec<serde_json::Value>>,
    prerelease: bool,
) -> BTreeMap<String, Vec<Entry>> {
    raw.into_iter()
        .map(|(id, rows)| {
            let valid = rows
                .into_iter()
                .filter_map(|v| serde_json::from_value::<RawEntry>(v).ok())
                .filter_map(|e| entry(&id, e))
                .filter(|e| e.version.pre.is_empty() != prerelease)
                .collect();
            (id, valid)
        })
        .collect()
}

fn entry(id: &str, e: RawEntry) -> Option<Entry> {
    let version = Version::parse(&e.version).ok()?;
    if tag_version(id, &e.tag)? != version {
        return None;
    }
    if e.file.is_empty()
        || e.file.contains(['/', '\\'])
        || e.file.starts_with('.')
        || !e.file.ends_with(".parlaclientplugin")
    {
        return None;
    }
    let min_app = match e.min_app {
        Some(v) => Some(Version::parse(&v).ok()?),
        None => None,
    };
    Some(Entry {
        version,
        tag: e.tag,
        file: e.file,
        sha256: parse_sha256(&e.sha256)?,
        size: e.size,
        api: parse_api(&e.api)?,
        min_app,
        manifest: e.manifest,
    })
}

/// The version a `client-plugin-<id>-v<semver>` tag names, for this `id`.
pub fn tag_version(id: &str, tag: &str) -> Option<Version> {
    let rest = tag.strip_prefix("client-plugin-")?.strip_prefix(id)?;
    let v = rest.strip_prefix("-v")?;
    // Build metadata is not part of a tag.
    if v.contains('+') {
        return None;
    }
    Version::parse(v).ok()
}

/// `"major.minor"` as numbers.
pub fn parse_api(api: &str) -> Option<(u16, u16)> {
    let (a, b) = api.split_once('.')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    if !digits(a) || !digits(b) {
        return None;
    }
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// 64 hex digits as bytes.
pub fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Verifies `bytes` against `minisig` with any of `keys`, checks that the
/// trusted comment names the JSON's own sequence and parses the index.
pub fn verify(bytes: &[u8], minisig: &str, keys: &[String]) -> Result<Index, IndexError> {
    if keys.is_empty() {
        return Err(IndexError::NoKey);
    }
    let sig = minisign_verify::Signature::decode(minisig).map_err(|_| IndexError::BadSignature)?;
    let mut last = IndexError::BadKey;
    let mut verified = false;
    for key in keys {
        let Ok(key) = minisign_verify::PublicKey::from_base64(key.trim()) else {
            continue;
        };
        match key.verify(bytes, &sig, false) {
            Ok(()) => {
                verified = true;
                break;
            }
            Err(_) => last = IndexError::BadSignature,
        }
    }
    if !verified {
        return Err(last);
    }
    let index = parse(bytes)?;
    if sig.trusted_comment() != trusted_comment(index.sequence) {
        return Err(IndexError::WrongTrustedComment);
    }
    Ok(index)
}

/// Refuses an index older than the last accepted one. The same sequence is
/// fine (the same index fetched again).
pub fn accept(index: &Index, last_sequence: Option<u64>) -> Result<(), IndexError> {
    match last_sequence {
        Some(last) if index.sequence < last => Err(IndexError::Rollback),
        _ => Ok(()),
    }
}

/// The entries of `id` this app can run and that are not blocked: stable
/// ones, plus prereleases when `with_prereleases`. Unordered.
fn candidates<'a>(
    index: &'a Index,
    id: &str,
    app_version: &Version,
    supports: impl Fn((u16, u16)) -> bool,
    with_prereleases: bool,
) -> Vec<&'a Entry> {
    let stable = index.plugins.get(id).into_iter().flatten();
    let betas = index
        .prereleases
        .get(id)
        .filter(|_| with_prereleases)
        .into_iter()
        .flatten();
    stable
        .chain(betas)
        .filter(|e| supports(e.api))
        .filter(|e| e.min_app.as_ref().is_none_or(|min| min <= app_version))
        .filter(|e| !index.blocked.iter().any(|b| b.names(id, Some(&e.version))))
        .collect()
}

/// The entry to install for `id`. Candidates are its stable entries, plus
/// its prereleases on the beta channel; those the host cannot run, whose
/// `min_app` this app does not meet or that are blocked are left out. With a
/// `pin` (whatever the channel, prereleases included) only that exact
/// version qualifies; without, the newest does.
pub fn select<'a>(
    index: &'a Index,
    id: &str,
    app_version: &Version,
    supports: impl Fn((u16, u16)) -> bool,
    channel: PluginChannel,
    pin: Option<&Version>,
) -> Option<&'a Entry> {
    let with_prereleases = channel == PluginChannel::Beta || pin.is_some();
    let mut found = candidates(index, id, app_version, supports, with_prereleases).into_iter();
    match pin {
        Some(pin) => found.find(|e| e.version == *pin),
        None => found.max_by(|a, b| a.version.cmp(&b.version)),
    }
}

/// What the version picker lists for `id`: the runnable, unblocked entries
/// of `channel`, newest first.
pub fn versions<'a>(
    index: &'a Index,
    id: &str,
    app_version: &Version,
    supports: impl Fn((u16, u16)) -> bool,
    channel: PluginChannel,
) -> Vec<&'a Entry> {
    let mut list = candidates(
        index,
        id,
        app_version,
        supports,
        channel == PluginChannel::Beta,
    );
    list.sort_by(|a, b| b.version.cmp(&a.version));
    list
}

/// One package of the packer's local, unsigned `index.json`
/// (`mise run client-plugins:package`), read by debug builds from
/// `PARLA_OFFICIAL_CLIENT_PLUGINS_DIR`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalEntry {
    pub id: String,
    pub version: Version,
    pub file: String,
    pub sha256: [u8; 32],
}

#[derive(Deserialize)]
struct RawLocal {
    id: String,
    version: String,
    file: String,
    sha256: String,
}

/// Parses the packer's local `index.json`; malformed rows are dropped.
pub fn parse_local(bytes: &[u8]) -> Vec<LocalEntry> {
    let Ok(rows) = serde_json::from_slice::<Vec<serde_json::Value>>(bytes) else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|v| serde_json::from_value::<RawLocal>(v).ok())
        .filter_map(|r| {
            if r.file.contains(['/', '\\']) || r.file.starts_with('.') {
                return None;
            }
            Some(LocalEntry {
                version: Version::parse(&r.version).ok()?,
                sha256: parse_sha256(&r.sha256)?,
                id: r.id,
                file: r.file,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Keys {
        pk: String,
        sk: minisign::SecretKey,
        pkey: minisign::PublicKey,
    }

    fn keys() -> Keys {
        let kp = minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
            .unwrap();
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

    const SHA: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    fn entry_json(id: &str, version: &str, api: &str, min_app: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "version": version,
            "tag": format!("client-plugin-{id}-v{version}"),
            "file": format!("{id}-{version}.parlaclientplugin"),
            "sha256": SHA,
            "size": 1234,
            "api": api,
            "min_app": min_app,
            "manifest": format!("id = \"{id}\"\nversion = \"{version}\"\napi = \"{api}\"\n"),
        })
    }

    fn index_json(
        sequence: u64,
        plugins: serde_json::Value,
        blocked: serde_json::Value,
    ) -> Vec<u8> {
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": 1,
            "sequence": sequence,
            "generated_at": "2026-12-04T00:00:00Z",
            "plugins": plugins,
            "blocked": blocked,
        }))
        .unwrap()
    }

    fn simple(sequence: u64) -> Vec<u8> {
        index_json(
            sequence,
            serde_json::json!({ "giphy": [entry_json("giphy", "0.2.0", "0.2", None)] }),
            serde_json::json!([]),
        )
    }

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn a_signed_index_verifies_and_parses() {
        let k = keys();
        let bytes = simple(7);
        let sig = sign(&k, &bytes, &trusted_comment(7));
        let index = verify(&bytes, &sig, std::slice::from_ref(&k.pk)).unwrap();
        assert_eq!(index.sequence, 7);
        let e = &index.plugins["giphy"][0];
        assert_eq!(e.version, v("0.2.0"));
        assert_eq!(e.api, (0, 2));
        assert_eq!(e.sha256[1], 0x11);
        assert_eq!(
            e.url(),
            "https://github.com/oscarbc96/parla/releases/download/client-plugin-giphy-v0.2.0/giphy-0.2.0.parlaclientplugin"
        );
    }

    #[test]
    fn any_of_several_keys_verifies() {
        let old = keys();
        let new = keys();
        let bytes = simple(3);
        let sig = sign(&new, &bytes, &trusted_comment(3));
        let keys = split_keys(&format!("{}; {} ;", old.pk, new.pk));
        assert_eq!(keys.len(), 2);
        assert!(verify(&bytes, &sig, &keys).is_ok());
    }

    #[test]
    fn another_key_or_changed_bytes_are_refused() {
        let k = keys();
        let other = keys();
        let bytes = simple(1);
        let sig = sign(&k, &bytes, &trusted_comment(1));
        assert_eq!(
            verify(&bytes, &sig, std::slice::from_ref(&other.pk)),
            Err(IndexError::BadSignature)
        );
        let mut changed = bytes.clone();
        changed.push(b' ');
        assert_eq!(
            verify(&changed, &sig, std::slice::from_ref(&k.pk)),
            Err(IndexError::BadSignature)
        );
        assert_eq!(verify(&bytes, &sig, &[]), Err(IndexError::NoKey));
        assert_eq!(
            verify(&bytes, "not a signature", std::slice::from_ref(&k.pk)),
            Err(IndexError::BadSignature)
        );
    }

    #[test]
    fn the_trusted_comment_must_name_the_json_sequence() {
        let k = keys();
        let bytes = simple(5);
        for comment in [
            trusted_comment(6),
            "parla-client-plugin-index".into(),
            "x 5".into(),
        ] {
            let sig = sign(&k, &bytes, &comment);
            assert_eq!(
                verify(&bytes, &sig, std::slice::from_ref(&k.pk)),
                Err(IndexError::WrongTrustedComment),
                "{comment}"
            );
        }
    }

    #[test]
    fn an_unknown_schema_is_refused() {
        let k = keys();
        let bytes = br#"{"schema":2,"sequence":1,"plugins":{}}"#;
        let sig = sign(&k, bytes, &trusted_comment(1));
        assert_eq!(
            verify(bytes, &sig, std::slice::from_ref(&k.pk)),
            Err(IndexError::Schema)
        );
        assert_eq!(parse(b"[]"), Err(IndexError::Malformed));
    }

    #[test]
    fn a_lower_sequence_is_a_rollback() {
        let index = parse(&simple(4)).unwrap();
        assert_eq!(accept(&index, None), Ok(()));
        assert_eq!(accept(&index, Some(4)), Ok(()));
        assert_eq!(accept(&index, Some(3)), Ok(()));
        assert_eq!(accept(&index, Some(5)), Err(IndexError::Rollback));
    }

    #[test]
    fn select_takes_the_newest_supported_unblocked_entry() {
        let bytes = index_json(
            1,
            serde_json::json!({
                "giphy": [
                    entry_json("giphy", "1.0.0", "1.0", None),
                    entry_json("giphy", "0.3.0", "0.2", Some("9.0.0")),
                    entry_json("giphy", "0.2.1", "0.2", None),
                    entry_json("giphy", "0.2.0", "0.2", None),
                ],
            }),
            serde_json::json!([{ "id": "giphy", "version": "0.2.1" }]),
        );
        let index = parse(&bytes).unwrap();
        let supports = |api: (u16, u16)| api == (0, 2);
        // 1.0.0: api 1.0 unsupported; 0.3.0: needs app 9; 0.2.1: blocked.
        let e = select(
            &index,
            "giphy",
            &v("0.0.7"),
            supports,
            PluginChannel::Stable,
            None,
        )
        .unwrap();
        assert_eq!(e.version, v("0.2.0"));
        // A newer app meets 0.3.0's min_app.
        let e = select(
            &index,
            "giphy",
            &v("9.0.0"),
            supports,
            PluginChannel::Stable,
            None,
        )
        .unwrap();
        assert_eq!(e.version, v("0.3.0"));
        assert!(
            select(
                &index,
                "klipy",
                &v("9.0.0"),
                supports,
                PluginChannel::Stable,
                None
            )
            .is_none()
        );
    }

    fn expiry_bytes(expires: serde_json::Value) -> Vec<u8> {
        let v = serde_json::json!({
            "schema": 1, "sequence": 1, "plugins": {}, "expires": expires
        });
        serde_json::to_vec(&v).unwrap()
    }

    fn at(s: &str) -> jiff::Timestamp {
        s.parse().unwrap()
    }

    #[test]
    fn expires_is_read_and_compared_at_the_given_time() {
        let index = parse(&expiry_bytes(serde_json::json!("2026-12-31T00:00:00Z"))).unwrap();
        assert!(!index.expired_at(at("2026-12-30T23:59:59Z")));
        assert!(!index.expired_at(at("2026-12-31T00:00:00Z")));
        assert!(index.expired_at(at("2026-12-31T00:00:01Z")));
        let millis = parse(&expiry_bytes(serde_json::json!("2026-12-31T00:00:00.000Z"))).unwrap();
        assert!(millis.expired_at(at("2027-01-01T00:00:00Z")));
    }

    #[test]
    fn an_offset_is_honoured() {
        let index = parse(&expiry_bytes(serde_json::json!(
            "2026-12-31T02:00:00+02:00"
        )))
        .unwrap();
        assert!(!index.expired_at(at("2026-12-31T00:00:00Z")));
        assert!(index.expired_at(at("2026-12-31T00:00:01Z")));
    }

    #[test]
    fn a_missing_expires_never_expires() {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema": 1, "sequence": 1, "plugins": {}
        }))
        .unwrap();
        let index = parse(&bytes).unwrap();
        assert!(!index.expired_at(at("2999-01-01T00:00:00Z")));
    }

    #[test]
    fn a_malformed_expires_makes_the_index_invalid() {
        for bad in [
            serde_json::json!(""),
            serde_json::json!("soon"),
            serde_json::json!("2026-12-31"),
            serde_json::json!("2026-12-31T00:00:00"),
            serde_json::json!(1_800_000_000),
            serde_json::Value::Null,
        ] {
            assert_eq!(
                parse(&expiry_bytes(bad.clone())).unwrap_err(),
                IndexError::Malformed,
                "{bad}"
            );
        }
    }

    fn history_index(blocked: serde_json::Value) -> Index {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sequence": 1,
            "plugins": { "giphy": [
                entry_json("giphy", "0.2.0", "0.2", None),
                entry_json("giphy", "0.1.0", "0.2", None),
            ] },
            "prereleases": { "giphy": [
                entry_json("giphy", "0.3.0-beta.2", "0.2", None),
                entry_json("giphy", "0.3.0-beta.1", "0.2", None),
            ] },
            "blocked": blocked,
        }))
        .unwrap();
        parse(&bytes).unwrap()
    }

    fn all(_: (u16, u16)) -> bool {
        true
    }

    fn picked(e: Option<&Entry>) -> Option<Version> {
        e.map(|e| e.version.clone())
    }

    #[test]
    fn parse_reads_prereleases() {
        let index = history_index(serde_json::json!([]));
        assert_eq!(index.plugins["giphy"].len(), 2);
        let betas: Vec<_> = index.prereleases["giphy"]
            .iter()
            .map(|e| e.version.clone())
            .collect();
        assert_eq!(betas, vec![v("0.3.0-beta.2"), v("0.3.0-beta.1")]);
        // A missing key is an empty map.
        assert!(parse(&simple(1)).unwrap().prereleases.is_empty());
    }

    #[test]
    fn parse_drops_prerelease_in_plugins_and_stable_in_prereleases() {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sequence": 1,
            "plugins": { "giphy": [
                entry_json("giphy", "0.3.0-beta.1", "0.2", None),
                entry_json("giphy", "0.2.0", "0.2", None),
            ] },
            "prereleases": { "giphy": [
                entry_json("giphy", "0.2.0", "0.2", None),
                entry_json("giphy", "0.3.0-beta.1", "0.2", None),
            ] },
        }))
        .unwrap();
        let index = parse(&bytes).unwrap();
        assert_eq!(index.plugins["giphy"].len(), 1);
        assert_eq!(index.plugins["giphy"][0].version, v("0.2.0"));
        assert_eq!(index.prereleases["giphy"].len(), 1);
        assert_eq!(index.prereleases["giphy"][0].version, v("0.3.0-beta.1"));
    }

    #[test]
    fn select_stable_ignores_prereleases() {
        let index = history_index(serde_json::json!([]));
        let e = select(
            &index,
            "giphy",
            &v("1.0.0"),
            all,
            PluginChannel::Stable,
            None,
        );
        assert_eq!(picked(e), Some(v("0.2.0")));
    }

    #[test]
    fn select_beta_takes_newest_of_both() {
        let index = history_index(serde_json::json!([]));
        let e = select(&index, "giphy", &v("1.0.0"), all, PluginChannel::Beta, None);
        assert_eq!(picked(e), Some(v("0.3.0-beta.2")));
        // When a stable is newer than every beta, it wins.
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sequence": 1,
            "plugins": { "giphy": [entry_json("giphy", "0.3.0", "0.2", None)] },
            "prereleases": { "giphy": [entry_json("giphy", "0.3.0-beta.9", "0.2", None)] },
        }))
        .unwrap();
        let index = parse(&bytes).unwrap();
        let e = select(&index, "giphy", &v("1.0.0"), all, PluginChannel::Beta, None);
        assert_eq!(picked(e), Some(v("0.3.0")));
    }

    #[test]
    fn select_pin_finds_beta_entry_on_stable_channel() {
        let index = history_index(serde_json::json!([]));
        let pin = v("0.3.0-beta.1");
        let e = select(
            &index,
            "giphy",
            &v("1.0.0"),
            all,
            PluginChannel::Stable,
            Some(&pin),
        );
        assert_eq!(picked(e), Some(pin));
        let old = v("0.1.0");
        let e = select(
            &index,
            "giphy",
            &v("1.0.0"),
            all,
            PluginChannel::Beta,
            Some(&old),
        );
        assert_eq!(picked(e), Some(old));
    }

    #[test]
    fn select_pin_missing_is_none() {
        let index = history_index(serde_json::json!([]));
        let pin = v("9.9.9");
        let e = select(
            &index,
            "giphy",
            &v("1.0.0"),
            all,
            PluginChannel::Stable,
            Some(&pin),
        );
        assert!(e.is_none());
    }

    #[test]
    fn select_pin_blocked_is_none() {
        let index = history_index(serde_json::json!([{ "id": "giphy", "version": "0.1.0" }]));
        let pin = v("0.1.0");
        let e = select(
            &index,
            "giphy",
            &v("1.0.0"),
            all,
            PluginChannel::Stable,
            Some(&pin),
        );
        assert!(e.is_none());
        let whole = history_index(serde_json::json!([{ "id": "giphy" }]));
        let e = select(
            &whole,
            "giphy",
            &v("1.0.0"),
            all,
            PluginChannel::Beta,
            Some(&pin),
        );
        assert!(e.is_none());
    }

    #[test]
    fn select_pin_unsupported_api_is_none() {
        let index = history_index(serde_json::json!([]));
        let pin = v("0.2.0");
        let e = select(
            &index,
            "giphy",
            &v("1.0.0"),
            |api| api == (1, 0),
            PluginChannel::Stable,
            Some(&pin),
        );
        assert!(e.is_none());
    }

    fn blocked_index(blocked: serde_json::Value) -> Index {
        parse(&index_json(1, serde_json::json!({}), blocked)).unwrap()
    }

    #[test]
    fn a_blocked_item_keeps_its_reason_advisory_and_malicious_flag() {
        let index = blocked_index(serde_json::json!([
            { "id": "giphy", "version": "0.2.0", "reason": "leaks keys",
              "advisory": "https://example.org/a", "malicious": true },
            { "id": "klipy" },
        ]));
        assert_eq!(
            index.blocked[0],
            Blocked {
                id: "giphy".into(),
                version: Some(v("0.2.0")),
                reason: "leaks keys".into(),
                advisory: Some("https://example.org/a".into()),
                malicious: true,
            }
        );
        let plain = &index.blocked[1];
        assert_eq!(plain.reason, "");
        assert_eq!(plain.advisory, None);
        assert!(!plain.malicious);
    }

    #[test]
    fn only_an_https_advisory_is_kept() {
        let index = blocked_index(serde_json::json!([
            { "id": "a", "advisory": "http://example.org/a" },
            { "id": "b", "advisory": "javascript:alert(1)" },
            { "id": "c", "advisory": "https://" },
            { "id": "d", "advisory": "https://example.org/d" },
        ]));
        let got: Vec<_> = index.blocked.iter().map(|b| b.advisory.clone()).collect();
        assert_eq!(
            got,
            vec![None, None, None, Some("https://example.org/d".into())]
        );
    }

    #[test]
    fn block_for_matches_a_version_or_every_version() {
        let index = blocked_index(serde_json::json!([
            { "id": "giphy", "version": "0.2.0", "reason": "one" },
            { "id": "klipy", "reason": "all" },
        ]));
        assert_eq!(
            index.block_for("giphy", Some(&v("0.2.0"))).unwrap().reason,
            "one"
        );
        assert!(index.block_for("giphy", Some(&v("0.2.1"))).is_none());
        assert!(index.block_for("giphy", None).is_none());
        assert_eq!(
            index.block_for("klipy", Some(&v("9.9.9"))).unwrap().reason,
            "all"
        );
        assert_eq!(index.block_for("klipy", None).unwrap().reason, "all");
        assert!(index.block_for("other", Some(&v("0.2.0"))).is_none());
    }

    #[test]
    fn a_malicious_block_wins_over_another_naming_the_same_release() {
        let index = blocked_index(serde_json::json!([
            { "id": "giphy", "reason": "old" },
            { "id": "giphy", "version": "0.2.0", "reason": "bad", "malicious": true },
        ]));
        let b = index.block_for("giphy", Some(&v("0.2.0"))).unwrap();
        assert!(b.malicious);
        assert_eq!(b.reason, "bad");
    }

    #[test]
    fn versions_newest_first_without_unrunnable_or_blocked() {
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema": 1,
            "sequence": 1,
            "plugins": { "giphy": [
                entry_json("giphy", "1.0.0", "1.0", None),
                entry_json("giphy", "0.4.0", "0.2", Some("9.0.0")),
                entry_json("giphy", "0.3.0", "0.2", None),
                entry_json("giphy", "0.2.0", "0.2", None),
                entry_json("giphy", "0.1.0", "0.2", None),
            ] },
            "prereleases": { "giphy": [entry_json("giphy", "0.3.1-beta.1", "0.2", None)] },
            "blocked": [{ "id": "giphy", "version": "0.2.0" }],
        }))
        .unwrap();
        let index = parse(&bytes).unwrap();
        let supports = |api: (u16, u16)| api == (0, 2);
        let list = |channel| -> Vec<Version> {
            versions(&index, "giphy", &v("0.0.7"), supports, channel)
                .into_iter()
                .map(|e| e.version.clone())
                .collect()
        };
        assert_eq!(list(PluginChannel::Stable), vec![v("0.3.0"), v("0.1.0")]);
        assert_eq!(
            list(PluginChannel::Beta),
            vec![v("0.3.1-beta.1"), v("0.3.0"), v("0.1.0")]
        );
        assert!(versions(&index, "klipy", &v("0.0.7"), supports, PluginChannel::Beta).is_empty());
    }

    #[test]
    fn blocking_without_a_version_blocks_the_plugin() {
        let bytes = index_json(
            1,
            serde_json::json!({ "giphy": [entry_json("giphy", "0.2.0", "0.2", None)] }),
            serde_json::json!([{ "id": "giphy" }, "not an object"]),
        );
        let index = parse(&bytes).unwrap();
        assert!(
            select(
                &index,
                "giphy",
                &v("1.0.0"),
                |_| true,
                PluginChannel::Stable,
                None
            )
            .is_none()
        );
    }

    #[test]
    fn entries_whose_tag_file_or_checksum_do_not_hold_are_dropped() {
        let mut wrong_tag = entry_json("giphy", "0.2.0", "0.2", None);
        wrong_tag["tag"] = "client-plugin-giphy-v0.1.0".into();
        let mut other_id = entry_json("giphy", "0.2.0", "0.2", None);
        other_id["tag"] = "client-plugin-klipy-v0.2.0".into();
        let mut v_tag = entry_json("giphy", "0.2.0", "0.2", None);
        v_tag["tag"] = "v0.2.0".into();
        let mut path = entry_json("giphy", "0.2.0", "0.2", None);
        path["file"] = "../giphy-0.2.0.parlaclientplugin".into();
        let mut sha = entry_json("giphy", "0.2.0", "0.2", None);
        sha["sha256"] = "abc".into();
        let mut api = entry_json("giphy", "0.2.0", "0.2", None);
        api["api"] = "one".into();
        let good = entry_json("giphy", "0.1.0", "0.2", None);
        let bytes = index_json(
            1,
            serde_json::json!({ "giphy": [wrong_tag, other_id, v_tag, path, sha, api, good, 42] }),
            serde_json::json!([]),
        );
        let index = parse(&bytes).unwrap();
        let versions: Vec<_> = index.plugins["giphy"]
            .iter()
            .map(|e| e.version.clone())
            .collect();
        assert_eq!(versions, vec![v("0.1.0")]);
    }

    #[test]
    fn tags_name_their_plugin_and_version() {
        assert_eq!(
            tag_version("giphy", "client-plugin-giphy-v1.2.3"),
            Some(v("1.2.3"))
        );
        assert_eq!(
            tag_version("giphy", "client-plugin-giphy-v1.2.3-rc.1"),
            Some(v("1.2.3-rc.1"))
        );
        assert_eq!(
            tag_version("giphy", "client-plugin-giphy-extra-v1.2.3"),
            None
        );
        assert_eq!(tag_version("giphy", "client-plugin-giphy-v1.2"), None);
        assert_eq!(tag_version("giphy", "client-plugin-giphy-v1.2.3+b"), None);
        assert_eq!(tag_version("giphy", "desktop-v1.2.3"), None);
    }

    #[test]
    fn the_local_index_reads_the_packer_rows() {
        let rows = format!(
            r#"[{{"id":"giphy","version":"0.1.0","file":"giphy-0.1.0.parlaclientplugin","sha256":"{SHA}"}},
               {{"id":"bad","version":"x","file":"f","sha256":"{SHA}"}},
               {{"id":"up","version":"0.1.0","file":"../f","sha256":"{SHA}"}}]"#
        );
        let local = parse_local(rows.as_bytes());
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].id, "giphy");
        assert!(parse_local(b"{}").is_empty());
    }

    #[test]
    fn index_urls_live_on_the_index_release() {
        assert_eq!(
            index_url(SIG_FILE),
            "https://github.com/oscarbc96/parla/releases/download/client-plugins-index/index.json.minisig"
        );
    }
}

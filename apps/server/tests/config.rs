//! The configuration file and environment: precedence, unknown keys with line
//! numbers, secrets from files, environment variable names, and the docs listing
//! every key.

use std::collections::HashMap;
use std::path::Path;

use parla_server::cli::settings::{KEYS, Val, build, find, load, resolve_all, template};

fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    move |k| m.get(k).cloned()
}

fn write(dir: &Path, name: &str, text: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

#[test]
fn defaults_need_no_file_and_no_environment() {
    let r = resolve_all(None, &env_of(&[])).unwrap();
    let (addr, cfg) = build(&r).unwrap();
    assert_eq!(addr.to_string(), "127.0.0.1:8085");
    assert_eq!(cfg.public_url, "http://127.0.0.1:8085");
    assert_eq!(cfg.data_dir, Path::new("parla-data"));
    assert!(cfg.previews.enabled);
    assert_eq!(cfg.previews.max_links, 3);
    assert_eq!(cfg.ops.drain_seconds, 20);
    assert!(cfg.ops.metrics_token.is_none() && cfg.ops.metrics_listen.is_none());
    assert!(cfg.dev_tokens.is_empty());
}

#[test]
fn the_environment_beats_the_file_which_beats_the_default() {
    let d = tempfile::tempdir().unwrap();
    let f = write(
        d.path(),
        "t.toml",
        "[server]\nlisten = \"127.0.0.1:9000\"\norg_name = \"From file\"\n[previews]\nmax_links = 5\nenabled = false\n",
    );
    let env = env_of(&[
        ("PARLA_SERVER_ADDR", "127.0.0.1:9100"),
        ("PARLA_SERVER_PREVIEWS_ENABLED", "yes"),
    ]);
    let r = resolve_all(Some(&f), &env).unwrap();
    let (addr, cfg) = build(&r).unwrap();
    assert_eq!(addr.port(), 9100, "environment");
    assert_eq!(cfg.org_name, "From file", "file");
    assert_eq!(cfg.previews.max_links, 5, "file");
    assert!(cfg.previews.enabled, "environment beats the file");
    assert_eq!(cfg.previews.workers, 2, "default");
}

#[test]
fn the_environment_names_set_their_keys() {
    let env = env_of(&[
        ("PARLA_SERVER_ADDR", "127.0.0.1:9200"),
        ("PARLA_SERVER_DATA_DIR", "/var/lib/parla"),
        ("PARLA_SERVER_PUBLIC_URL", "https://chat.example.org/parla/"),
        ("PARLA_SERVER_DEV_TOKENS", "alice=tok1,bob=tok2"),
        ("PARLA_SERVER_SETUP_TOKEN", "setup-1"),
        ("PARLA_SERVER_ORG_NAME", "Acme"),
        ("PARLA_SERVER_FILE_QUOTA_BYTES", "1048576"),
    ]);
    let (addr, cfg) = build(&resolve_all(None, &env).unwrap()).unwrap();
    assert_eq!(addr.port(), 9200);
    assert_eq!(cfg.data_dir, Path::new("/var/lib/parla"));
    assert_eq!(cfg.public_url, "https://chat.example.org/parla");
    assert_eq!(cfg.dev_tokens.len(), 2);
    assert!(cfg.seed_demo);
    assert_eq!(cfg.auth.setup_token.as_deref(), Some("setup-1"));
    assert_eq!(cfg.org_name, "Acme");
    assert_eq!(cfg.file_quota_bytes, Some(1_048_576));
}

#[test]
fn unknown_keys_and_sections_are_rejected_with_their_line() {
    let d = tempfile::tempdir().unwrap();
    for (text, line, what) in [
        (
            "[server]\nlisten = \"127.0.0.1:1\"\nlistn = 1\n",
            3,
            "server.listn",
        ),
        ("# c\n\n[nope]\nx = 1\n", 3, "[nope]"),
        (
            "[previews]\nmax_links = 3\nbogus_key = true\n",
            3,
            "previews.bogus_key",
        ),
        ("[server]\nlisten = \"a\"\nlisten = \"b\"\n", 3, "twice"),
        (
            "[server]\ndrain_seconds = \"soon\"\n",
            2,
            "server.drain_seconds",
        ),
        ("[server]\nlisten = \n", 2, ""),
        (
            "[previews]\nallow_hosts = [\n  \"a\",\n  \"b\"\n]\nwrong = 1\n",
            6,
            "previews.wrong",
        ),
    ] {
        let f = write(d.path(), "bad.toml", text);
        let e = resolve_all(Some(&f), &env_of(&[])).unwrap_err();
        assert!(e.contains(&format!("line {line}")), "{text:?} -> {e}");
        assert!(e.contains(what), "{text:?} -> {e}");
    }
}

#[test]
fn a_multi_line_array_and_comments_are_fine() {
    let d = tempfile::tempdir().unwrap();
    let f = write(
        d.path(),
        "ok.toml",
        "# top\n[previews]\nallow_hosts = [\n  \"wiki.internal\", # the wiki\n  \"10.0.0.5\",\n]\nallow_ports = [8080, 8443]\n",
    );
    let (_, cfg) = build(&resolve_all(Some(&f), &env_of(&[])).unwrap()).unwrap();
    assert_eq!(cfg.previews.allow_hosts, ["wiki.internal", "10.0.0.5"]);
    assert_eq!(cfg.previews.allow_ports, [8080, 8443]);
}

#[test]
fn secrets_come_from_files_and_never_from_both_places() {
    let d = tempfile::tempdir().unwrap();
    let secret = write(d.path(), "metrics.token", "  s3cret-token \n");
    let f = write(
        d.path(),
        "t.toml",
        "[metrics]\ntoken_file = \"metrics.token\"\n",
    );
    let r = resolve_all(Some(&f), &env_of(&[])).unwrap();
    assert_eq!(
        r.str("metrics.token"),
        Some("s3cret-token"),
        "trimmed, relative to the config file"
    );
    // Environment `_FILE`.
    let env = env_of(&[("PARLA_SERVER_SETUP_TOKEN_FILE", secret.to_str().unwrap())]);
    assert_eq!(
        resolve_all(None, &env).unwrap().str("auth.setup_token"),
        Some("s3cret-token")
    );
    // Both the value and the file: refused.
    let both = write(
        d.path(),
        "both.toml",
        "[metrics]\ntoken = \"a\"\ntoken_file = \"metrics.token\"\n",
    );
    let e = resolve_all(Some(&both), &env_of(&[])).unwrap_err();
    assert!(e.contains("not both") && e.contains("line 3"), "{e}");
    let env = env_of(&[
        ("PARLA_SERVER_METRICS_TOKEN", "x"),
        ("PARLA_SERVER_METRICS_TOKEN_FILE", secret.to_str().unwrap()),
    ]);
    assert!(resolve_all(None, &env).unwrap_err().contains("not both"));
    // A missing or empty secret file is an error that names the path, not the value.
    let empty = write(d.path(), "empty", "\n");
    let env = env_of(&[("PARLA_SERVER_METRICS_TOKEN_FILE", empty.to_str().unwrap())]);
    assert!(resolve_all(None, &env).unwrap_err().contains("empty"));
    let env = env_of(&[("PARLA_SERVER_METRICS_TOKEN_FILE", "/no/such/file")]);
    assert!(
        resolve_all(None, &env)
            .unwrap_err()
            .contains("/no/such/file")
    );
    // Only secret keys have a `_file` form.
    let nf = write(d.path(), "nf.toml", "[server]\norg_name_file = \"x\"\n");
    assert!(
        resolve_all(Some(&nf), &env_of(&[]))
            .unwrap_err()
            .contains("unknown key")
    );
}

#[test]
fn a_relative_data_dir_in_the_file_is_relative_to_the_file() {
    let d = tempfile::tempdir().unwrap();
    let f = write(d.path(), "t.toml", "[server]\ndata_dir = \"data\"\n");
    let (_, cfg) = build(&resolve_all(Some(&f), &env_of(&[])).unwrap()).unwrap();
    assert_eq!(cfg.data_dir, d.path().join("data"));
    let (_, cfg) =
        build(&resolve_all(Some(&f), &env_of(&[("PARLA_SERVER_DATA_DIR", "elsewhere")])).unwrap())
            .unwrap();
    assert_eq!(cfg.data_dir, Path::new("elsewhere"));
}

#[test]
fn values_are_validated() {
    for (k, v) in [
        ("PARLA_SERVER_ADDR", "not an address"),
        ("PARLA_SERVER_LOG_FORMAT", "yaml"),
        ("PARLA_SERVER_LOG_LEVEL", "loud"),
        ("PARLA_SERVER_PREVIEWS_ALLOW_PORTS", "99999"),
        ("PARLA_SERVER_METRICS_LISTEN", "nope"),
        ("PARLA_SERVER_DEV_TOKENS", "alice"),
        ("PARLA_SERVER_ACTIONS_TOKEN_USE_INTERVAL_SECONDS", "0"),
    ] {
        let r = resolve_all(None, &env_of(&[(k, v)]));
        let e = r.and_then(|r| build(&r).map(|_| ())).unwrap_err();
        assert!(!e.is_empty(), "{k}");
    }
    assert!(resolve_all(None, &env_of(&[("PARLA_SERVER_PREVIEWS_ENABLED", "maybe")])).is_err());
    assert!(resolve_all(None, &env_of(&[("PARLA_SERVER_DRAIN_SECONDS", "-1")])).is_err());
}

#[test]
fn an_explicit_missing_file_is_an_error_and_the_default_file_is_optional() {
    let e = find(Some(Path::new("/no/such.toml")), &env_of(&[])).unwrap_err();
    assert!(e.contains("not found"));
    let e = load(None, &env_of(&[("PARLA_SERVER_CONFIG", "/no/such.toml")])).unwrap_err();
    assert!(e.contains("not found"));
}

#[test]
fn the_generated_file_parses_and_every_key_is_documented() {
    let d = tempfile::tempdir().unwrap();
    let text = template(&Default::default());
    let f = write(d.path(), "gen.toml", &text);
    let r = resolve_all(Some(&f), &env_of(&[])).unwrap();
    assert!(
        r.vals.is_empty()
            || r.vals
                .values()
                .all(|v| !matches!(v, Val::L(l) if l.len() > 99))
    );
    let readme =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
    let doc = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/server/configuration.md"
    ))
    .unwrap();
    let site = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../site/content/docs/server/configuration.mdx"
    ))
    .unwrap();
    for k in KEYS {
        assert!(text.contains(k.env), "{} in the template", k.name);
        assert!(
            site.contains(&format!("`{}`", k.name)),
            "{} in site/content/docs/server/configuration.mdx",
            k.name
        );
        assert!(
            site.contains(&format!("`{}`", k.env)),
            "{} in site/content/docs/server/configuration.mdx",
            k.env
        );
        assert!(
            doc.contains(&format!("`{}`", k.name)),
            "{} in docs/configuration.md",
            k.name
        );
        assert!(doc.contains(k.env), "{} in docs/configuration.md", k.env);
        assert!(
            readme.contains(k.env) || readme.contains(&format!("`{}`", k.name)),
            "{} in README.md",
            k.name
        );
    }
    // Overrides are written uncommented and still parse.
    let mut over = std::collections::BTreeMap::new();
    over.insert("server.listen", "127.0.0.1:7777".to_owned());
    over.insert("server.data_dir", "d".to_owned());
    let f = write(d.path(), "over.toml", &template(&over));
    let (addr, _) = build(&resolve_all(Some(&f), &env_of(&[])).unwrap()).unwrap();
    assert_eq!(addr.port(), 7777);
}

#[test]
fn the_webtransport_address_must_be_an_https_origin() {
    let build_with = |url: &str| {
        let env = env_of(&[
            ("PARLA_SERVER_MEDIA_RELAY", "true"),
            ("PARLA_SERVER_MEDIA_WEBTRANSPORT_LISTEN", "127.0.0.1:4433"),
            ("PARLA_SERVER_MEDIA_TLS_CERT_FILE", "cert.pem"),
            ("PARLA_SERVER_MEDIA_TLS_KEY_FILE", "key.pem"),
            ("PARLA_SERVER_MEDIA_WEBTRANSPORT_URL", url),
        ]);
        resolve_all(None, &env).and_then(|r| build(&r).map(|(_, c)| c))
    };
    // The documented shape, with or without a trailing slash.
    for ok in [
        "https://calls.example.org:4433",
        "https://calls.example.org:4433/",
        "https://calls.example.org",
    ] {
        let c = build_with(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        let wt = c.relay.unwrap().webtransport.unwrap();
        assert_eq!(wt.url, ok.trim_end_matches('/'));
    }
    // Clients get the value as set and the policy gets its origin, so
    // anything that is not an origin would block WebTransport silently.
    for bad in [
        "https://calls.example.org:4433/wt",
        "https://calls.example.org:4433/?a=b",
        "http://calls.example.org:4433",
        "wss://calls.example.org:4433",
        "calls.example.org:4433",
        "https://[::1]:4433",
        "https://calls.example.org;script-src",
    ] {
        let e = build_with(bad)
            .err()
            .unwrap_or_else(|| panic!("{bad} accepted"));
        assert!(e.starts_with("media.webtransport_url:"), "{bad}: {e}");
    }
}

#[test]
fn the_keys_of_tokens_webhooks_rate_limits_and_encryption_apply() {
    let key = parla_server::crypt::SecretKey::generate();
    let env = env_of(&[
        ("PARLA_SERVER_AUTH_PASSWORD_LOGIN", "false"),
        ("PARLA_SERVER_AUTH_ACCESS_TOKEN_TTL_SECONDS", "600"),
        ("PARLA_SERVER_AUTH_REFRESH_TOKEN_TTL_SECONDS", "86400"),
        ("PARLA_SERVER_WEBHOOKS_MAX_BODY_BYTES", "1024"),
        ("PARLA_SERVER_RATE_LIMITS_ENABLED", "no"),
        ("PARLA_SERVER_RATE_LIMITS_ADDRESS_FACTOR", "3"),
        ("PARLA_SERVER_RATE_LIMITS_CAP", "99"),
        ("PARLA_SERVER_RATE_LIMITS_WRITE_BURST", "7"),
        ("PARLA_SERVER_RATE_LIMITS_WRITE_PER_SECOND", "2"),
        ("PARLA_SERVER_RATE_LIMITS_WEBHOOK_BURST", "5"),
        ("PARLA_SERVER_ENCRYPTION_MASTER_KEY", key.as_str()),
    ]);
    let (_, c) = build(&resolve_all(None, &env).unwrap()).unwrap();
    assert!(!c.auth.password_login);
    assert_eq!((c.auth.access_ttl_s, c.auth.refresh_ttl_s), (600, 86_400));
    assert_eq!(c.webhook_body_bytes, 1024);
    let rl = &c.rate_limits;
    assert!(!rl.enabled);
    assert_eq!((rl.address_factor, rl.cap), (3, 99));
    assert_eq!((rl.write.burst, rl.write.per_s), (7, 2.0));
    assert_eq!(rl.webhook.burst, 5);
    assert_eq!(rl.read.burst, 1000, "untouched tiers keep their defaults");
    assert!(c.encryption.master_key.is_some());
    assert!(!format!("{c:?}").contains(&key), "the key is never printed");

    // Defaults leave encryption off and the limits as they were.
    let (_, d) = build(&resolve_all(None, &env_of(&[])).unwrap()).unwrap();
    assert!(d.encryption.master_key.is_none() && d.rate_limits.enabled);
    assert_eq!(d.rate_limits.write.burst, 600);

    // Bad values are refused with the key's name and never repeat the key.
    for (k, v) in [
        ("PARLA_SERVER_RATE_LIMITS_READ_BURST", "0"),
        ("PARLA_SERVER_RATE_LIMITS_READ_PER_SECOND", "0"),
        ("PARLA_SERVER_ENCRYPTION_MASTER_KEY", "c2hvcnQ="),
        ("PARLA_SERVER_ENCRYPTION_MASTER_KEY", "not base64 at all!!"),
        ("PARLA_SERVER_ENCRYPTION_PREVIOUS_MASTER_KEYS", "c2hvcnQ="),
    ] {
        let e = build(&resolve_all(None, &env_of(&[(k, v)])).unwrap()).unwrap_err();
        assert!(e.contains("rate_limits") || e.contains("encryption"), "{e}");
        assert!(!e.contains(v) || v.len() < 4, "{e}");
    }
}

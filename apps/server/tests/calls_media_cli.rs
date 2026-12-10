//! The command-line and settings tests split from `calls_media` (they need the `parla-server`
//! binary or its settings, which live in this crate).
use common::feat::MEDIA_KEY;
use test_support as common;

fn load_toml(text: &str) -> Result<parla_server::cli::settings::Loaded, String> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("parla-server.toml");
    std::fs::write(&file, text).unwrap();
    parla_server::cli::settings::load(Some(&file), &|_| None)
}

#[test]
fn the_relay_is_configured_by_keys_and_refuses_half_settings() {
    let base = "[server]\npublic_url = \"https://chat.example.org\"\n";
    let ok = load_toml(&format!(
        "{base}[media]\nrelay = true\nmax_people = 20\nmax_video_senders = 4\nmax_screen_shares = 1\n\
         max_bitrate_kbps = 1500\ncall_bitrate_kbps = 9000\norg_bitrate_kbps = 40000\n\
         webtransport_listen = \"0.0.0.0:4433\"\ntls_cert_file = \"c.pem\"\ntls_key_file = \"k.pem\"\n"
    ))
    .unwrap();
    let r = ok.config.relay.unwrap();
    assert_eq!(
        (r.max_people, r.max_video, r.max_screen, r.max_bitrate_kbps),
        (20, 4, 1, 1500)
    );
    assert_eq!(
        (r.call_bitrate_kbps, r.org_bitrate_kbps),
        (Some(9000), Some(40000))
    );
    assert_eq!(r.webtransport.unwrap().listen.port(), 4433);
    // Off unless asked for, with the spec's defaults when on.
    assert!(load_toml(base).unwrap().config.relay.is_none());
    let d = load_toml(&format!("{base}[media]\nrelay = true\n"))
        .unwrap()
        .config
        .relay
        .unwrap();
    assert_eq!(
        (d.max_people, d.max_video, d.max_screen, d.max_bitrate_kbps),
        (50, 9, 2, 2500)
    );
    assert!(d.webtransport.is_none() && d.call_bitrate_kbps.is_none());

    for (bad, why) in [
        (
            "[media]\nrelay = true\nwebtransport_listen = \"0.0.0.0:4433\"\n",
            "media.tls_cert_file",
        ),
        (
            "[media]\nwebtransport_listen = \"0.0.0.0:4433\"\n",
            "without media.relay",
        ),
        (
            "[media]\nrelay = true\nmax_people = 101\n",
            "media.max_people",
        ),
        (
            "[media]\nrelay = true\nmax_video_senders = 17\n",
            "media.max_video_senders",
        ),
        (
            "[media]\nrelay = true\nmax_bitrate_kbps = 9000\n",
            "media.max_bitrate_kbps",
        ),
        (
            "[media]\nrelay = true\nurl = \"wss://m.example.org\"\nkey = \"0123456789abcdef0123456789abcdef\"\n",
            "cannot be combined",
        ),
    ] {
        let e = load_toml(&format!("{base}{bad}")).err().unwrap_or_default();
        assert!(e.contains(why), "{bad}: {e}");
    }
    let _ = MEDIA_KEY;
}

//! The command-line and settings tests split from `email_posting` (they need the `parla-server`
//! binary or its settings, which live in this crate).

// ------------------------------------------------------------ settings

mod config {
    use parla_server::cli::settings::{build, resolve_all};
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn built(pairs: &[(&str, &str)]) -> Result<server_http::Config, String> {
        let r = resolve_all(None, &env_of(pairs)).unwrap();
        build(&r).map(|(_, c)| c)
    }

    #[test]
    fn the_relay_settings_are_read_and_checked() {
        let secret = "s".repeat(32);
        assert!(built(&[]).unwrap().inbound_mail.is_none());
        let c = built(&[
            ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "Mail.Example.org"),
            ("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret),
        ])
        .unwrap();
        let m = c.inbound_mail.unwrap();
        assert_eq!(m.domain, "mail.example.org");
        assert_eq!(m.max_message_bytes, 10 * 1024 * 1024);
        let c = built(&[
            ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "mail.example.org"),
            ("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret),
            ("PARLA_SERVER_INBOUND_MAIL_MAX_MESSAGE_BYTES", "5000"),
            ("PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_BURST", "3"),
            ("PARLA_SERVER_RATE_LIMITS_INBOUND_MAIL_PER_MINUTE", "30"),
        ])
        .unwrap();
        assert_eq!(c.inbound_mail.unwrap().max_message_bytes, 5000);
        assert_eq!(c.rate_limits.inbound_mail.burst, 3);
        assert!((c.rate_limits.inbound_mail.per_s - 0.5).abs() < 1e-9);
        // Without a secret, with a short one, without a domain, with a bad domain.
        assert!(
            built(&[("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "mail.example.org")])
                .unwrap_err()
                .contains("inbound_mail.secret")
        );
        assert!(
            built(&[
                ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "mail.example.org"),
                ("PARLA_SERVER_INBOUND_MAIL_SECRET", "short"),
            ])
            .unwrap_err()
            .contains("32")
        );
        assert!(
            built(&[("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret)])
                .unwrap_err()
                .contains("inbound_mail.domain")
        );
        assert!(
            built(&[
                ("PARLA_SERVER_INBOUND_MAIL_DOMAIN", "not a domain"),
                ("PARLA_SERVER_INBOUND_MAIL_SECRET", &secret),
            ])
            .is_err()
        );
    }
}

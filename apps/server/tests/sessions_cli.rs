//! The command-line and settings tests split from `sessions` (they need the `parla-server`
//! binary or its settings, which live in this crate).
use common::env_of;
use test_support as common;

mod anon_sessions_per_address {
    use super::env_of;
    use parla_server::cli::settings::{build, resolve_all};
    use test_support::auth::*;

    /// Opens a sign-in page and tries a wrong sign-in with its CSRF token:
    /// `403` when the session is gone, `401` when it is live.
    async fn open(srv: &test_support::http::TestServer) -> (Browser, String) {
        let mut b = Browser::new(srv);
        let p = b.get(&authorize_path(&auth_req())).await;
        assert_eq!(p.status, 200);
        let csrf = p.csrf();
        (b, csrf)
    }

    async fn status_of(b: &mut Browser, csrf: &str) -> u16 {
        b.post(
            "/signin",
            &[
                ("csrf", csrf),
                ("identifier", "nobody"),
                ("password", "wrong wrong wrong"),
            ],
        )
        .await
        .status
    }

    #[tokio::test]
    async fn the_oldest_sessions_of_one_address_go_first() {
        let srv = start_with(|c| c.auth.anon_sessions_per_addr = 3).await;
        let mut all = vec![];
        for _ in 0..5 {
            all.push(open(&srv).await);
        }
        let mut seen = vec![];
        for (b, csrf) in &mut all {
            seen.push(status_of(b, csrf).await);
        }
        assert_eq!(seen, vec![403, 403, 401, 401, 401], "{seen:?}");
    }

    #[tokio::test]
    async fn zero_removes_the_per_address_cap() {
        let srv = start_with(|c| c.auth.anon_sessions_per_addr = 0).await;
        let mut all = vec![];
        for _ in 0..5 {
            all.push(open(&srv).await);
        }
        for (b, csrf) in &mut all {
            assert_eq!(status_of(b, csrf).await, 401);
        }
    }

    #[test]
    fn the_cap_is_a_registered_setting() {
        let r = resolve_all(
            None,
            &env_of(&[("PARLA_SERVER_AUTH_ANON_SESSIONS_PER_ADDRESS", "7")]),
        )
        .unwrap();
        let (_, c) = build(&r).unwrap();
        assert_eq!(c.auth.anon_sessions_per_addr, 7);
        let r = resolve_all(None, &env_of(&[])).unwrap();
        assert_eq!(build(&r).unwrap().1.auth.anon_sessions_per_addr, 50);
    }
}

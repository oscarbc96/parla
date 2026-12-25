use std::sync::Arc;

use jiff::Timestamp;
use parla::updates::{RELEASES_PAGE_PREFIX, UpdateChecker, UpdateStatus, should_show_available};
use url::Url;
use wiremock::{
    Mock, MockServer, Request, Respond, ResponseTemplate,
    matchers::{method, path},
};

fn current() -> semver::Version {
    semver::Version::parse("0.5.0").unwrap()
}

fn checker(base: &str, state: &std::path::Path) -> UpdateChecker {
    UpdateChecker::new(Url::parse(base).unwrap(), current(), state.to_path_buf())
}

fn release(tag: &str, html: &str, draft: bool, prerelease: bool) -> serde_json::Value {
    serde_json::json!({
        "tag_name": tag,
        "html_url": html,
        "draft": draft,
        "prerelease": prerelease,
    })
}

#[gpui::test]
async fn no_request_when_check_off(cx: &mut gpui::TestAppContext) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "desktop-v0.6.0",
            &format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.6.0"),
            false,
            false,
        )))
        .expect(0)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        r#"{"updates":{"check":false}}"#,
    )
    .unwrap();
    // Due state: no updates.json written.
    let state = dir.path().join("updates.json");
    let paths = settings::ConfigPaths::at(&config);
    let base = Url::parse(&format!("{}/releases/latest", server.uri())).unwrap();

    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        cx.set_global(parla::toast::ConfigBanner::default());
        parla::updates::install_with(cx, base, state);
    });
    cx.run_until_parked();

    cx.update(|cx| {
        let h = cx.global::<parla::updates::UpdateManagerHandle>().0.clone();
        assert!(
            !h.read(cx).has_timer(),
            "manager must not arm a timer when updates.check is off"
        );
    });
    server.verify().await;
}

#[tokio::test]
async fn at_most_once_per_day_across_restarts() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "desktop-v0.5.0",
            &format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.5.0"),
            false,
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("updates.json");
    let base = format!("{}/releases/latest", server.uri());
    let now = Timestamp::now();
    let c1 = checker(&base, &state);
    assert!(c1.due(now));
    let _ = c1.check(now).await;
    let c2 = checker(&base, &state);
    assert!(!c2.due(now));
    server.verify().await;
}

#[tokio::test]
async fn newer_tag_offers_download() {
    let server = MockServer::start().await;
    let url = format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.6.0");
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "desktop-v0.6.0",
            &url,
            false,
            false,
        )))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let c = checker(&server.uri(), &dir.path().join("updates.json"));
    match c.check(Timestamp::now()).await {
        UpdateStatus::Available { version, url, .. } => {
            assert_eq!(version, semver::Version::parse("0.6.0").unwrap());
            assert_eq!(
                url.as_str(),
                "https://github.com/oscarbc96/parla/releases/tag/desktop-v0.6.0"
            );
        }
        other => panic!("expected available, got {other:?}"),
    }
}

#[tokio::test]
async fn same_or_older_is_up_to_date() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    for tag in ["desktop-v0.5.0", "desktop-v0.4.9"] {
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(release(
                tag,
                &format!("{RELEASES_PAGE_PREFIX}tag/{tag}"),
                false,
                false,
            )))
            .mount(&server)
            .await;
        let c = checker(&server.uri(), &dir.path().join(format!("u-{tag}.json")));
        assert_eq!(
            c.check(Timestamp::now()).await,
            UpdateStatus::UpToDate,
            "{tag}"
        );
        server.reset().await;
    }
}

#[tokio::test]
async fn prerelease_and_draft_ignored() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    for (draft, pre) in [(true, false), (false, true)] {
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(release(
                "desktop-v0.6.0",
                &format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.6.0"),
                draft,
                pre,
            )))
            .mount(&server)
            .await;
        let c = checker(
            &server.uri(),
            &dir.path().join(format!("u-{draft}-{pre}.json")),
        );
        assert_eq!(c.check(Timestamp::now()).await, UpdateStatus::UpToDate);
        server.reset().await;
    }
}

#[tokio::test]
async fn foreign_release_url_rejected() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "desktop-v0.6.0",
            "https://example.com/releases/tag/desktop-v0.6.0",
            false,
            false,
        )))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let c = checker(&server.uri(), &dir.path().join("updates.json"));
    assert_eq!(c.check(Timestamp::now()).await, UpdateStatus::UpToDate);
}

#[tokio::test]
async fn malformed_tag_is_up_to_date() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "nightly",
            &format!("{RELEASES_PAGE_PREFIX}tag/nightly"),
            false,
            false,
        )))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let c = checker(&server.uri(), &dir.path().join("updates.json"));
    assert_eq!(c.check(Timestamp::now()).await, UpdateStatus::UpToDate);
}

#[tokio::test]
async fn desktop_tag_offers_download_with_its_package() {
    let server = MockServer::start().await;
    let tag = "desktop-v0.6.0";
    let mut body = release(
        tag,
        &format!("{RELEASES_PAGE_PREFIX}tag/{tag}"),
        false,
        false,
    );
    let dl = format!("https://github.com/oscarbc96/parla/releases/download/{tag}/");
    body["assets"] = serde_json::json!([
        {"name": "Parla-0.6.0-macos-universal.dmg", "browser_download_url": format!("{dl}Parla-0.6.0-macos-universal.dmg"), "size": 1},
        {"name": "Parla-0.6.0-macos-universal.dmg.minisig", "browser_download_url": format!("{dl}Parla-0.6.0-macos-universal.dmg.minisig"), "size": 1},
    ]);
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let c = checker(&server.uri(), &dir.path().join("updates.json"));
    match c.check(Timestamp::now()).await {
        UpdateStatus::Available {
            version, package, ..
        } => {
            assert_eq!(version, semver::Version::parse("0.6.0").unwrap());
            assert_eq!(package.expect("package").tag, tag);
        }
        other => panic!("expected available, got {other:?}"),
    }
}

#[tokio::test]
async fn plugin_and_other_releases_are_not_updates() {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    for tag in [
        "v0.6.0",
        "client-plugin-giphy-v1.0.0",
        "giphy-v1.0.0",
        "client-plugins-index",
    ] {
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(release(
                tag,
                &format!("{RELEASES_PAGE_PREFIX}tag/{tag}"),
                false,
                false,
            )))
            .mount(&server)
            .await;
        let c = checker(&server.uri(), &dir.path().join(format!("u-{tag}.json")));
        assert_eq!(
            c.check(Timestamp::now()).await,
            UpdateStatus::UpToDate,
            "{tag}"
        );
        server.reset().await;
    }
}

#[test]
fn skipped_desktop_tag_hides_that_version() {
    let v = semver::Version::parse("0.6.0").unwrap();
    assert!(!should_show_available(&v, Some("desktop-v0.6.0")));
    assert!(should_show_available(&v, Some("desktop-v0.5.0")));
    // A skip saved before the switch still hides its version.
    assert!(!should_show_available(&v, Some("v0.6.0")));
    assert!(!should_show_available(&v, Some("client-v0.6.0")));
    assert!(should_show_available(&v, Some("client-v0.5.0")));
}

#[tokio::test]
async fn request_carries_only_accept_and_user_agent() {
    struct Capture(Arc<std::sync::Mutex<Vec<(String, String)>>>);
    impl Respond for Capture {
        fn respond(&self, request: &Request) -> ResponseTemplate {
            let mut v = self.0.lock().unwrap();
            v.clear();
            for (k, val) in request.headers.iter() {
                v.push((
                    k.as_str().to_ascii_lowercase(),
                    val.to_str().unwrap_or("").to_string(),
                ));
            }
            ResponseTemplate::new(200).set_body_json(release(
                "desktop-v0.5.0",
                &format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.5.0"),
                false,
                false,
            ))
        }
    }
    let server = MockServer::start().await;
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    Mock::given(method("GET"))
        .respond_with(Capture(seen.clone()))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let c = checker(&server.uri(), &dir.path().join("updates.json"));
    let _ = c.check(Timestamp::now()).await;
    let headers = seen.lock().unwrap().clone();
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "accept" && v == "application/vnd.github+json")
    );
    assert!(
        headers
            .iter()
            .any(|(k, v)| k == "user-agent" && v == "Parla/0.5.0")
    );
    assert!(!headers.iter().any(|(k, _)| k == "cookie"));
}

#[tokio::test]
async fn failure_waits_a_day() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(500))
        .expect(1)
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("updates.json");
    let c = checker(&server.uri(), &state);
    assert_eq!(c.check(Timestamp::now()).await, UpdateStatus::Failed);
    assert!(!c.due(Timestamp::now()));
    server.verify().await;
}

#[gpui::test]
async fn skip_version_writes_the_setting_and_hides_the_version(cx: &mut gpui::TestAppContext) {
    // The skip is stored in the settings file, and only a newer version shows.
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("settings.json"), "{}").unwrap();
    let paths = settings::ConfigPaths::at(&config);
    let settings_path = paths.settings.clone();
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        cx.set_global(parla::toast::ConfigBanner::default());
        parla::updates::skip_version("desktop-v0.6.0", cx);
    });
    let text = std::fs::read_to_string(&settings_path).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved["updates"]["skip"], "desktop-v0.6.0", "{text}");

    let available = semver::Version::parse("0.6.0").unwrap();
    assert!(!should_show_available(&available, Some("desktop-v0.6.0")));
    assert!(!should_show_available(&available, Some("0.6.0")));
    let newer = semver::Version::parse("0.6.1").unwrap();
    assert!(should_show_available(&newer, Some("desktop-v0.6.0")));
}

#[gpui::test]
async fn idle_has_one_one_shot_timer_at_most(cx: &mut gpui::TestAppContext) {
    // The update scheduler uses one one-shot timer to the next due time and
    // re-arms it only after a check.
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("updates.json");
    // Pretend an attempt happened just now so the manager must wait, not check.
    std::fs::write(
        &state,
        serde_json::json!({ "last_attempt": jiff::Timestamp::now().as_second() }).to_string(),
    )
    .unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("settings.json"), "{}").unwrap();
    let paths = settings::ConfigPaths::at(&config);
    cx.update(|cx| {
        parla::init_without_watcher(cx, paths);
        cx.set_global(parla::toast::ConfigBanner::default());
        parla::updates::install_with(
            cx,
            Url::parse("http://127.0.0.1:9/releases/latest").unwrap(),
            state,
        );
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let h = cx.global::<parla::updates::UpdateManagerHandle>().0.clone();
        let has = h.read(cx).has_timer();
        assert!(has, "manager should arm one timer when not due");
    });
}

#[gpui::test]
async fn unwritable_state_does_not_loop(cx: &mut gpui::TestAppContext) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(release(
            "desktop-v0.5.0",
            &format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.5.0"),
            false,
            false,
        )))
        .expect(1)
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("settings.json"), "{}").unwrap();
    let blocker = dir.path().join("blocker");
    std::fs::write(&blocker, b"x").unwrap();
    let state = blocker.join("updates.json");
    let paths = settings::ConfigPaths::at(&config);
    let base = Url::parse(&format!("{}/releases/latest", server.uri())).unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| {
        parla::runtime::init_runtime(cx);
        parla::init_without_watcher(cx, paths);
        cx.set_global(parla::toast::ConfigBanner::default());
        parla::updates::install_with(cx, base, state);
    });
    cx.run_until_parked();
    cx.executor()
        .timer(std::time::Duration::from_millis(250))
        .await;
    cx.run_until_parked();

    server.verify().await;
}

async fn manual_check_notice(
    cx: &mut gpui::TestAppContext,
    status: u16,
    body: serde_json::Value,
) -> Vec<String> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(&server)
        .await;
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        r#"{"updates":{"check":false}}"#,
    )
    .unwrap();
    let paths = settings::ConfigPaths::at(&config);
    let base = Url::parse(&format!("{}/releases/latest", server.uri())).unwrap();
    let state = dir.path().join("updates.json");
    cx.executor().allow_parking();
    cx.update(|cx| {
        parla::runtime::init_runtime(cx);
        parla::init_without_watcher(cx, paths);
        cx.set_global(parla::toast::ConfigBanner::default());
        parla::updates::install_with(cx, base, state);
        cx.dispatch_action(&parla::actions::CheckForUpdates);
    });
    // The answer comes over real I/O, which can take seconds on a busy
    // runner: wait for the toast, bounded by wall-clock time.
    let started = std::time::Instant::now();
    while cx.update(|cx| crate::support::toast_keys(cx).is_empty())
        && started.elapsed() < std::time::Duration::from_secs(30)
    {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.run_until_parked();
    let out = cx.update(|cx| {
        crate::support::toast_keys(cx)
            .iter()
            .filter_map(|k| crate::support::toast_title(cx, k))
            .collect()
    });
    drop(server);
    out
}

#[gpui::test]
async fn manual_check_says_when_up_to_date(cx: &mut gpui::TestAppContext) {
    let notes = manual_check_notice(
        cx,
        200,
        release(
            "desktop-v0.0.0",
            &format!("{RELEASES_PAGE_PREFIX}tag/desktop-v0.0.0"),
            false,
            false,
        ),
    )
    .await;
    assert_eq!(notes.len(), 1, "{notes:?}");
}

#[gpui::test]
async fn manual_check_says_when_it_failed(cx: &mut gpui::TestAppContext) {
    let notes = manual_check_notice(cx, 500, serde_json::json!({})).await;
    assert_eq!(notes.len(), 1, "{notes:?}");
}

// ---- update channels ----

use settings::UpdateChannel;

fn rel(tag: &str, draft: bool, prerelease: bool) -> serde_json::Value {
    release(
        tag,
        &format!("{RELEASES_PAGE_PREFIX}tag/{tag}"),
        draft,
        prerelease,
    )
}

/// A checker on `current` whose `latest` and list endpoints serve the
/// given releases (the list newest first, like the GitHub API).
async fn channel_server(
    latest: serde_json::Value,
    list: Vec<serde_json::Value>,
) -> (MockServer, String) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(latest))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(&server)
        .await;
    let base = format!("{}/releases/latest", server.uri());
    (server, base)
}

async fn check_on(base: &str, current: &str, channel: UpdateChannel) -> UpdateStatus {
    let dir = tempfile::tempdir().unwrap();
    let c = UpdateChecker::new(
        Url::parse(base).unwrap(),
        semver::Version::parse(current).unwrap(),
        dir.path().join("updates.json"),
    );
    c.check_on(Timestamp::now(), channel).await
}

fn offered(status: UpdateStatus) -> String {
    match status {
        UpdateStatus::Available { version, .. } => version.to_string(),
        other => panic!("expected available, got {other:?}"),
    }
}

#[tokio::test]
async fn stable_channel_ignores_prereleases_in_the_list() {
    let (_s, base) = channel_server(
        rel("desktop-v0.5.0", false, false),
        vec![
            rel("desktop-v0.6.0-beta.3", false, true),
            rel("desktop-v0.5.0", false, false),
        ],
    )
    .await;
    assert_eq!(
        check_on(&base, "0.5.0", UpdateChannel::Stable).await,
        UpdateStatus::UpToDate
    );
}

#[tokio::test]
async fn beta_channel_with_only_stable_releases_offers_the_stable() {
    let (_s, base) = channel_server(
        rel("desktop-v0.6.0", false, false),
        vec![
            rel("desktop-v0.6.0", false, false),
            rel("desktop-v0.5.0", false, false),
        ],
    )
    .await;
    assert_eq!(
        offered(check_on(&base, "0.5.0", UpdateChannel::Beta).await),
        "0.6.0"
    );
}

#[tokio::test]
async fn beta_newer_than_stable_is_offered_on_beta() {
    let (_s, base) = channel_server(
        rel("desktop-v0.5.0", false, false),
        vec![
            rel("desktop-v0.6.0-beta.2", false, true),
            rel("desktop-v0.6.0-beta.1", false, true),
            rel("desktop-v0.5.0", false, false),
        ],
    )
    .await;
    assert_eq!(
        offered(check_on(&base, "0.5.0", UpdateChannel::Beta).await),
        "0.6.0-beta.2"
    );
    // The next beta beats the one installed; the same one is up to date.
    assert_eq!(
        offered(check_on(&base, "0.6.0-beta.1", UpdateChannel::Beta).await),
        "0.6.0-beta.2"
    );
    assert_eq!(
        check_on(&base, "0.6.0-beta.2", UpdateChannel::Beta).await,
        UpdateStatus::UpToDate
    );
}

#[tokio::test]
async fn beta_numbers_compare_numerically_not_by_list_order() {
    let (_s, base) = channel_server(
        rel("desktop-v0.5.0", false, false),
        vec![
            rel("desktop-v0.6.0-beta.2", false, true),
            rel("desktop-v0.6.0-beta.10", false, true),
        ],
    )
    .await;
    assert_eq!(
        offered(check_on(&base, "0.5.0", UpdateChannel::Beta).await),
        "0.6.0-beta.10"
    );
}

#[tokio::test]
async fn stable_newer_than_beta_wins_on_beta_channel() {
    let (_s, base) = channel_server(
        rel("desktop-v0.6.0", false, false),
        vec![
            rel("desktop-v0.6.0", false, false),
            rel("desktop-v0.6.0-beta.4", false, true),
        ],
    )
    .await;
    assert_eq!(
        offered(check_on(&base, "0.6.0-beta.4", UpdateChannel::Beta).await),
        "0.6.0"
    );
}

#[tokio::test]
async fn drafts_and_non_desktop_tags_are_ignored_on_beta() {
    let (_s, base) = channel_server(
        rel("desktop-v0.5.0", false, false),
        vec![
            rel("desktop-v0.9.0-beta.1", true, true),
            rel("client-plugin-giphy-v9.0.0", false, false),
            rel("android-v9.0.0", false, false),
            rel("v9.0.0", false, false),
            rel("desktop-v0.6.0-beta.1", false, true),
        ],
    )
    .await;
    assert_eq!(
        offered(check_on(&base, "0.5.0", UpdateChannel::Beta).await),
        "0.6.0-beta.1"
    );
}

#[tokio::test]
async fn beta_ignores_a_foreign_release_url() {
    let mut foreign = rel("desktop-v0.9.0", false, false);
    foreign["html_url"] = "https://example.com/releases/tag/desktop-v0.9.0".into();
    let (_s, base) = channel_server(rel("desktop-v0.5.0", false, false), vec![foreign]).await;
    assert_eq!(
        check_on(&base, "0.5.0", UpdateChannel::Beta).await,
        UpdateStatus::UpToDate
    );
}

#[tokio::test]
async fn leaving_beta_never_downgrades() {
    // Installed 0.6.0-beta.3; stable is still 0.5.0.
    let (_s, base) = channel_server(
        rel("desktop-v0.5.0", false, false),
        vec![
            rel("desktop-v0.6.0-beta.3", false, true),
            rel("desktop-v0.5.0", false, false),
        ],
    )
    .await;
    assert_eq!(
        check_on(&base, "0.6.0-beta.3", UpdateChannel::Stable).await,
        UpdateStatus::UpToDate
    );
    // The stable of the same X.Y.Z is greater than its betas.
    let (_s2, base2) = channel_server(
        rel("desktop-v0.6.0", false, false),
        vec![rel("desktop-v0.6.0", false, false)],
    )
    .await;
    assert_eq!(
        offered(check_on(&base2, "0.6.0-beta.3", UpdateChannel::Stable).await),
        "0.6.0"
    );
}

#[tokio::test]
async fn beta_list_failure_is_failed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let base = format!("{}/releases/latest", server.uri());
    assert_eq!(
        check_on(&base, "0.5.0", UpdateChannel::Beta).await,
        UpdateStatus::Failed
    );
}

#[tokio::test]
async fn beta_offer_carries_its_package() {
    let tag = "desktop-v0.6.0-beta.2";
    let dl = format!("https://github.com/oscarbc96/parla/releases/download/{tag}/");
    let mut r = rel(tag, false, true);
    r["assets"] = serde_json::json!([
        {"name": "Parla-0.6.0-beta.2-macos-universal.dmg", "browser_download_url": format!("{dl}Parla-0.6.0-beta.2-macos-universal.dmg"), "size": 1},
        {"name": "Parla-0.6.0-beta.2-macos-universal.dmg.minisig", "browser_download_url": format!("{dl}Parla-0.6.0-beta.2-macos-universal.dmg.minisig"), "size": 1},
    ]);
    let (_s, base) = channel_server(rel("desktop-v0.5.0", false, false), vec![r]).await;
    match check_on(&base, "0.5.0", UpdateChannel::Beta).await {
        UpdateStatus::Available { package, .. } => {
            assert_eq!(package.expect("package").tag, tag);
        }
        other => panic!("expected available, got {other:?}"),
    }
}

#[test]
fn skip_works_with_beta_tags() {
    let beta2 = semver::Version::parse("0.6.0-beta.2").unwrap();
    let beta3 = semver::Version::parse("0.6.0-beta.3").unwrap();
    let stable = semver::Version::parse("0.6.0").unwrap();
    let skip = Some("desktop-v0.6.0-beta.2");
    assert!(!should_show_available(&beta2, skip));
    assert!(should_show_available(&beta3, skip));
    assert!(should_show_available(&stable, skip));
}

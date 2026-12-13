//! An official plugin the signed index blocks is stopped and turned off: a
//! refreshed index blocks a running plugin once (one toast notice), the
//! cached index keeps it blocked on the next start, and a block naming
//! another version leaves it alone.
//!
//! The packages are dummy components with an official id, as in
//! `plugins_versions`.

use std::sync::{Arc, Mutex};

use client_plugin_host::backend::{ApiError, UiReply, UiRequest};
use futures::future::BoxFuture;
use parla::plugins::index::{INDEX_FILE, SIG_FILE, index_url, trusted_comment};
use parla::plugins::manager::{BlockNotice, PluginBlock, PluginManager};
use parla::plugins::ui::UiSink;
use settings::PluginsSettings;
use store::AppStore;

use crate::plugins_versions::{Harness, Net, install, installed, runtime, sign, v};

/// Records the plugins the manager says stopped and the notice pings.
#[derive(Default)]
struct Recording {
    stopped: Mutex<Vec<String>>,
    pings: Mutex<usize>,
}

impl UiSink for Recording {
    fn call(&self, _: &str, _: UiRequest) -> BoxFuture<'_, Result<UiReply, ApiError>> {
        Box::pin(async { Err(ApiError::Unsupported) })
    }

    fn stopped(&self, plugin: &str) {
        self.stopped.lock().unwrap().push(plugin.to_owned());
    }

    fn pin_notices(&self) {
        *self.pings.lock().unwrap() += 1;
    }
}

/// Serves the current index again as `sequence` with `blocked`.
fn republish(h: &Harness, sequence: u64, blocked: serde_json::Value) {
    let mut answers = h.net.answers.lock().unwrap();
    let mut index: serde_json::Value =
        serde_json::from_slice(&answers[&index_url(INDEX_FILE)]).unwrap();
    index["sequence"] = sequence.into();
    index["blocked"] = blocked;
    let bytes = serde_json::to_vec_pretty(&index).unwrap();
    let sig = sign(&h.keys, &bytes, &trusted_comment(sequence));
    answers.insert(index_url(INDEX_FILE), bytes);
    answers.insert(index_url(SIG_FILE), sig.into_bytes());
}

/// A harness with giphy `0.1.0` installed from the first index.
fn with_installed() -> Harness {
    let h = Harness::new(&[]);
    let m = h.manager();
    install(&m, Some("0.1.0"));
    assert_eq!(installed(&m), Some(v("0.1.0")));
    h
}

fn launch(m: &PluginManager) {
    let rt = runtime();
    rt.block_on(m.refresh(&PluginsSettings::default()));
    rt.block_on(m.wait_launch_tasks());
}

fn row_state(h: &Harness) -> String {
    runtime()
        .block_on(h.store.plugins())
        .unwrap()
        .iter()
        .find(|r| &*r.id == "giphy")
        .map(|r| r.state.to_string())
        .unwrap()
}

fn bad() -> serde_json::Value {
    serde_json::json!([{
        "id": "giphy",
        "version": "0.1.0",
        "reason": "it leaks API keys",
        "advisory": "https://example.org/advisory",
        "malicious": false
    }])
}

fn notice() -> BlockNotice {
    BlockNotice {
        id: "giphy".to_owned(),
        name: "GIPHY".to_owned(),
        block: PluginBlock {
            reason: "it leaks API keys".to_owned(),
            advisory: Some("https://example.org/advisory".to_owned()),
            malicious: false,
        },
    }
}

#[test]
fn a_refreshed_index_stops_and_blocks_the_installed_plugin_once() {
    let h = with_installed();
    republish(&h, 2, bad());
    let ui = Arc::new(Recording::default());
    let m = h.manager_with(ui.clone());
    launch(&m);

    assert_eq!(installed(&m), Some(v("0.1.0")), "it stays installed");
    assert_eq!(m.block_of("giphy"), Some(notice().block));
    assert_eq!(row_state(&h), "blocked");
    assert_eq!(*ui.stopped.lock().unwrap(), vec!["giphy".to_owned()]);
    assert_eq!(m.take_block_notices(), vec![notice()]);
    assert!(m.take_block_notices().is_empty(), "one notice only");
    assert!(*ui.pings.lock().unwrap() >= 1, "the app is told to show it");

    // The same index again changes nothing and says nothing more.
    runtime().block_on(m.refresh_index());
    assert!(m.take_block_notices().is_empty());
    assert_eq!(ui.stopped.lock().unwrap().len(), 1);
}

#[test]
fn a_plugin_running_when_the_index_arrives_is_blocked_too() {
    let h = with_installed();
    let m = h.manager();
    launch(&m);
    assert_eq!(m.block_of("giphy"), None);
    republish(&h, 2, bad());
    let rt = runtime();
    rt.block_on(m.refresh_index());
    assert_eq!(m.block_of("giphy"), Some(notice().block));
    assert_eq!(row_state(&h), "blocked");
    assert_eq!(m.take_block_notices(), vec![notice()]);
}

#[test]
fn a_blocked_plugin_stays_blocked_from_the_cached_index_without_a_new_notice() {
    let h = with_installed();
    republish(&h, 2, bad());
    let first = h.manager();
    launch(&first);
    assert_eq!(first.take_block_notices().len(), 1);
    drop(first);

    // Offline: only the cache the first start wrote.
    let offline = h.manager_over(Arc::new(Net::default()), Arc::new(parla::plugins::ui::NoUi));
    launch(&offline);
    assert_eq!(offline.block_of("giphy"), Some(notice().block));
    assert!(offline.take_block_notices().is_empty());
    assert_eq!(row_state(&h), "blocked");
}

#[test]
fn the_cached_index_blocks_a_plugin_whose_row_does_not_say_so_yet() {
    let h = with_installed();
    republish(&h, 2, bad());
    // The cache holds the newer index (a fetch the last session made
    // after the plugin loaded); the row still says installed.
    let answers = h.net.answers.lock().unwrap();
    std::fs::write(h.data.join(INDEX_FILE), &answers[&index_url(INDEX_FILE)]).unwrap();
    std::fs::write(h.data.join(SIG_FILE), &answers[&index_url(SIG_FILE)]).unwrap();
    drop(answers);
    assert_eq!(row_state(&h), "installed");

    let offline = h.manager_over(Arc::new(Net::default()), Arc::new(parla::plugins::ui::NoUi));
    launch(&offline);
    assert_eq!(offline.block_of("giphy"), Some(notice().block));
    assert_eq!(offline.take_block_notices(), vec![notice()]);
    assert_eq!(row_state(&h), "blocked");
}

#[test]
fn a_block_of_every_version_names_the_plugin() {
    let h = with_installed();
    republish(
        &h,
        2,
        serde_json::json!([{ "id": "giphy", "reason": "gone" }]),
    );
    let m = h.manager();
    launch(&m);
    let block = m.block_of("giphy").expect("blocked");
    assert_eq!(block.reason, "gone");
    assert_eq!(block.advisory, None);
}

#[test]
fn another_version_or_plugin_is_left_alone() {
    let h = with_installed();
    republish(
        &h,
        2,
        serde_json::json!([
            { "id": "giphy", "version": "0.1.1", "reason": "other version" },
            { "id": "klipy", "reason": "other plugin" },
        ]),
    );
    let ui = Arc::new(Recording::default());
    let m = h.manager_with(ui.clone());
    launch(&m);
    assert_eq!(m.block_of("giphy"), None);
    assert!(m.take_block_notices().is_empty());
    assert!(ui.stopped.lock().unwrap().is_empty());
    assert_eq!(row_state(&h), "installed");
}

#[gpui::test]
async fn the_toast_says_what_was_turned_off_and_offers_the_advisory(cx: &mut gpui::TestAppContext) {
    use crate::plugin_stopped::{draw, titles, window};
    let (_dir, cx) = window(cx);
    draw(cx);
    cx.update(|_, cx| {
        let toast = parla::plugins::pin_notice::block_toast(&notice(), cx);
        components::Toasts::push(cx, toast);
    });
    draw(cx);
    assert_eq!(
        titles(cx),
        ["GIPHY was turned off: it leaks API keys"],
        "the reason is in the sentence"
    );
    assert!(cx.debug_bounds("toast-action-0").is_some(), "Learn more");
    assert!(cx.debug_bounds("toast-action-1").is_none());
}

#[gpui::test]
async fn a_toast_without_a_reason_still_reads_whole(cx: &mut gpui::TestAppContext) {
    use crate::plugin_stopped::{draw, titles, window};
    let (_dir, cx) = window(cx);
    draw(cx);
    let mut n = notice();
    n.block = PluginBlock {
        reason: String::new(),
        advisory: None,
        malicious: false,
    };
    cx.update(|_, cx| {
        let toast = parla::plugins::pin_notice::block_toast(&n, cx);
        components::Toasts::push(cx, toast);
    });
    draw(cx);
    assert_eq!(
        titles(cx),
        ["GIPHY was turned off: it is no longer considered safe"]
    );
    assert!(cx.debug_bounds("toast-action-0").is_some(), "Review");
}

//! The links of a message are read from its parsed text once, not on every
//! frame: the preview service keeps them per message while its content is
//! the same, in a bounded cache.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use domain::test_support::{cid, msg};
use domain::{Block, ContentParser, Inline, Message, RichText, Style};
use parla::plugins::manager::{ManagerConfig, PluginManager};
use parla::plugins::previews::{LinkPreviews, MAX_URL_ENTRIES};
use parla::plugins::secrets::MemorySecrets;
use settings::{ConfigPaths, PluginsSettings};
use store::MemoryAppStore;

/// Counts parses; a text that starts with `https://` is one link.
struct Counting(Arc<AtomicUsize>);

impl ContentParser for Counting {
    fn parse(&self, m: &Message) -> RichText {
        self.0.fetch_add(1, Ordering::SeqCst);
        if !m.text.starts_with("https://") {
            return RichText::plain(&m.text);
        }
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(vec![Inline::Link {
                url: m.text.clone(),
                label: None,
                style: Style::default(),
            }])]),
        }
    }
}

fn manager(dir: &std::path::Path) -> PluginManager {
    let paths = ConfigPaths::at(dir);
    let config = ManagerConfig::new(dir.join("cache"), paths.settings.clone())
        .with_deadline_scale(crate::support::TEST_DEADLINE_SCALE)
        .with_plugins_dir(paths.plugins_dir.clone())
        .with_store(Arc::new(MemoryAppStore::default()))
        .with_compiler_program(PathBuf::from(env!("CARGO_BIN_EXE_parla")));
    let secrets = Arc::new(MemorySecrets::new());
    PluginManager::with_parts(
        config,
        secrets.clone(),
        secrets,
        Arc::new(parla::plugins::backend::HttpTransport::new()),
    )
}

#[gpui::test]
fn a_message_without_links_is_parsed_once_across_draws(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let manager = manager(dir.path());
    let plugins = PluginsSettings::default();
    let previews = LinkPreviews::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let parser = Counting(calls.clone());
    let m = msg("C1", "1000.000001", "no links here");
    // `update` needs `&mut` only on some platforms.
    #[allow(unused_mut)]
    let mut draw = |m: &Message| {
        cx.update(|cx| {
            previews.collect(
                &manager,
                &plugins,
                m,
                &parser,
                cid("C1"),
                std::sync::Arc::new(|_: &mut gpui::App| {}),
                cx,
            )
        })
    };
    assert!(draw(&m).is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // The second frame, and the copy the timeline hands over, parse nothing.
    assert!(draw(&m).is_empty());
    assert!(draw(&m.clone()).is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn links_are_read_again_only_when_the_message_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let manager = manager(dir.path());
    let plugins = PluginsSettings::default();
    let previews = LinkPreviews::default();
    let calls = Arc::new(AtomicUsize::new(0));
    let parser = Counting(calls.clone());
    let mut m = msg("C1", "1000.000001", "https://example.test/a");
    assert_eq!(
        previews.urls(&m, &parser).as_ref(),
        ["https://example.test/a"]
    );
    // The menu's offer and its request read the same cached links.
    previews.offer(&manager, &plugins, &m, &parser);
    previews.request(&manager, &plugins, &m, &parser);
    previews.offer(&manager, &plugins, &m, &parser);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // Replaced without an edit stamp: new text, then a new extension.
    m.text = "https://example.test/b".into();
    assert_eq!(
        previews.urls(&m, &parser).as_ref(),
        ["https://example.test/b"]
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    m.ext = domain::ProviderExt::new(7_u32);
    previews.urls(&m, &parser);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    // An edit with the same text and extension.
    m.edited = Some(domain::test_support::ts("1000.000900"));
    previews.urls(&m, &parser);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    previews.urls(&m, &parser);
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    assert_eq!(previews.url_entries(), 1);
}

#[test]
fn the_links_cache_is_bounded() {
    let previews = LinkPreviews::default();
    let parser = Counting(Arc::new(AtomicUsize::new(0)));
    for i in 0..MAX_URL_ENTRIES + 40 {
        previews.urls(&msg("C1", &format!("{i}.000001"), "x"), &parser);
    }
    assert_eq!(previews.url_entries(), MAX_URL_ENTRIES);
}

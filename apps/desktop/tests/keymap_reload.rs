//! Reloading the keymap clears every binding, so the bindings the components
//! need whatever the keymap says are put back.

use gpui::TestAppContext;
use settings::{ChangedFile, ConfigPaths};

fn contexts(cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| {
        cx.key_bindings()
            .borrow()
            .bindings()
            .filter_map(|b| b.predicate().map(|p| p.to_string()))
            .collect()
    })
}

#[gpui::test]
fn a_keymap_reload_keeps_the_focused_control_bindings(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| parla::init_without_watcher(cx, ConfigPaths::at(dir.path())));
    cx.update(|cx| parla::handle_change(cx, ChangedFile::Keymap));
    let found = contexts(cx);
    for context in ["CodeLanguageList", "ComposerButton"] {
        assert!(found.iter().any(|c| c == context), "{context} is unbound");
    }
}

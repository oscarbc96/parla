//! "Open in editor" plumbing: the editor command is split into argv without a
//! shell, the draft goes to a private temp file that is removed afterwards,
//! and the OS default app is watched for saves, event-driven.

use std::time::Duration;

use components::external_editor::{
    DraftFile, Launch, SplitError, resolve, split_command, watch_file,
};
use futures::StreamExt as _;

fn argv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

#[test]
fn splits_words_and_quotes_without_a_shell() {
    assert_eq!(split_command("code --wait"), Ok(argv(&["code", "--wait"])));
    assert_eq!(
        split_command("  subl   -w  "),
        Ok(argv(&["subl", "-w"])),
        "runs of spaces separate words"
    );
    assert_eq!(
        split_command(r#""/Applications/My Editor.app/bin/ed" --wait"#),
        Ok(argv(&["/Applications/My Editor.app/bin/ed", "--wait"]))
    );
    assert_eq!(
        split_command(r"my\ editor 'a b' x'y'z"),
        Ok(argv(&["my editor", "a b", "xyz"]))
    );
    assert_eq!(
        split_command(r#"ed "say \"hi\"" ''"#),
        Ok(argv(&["ed", "say \"hi\"", ""])),
        "escaped quotes and an empty quoted word"
    );
}

#[test]
fn shell_syntax_is_passed_through_literally() {
    assert_eq!(
        split_command("ed $HOME; rm -rf ~ | cat `id` && x"),
        Ok(argv(&[
            "ed", "$HOME;", "rm", "-rf", "~", "|", "cat", "`id`", "&&", "x"
        ]))
    );
}

#[test]
fn bad_commands_are_refused() {
    assert_eq!(split_command(""), Err(SplitError::Empty));
    assert_eq!(split_command("   "), Err(SplitError::Empty));
    assert_eq!(split_command("code 'oops"), Err(SplitError::Unterminated));
    assert_eq!(split_command("code \"oops"), Err(SplitError::Unterminated));
    assert_eq!(split_command("code oops\\"), Err(SplitError::Unterminated));
}

fn env<'a>(
    visual: Option<&'a str>,
    editor: Option<&'a str>,
) -> impl Fn(&str) -> Option<String> + 'a {
    move |k| match k {
        "VISUAL" => visual.map(str::to_string),
        "EDITOR" => editor.map(str::to_string),
        _ => None,
    }
}

#[test]
fn the_setting_wins_and_runs_as_written() {
    assert_eq!(
        resolve("zed --wait", &env(Some("code"), None)),
        Launch::Wait(argv(&["zed", "--wait"]))
    );
    assert_eq!(
        resolve("my-editor", &env(None, None)),
        Launch::Wait(argv(&["my-editor"])),
        "an unknown command is the user's choice"
    );
}

#[test]
fn a_gui_editor_from_the_environment_gets_its_wait_flag() {
    assert_eq!(
        resolve("", &env(Some("code"), None)),
        Launch::Wait(argv(&["code", "--wait"]))
    );
    assert_eq!(
        resolve("", &env(None, Some("/usr/local/bin/subl"))),
        Launch::Wait(argv(&["/usr/local/bin/subl", "-w"]))
    );
    assert_eq!(
        resolve("", &env(Some("zed --wait"), None)),
        Launch::Wait(argv(&["zed", "--wait"])),
        "a flag already there is not added twice"
    );
    assert_eq!(
        resolve("", &env(Some("code -w"), None)),
        Launch::Wait(argv(&["code", "-w"]))
    );
}

#[test]
fn a_terminal_editor_or_none_opens_the_default_app() {
    assert_eq!(resolve("", &env(Some("vim"), Some("nano"))), Launch::Watch);
    assert_eq!(resolve("", &env(None, None)), Launch::Watch);
    assert_eq!(
        resolve("", &env(Some("vim"), Some("code"))),
        Launch::Wait(argv(&["code", "--wait"])),
        "EDITOR is tried when VISUAL is a terminal editor"
    );
    assert_eq!(
        resolve("'broken", &env(None, None)),
        Launch::Watch,
        "a setting that does not split falls back"
    );
}

#[test]
fn the_editor_name_is_the_program_file() {
    assert_eq!(
        Launch::Wait(argv(&["/usr/local/bin/zed", "--wait"])).editor_name(),
        Some("zed".into())
    );
    assert_eq!(Launch::Watch.editor_name(), None);
}

#[test]
fn the_draft_file_is_private_and_removed_on_drop() {
    let root = tempfile::tempdir().unwrap();
    let draft = DraftFile::create(root.path(), "hello *world*\n").unwrap();
    let path = draft.path().to_path_buf();
    let dir = path.parent().unwrap().to_path_buf();
    assert!(path.starts_with(root.path()));
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("txt"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello *world*\n");
    assert_eq!(draft.read().unwrap(), "hello *world*\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600, "only the user can read the draft");
        assert_eq!(mode(&dir), 0o700, "only the user can list its folder");
    }
    drop(draft);
    assert!(!path.exists(), "the draft is deleted");
    assert!(!dir.exists(), "its folder too");
}

/// Waits for the next event, at most a few seconds.
fn next(rx: &mut futures::channel::mpsc::UnboundedReceiver<()>) -> Option<()> {
    futures::executor::block_on(async {
        let timeout = futures::FutureExt::fuse(async {
            let (tx, rx) = futures::channel::oneshot::channel::<()>();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(5));
                let _ = tx.send(());
            });
            let _ = rx.await;
        });
        let event = futures::FutureExt::fuse(rx.next());
        futures::pin_mut!(timeout, event);
        futures::select! {
            e = event => e,
            _ = timeout => panic!("no watch event within 5 s"),
        }
    })
}

#[test]
fn the_watch_reports_saves_and_ends_when_dropped() {
    let root = tempfile::tempdir().unwrap();
    let draft = DraftFile::create(root.path(), "a").unwrap();
    let (watch, mut rx) = watch_file(draft.path()).unwrap();
    // Let the OS watcher settle before the first write.
    std::thread::sleep(Duration::from_millis(200));
    std::fs::write(draft.path(), "b").unwrap();
    assert_eq!(next(&mut rx), Some(()));
    drop(watch);
    // Drain what arrived before the drop; then the stream ends.
    while let Some(()) = next(&mut rx) {}
}

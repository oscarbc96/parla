//! "Open in editor" plumbing: the editor command is split into argv without a
//! shell, the draft goes to a private temp file that is removed afterwards,
//! and the OS default app is watched for saves, event-driven.

use std::time::Duration;

use components::external_editor::{
    DraftFile, Launch, SplitError, inert_file_name, opens_with_system, resolve, safe_file_name,
    split_command, sweep_leftovers, watch_file,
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
fn a_known_gui_editor_in_the_setting_gets_its_wait_flag() {
    let none = env(None, None);
    let cases: &[(&str, &[&str])] = &[
        ("code", &["code", "--wait"]),
        ("subl -w", &["subl", "-w"]),
        ("/usr/bin/zeditor", &["/usr/bin/zeditor", "--wait"]),
        ("my-wrapper", &["my-wrapper"]),
        ("open -a TextEdit", &["open", "-a", "TextEdit"]),
        ("vim", &["vim"]),
        ("gedit -w", &["gedit", "-w"]),
        ("gedit", &["gedit", "--wait"]),
        ("nvim-qt", &["nvim-qt", "--nofork"]),
        ("neovide", &["neovide", "--no-fork"]),
        ("code-oss", &["code-oss", "--wait"]),
        ("vscodium", &["vscodium", "--wait"]),
        ("code --reuse-window", &["code", "--wait", "--reuse-window"]),
    ];
    for (setting, want) in cases {
        assert_eq!(
            resolve(setting, &none),
            Launch::Wait(argv(want)),
            "{setting}"
        );
    }
}

#[test]
fn gedit_w_from_the_environment_is_not_doubled() {
    assert_eq!(
        resolve("", &env(Some("gedit -w"), None)),
        Launch::Wait(argv(&["gedit", "-w"]))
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

#[test]
fn a_viewed_copy_keeps_the_file_name_privately() {
    let root = tempfile::tempdir().unwrap();
    let copy = DraftFile::create_named(root.path(), "theme_loader.rs", "fn main() {}\n").unwrap();
    let path = copy.path().to_path_buf();
    assert_eq!(
        path.file_name().and_then(|n| n.to_str()),
        Some("theme_loader.rs"),
        "the editor picks the language from the name"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fn main() {}\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }
    drop(copy);
    assert!(!path.exists());
}

#[test]
fn file_names_from_a_conversation_are_made_safe() {
    assert_eq!(safe_file_name("theme_loader.rs"), "theme_loader.rs");
    assert_eq!(safe_file_name("../../etc/passwd"), "passwd");
    assert_eq!(safe_file_name(r"..\..\boot.ini"), "boot.ini");
    assert_eq!(safe_file_name("a\u{0}b\nc.py"), "a_b_c.py");
    for bad in ["", "..", ".", "/", "   "] {
        assert_eq!(safe_file_name(bad), "snippet.txt", "{bad:?}");
    }
}

#[test]
fn leftovers_of_an_earlier_run_are_swept() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("editor");
    let outside = root.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "keep").unwrap();
    let a = DraftFile::create(&dir, "draft").unwrap();
    let b = DraftFile::create_named(&dir, "notes.md", "view").unwrap();
    // Kept on disk as if the app had crashed.
    let (a_dir, b_dir) = (a.dir().to_path_buf(), b.dir().to_path_buf());
    std::mem::forget(a);
    std::mem::forget(b);
    std::fs::write(dir.join("stray.txt"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
    sweep_leftovers(&dir);
    assert!(!a_dir.exists() && !b_dir.exists());
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        0,
        "the folder is empty"
    );
    assert!(
        outside.join("keep.txt").exists(),
        "a link is removed, not followed"
    );
    sweep_leftovers(&root.path().join("missing"));
}

#[test]
fn a_received_name_is_made_inert_for_the_system_opener() {
    for (name, want) in [
        ("notes.txt", "notes.txt"),
        ("README.MD", "README.MD"),
        ("a.Log", "a.Log"),
        ("run.command", "run.command.txt"),
        ("x.terminal", "x.terminal.txt"),
        ("a.bat", "a.bat.txt"),
        ("a.desktop", "a.desktop.txt"),
        ("page.html", "page.html.txt"),
        ("theme_loader.rs", "theme_loader.rs.txt"),
        ("Makefile", "Makefile.txt"),
        (".bashrc", ".bashrc.txt"),
        (".txt", ".txt.txt"),
        // Windows strips trailing dots and spaces: the real type is `bat`.
        ("a.bat.", "a.bat.txt"),
        ("a.bat. .", "a.bat.txt"),
        ("a.bat ", "a.bat.txt"),
        ("a.txt ", "a.txt"),
        ("a.txt.", "a.txt"),
        // An alternate data stream name is not a type.
        ("a.txt:evil.bat", "a.txt_evil.bat.txt"),
        ("", "snippet.txt"),
        ("..", "snippet.txt"),
        ("CON", "_CON.txt"),
        ("nul.md", "_nul.md"),
        ("../../x.sh", "x.sh.txt"),
    ] {
        assert_eq!(inert_file_name(name), want, "{name:?}");
    }
}

#[test]
fn an_editor_command_that_is_the_system_opener_counts_as_the_system_opener() {
    for setting in [
        "",
        "   ",
        "open",
        "/usr/bin/open",
        "env xdg-open",
        "env FOO=1 /usr/bin/open",
        "sh -c 'open \"$0\"'",
        "bash -c 'true; xdg-open \"$1\"'",
        "kde-open6",
        "kioclient6 exec",
        "mimeopen -n",
        "run-mailcap",
        "handlr open",
        "dde-open",
        "cygstart",
        "osascript -e x",
        "cmd /c start",
        "cmd /c",
        "cmd",
        "cmd /c code",
        "cmd /c \"start /wait\"",
        "cmd /c call start",
        "cmd /c \"\"",
        "kfmclient exec",
        "see",
        "mimeo",
        "rifle",
        "nautilus",
        "dolphin",
        "open -a Finder",
        "open -a",
        "open --args -a TextEdit",
        "open -R",
        "xdg-open",
        "gio open",
        "start",
        "C:/Windows/explorer.exe",
        "OPEN",
        "'open'",
    ] {
        assert!(opens_with_system(setting), "{setting:?}");
    }
    for setting in [
        "zed --wait",
        "code -w",
        "/usr/local/bin/subl -w",
        "vim",
        "/Applications/My Editor.app/bin/ed --wait",
        // The user chose a specific app.
        "open -a TextEdit",
        "open -b com.apple.TextEdit",
        "/usr/bin/open -a 'Sublime Text'",
        "open -na TextEdit",
        "code.cmd --wait",
    ] {
        assert!(!opens_with_system(setting), "{setting:?}");
    }
}

#[test]
fn safe_names_work_for_every_platform_and_every_launcher() {
    for (name, want) in [
        ("a.txt:evil.bat", "a.txt_evil.bat"),
        ("a<b>c|d\"e?f*g.rs", "a_b_c_d_e_f_g.rs"),
        ("a.rs.", "a.rs"),
        ("a.rs ", "a.rs"),
        ("CON", "_CON"),
        ("con.rs", "_con.rs"),
        ("Aux.tar.gz", "_Aux.tar.gz"),
        ("NUL ", "_NUL"),
        ("COM1.txt", "_COM1.txt"),
        ("LPT9", "_LPT9"),
        ("console.rs", "console.rs"),
        ("COM10.rs", "COM10.rs"),
        ("com0", "com0"),
        ("COM\u{b9}.txt", "_COM\u{b9}.txt"),
        ("lpt\u{b3}", "_lpt\u{b3}"),
        ("a&b^c%d!e.rs", "a_b_c_d_e.rs"),
    ] {
        assert_eq!(safe_file_name(name), want, "{name:?}");
    }
}

#[test]
fn long_names_are_capped_in_bytes_on_a_char_boundary_keeping_the_extension() {
    let long = format!("{}.rs", "a".repeat(400));
    let got = safe_file_name(&long);
    assert_eq!(got.len(), 255);
    assert!(got.ends_with(".rs"));
    // Multi-byte characters: never cut inside one.
    let wide = format!("{}.rs", "é".repeat(300));
    let got = safe_file_name(&wide);
    assert!(got.len() <= 255 && got.ends_with(".rs"), "{}", got.len());
    assert!(got.starts_with('é'));
    // The appended `.txt` counts too.
    let long = "b".repeat(300);
    let got = inert_file_name(&long);
    assert_eq!(got.len(), 255);
    assert!(got.ends_with(".txt"));
    let got = inert_file_name(&format!("{}.command", "c".repeat(300)));
    assert!(got.len() <= 255 && got.ends_with(".txt"), "{got}");
    // A huge "extension" is no extension; the name is just cut.
    let got = safe_file_name(&format!("a.{}", "x".repeat(400)));
    assert_eq!(got.len(), 255);
}

#[test]
fn a_cut_that_leaves_only_dots_falls_back_to_the_default_name() {
    let name = format!("{}{}", ".".repeat(300), "x".repeat(40));
    assert_eq!(safe_file_name(&name), "snippet.txt");
    assert_eq!(inert_file_name(&name), "snippet.txt");
}

#[test]
fn native_is_a_default_feature() {
    // "Open in editor" needs `native`; only the web build turns it off.
    const { assert!(cfg!(feature = "native")) };
}

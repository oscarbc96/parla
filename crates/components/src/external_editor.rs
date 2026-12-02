//! "Open in editor": the composer's draft goes to the user's own editor and
//! comes back when it finishes.
//!
//! The editor command (`composer.external_editor`, or a GUI editor named in
//! `$VISUAL` / `$EDITOR`) is split into argv here and started directly, never
//! through a shell; the draft's path is its last argument. Without a GUI
//! editor the file opens in the system's default text app, which never
//! exits for us, so the file is watched for saves instead (event-driven,
//! only while the session is open).
//!
//! The draft lives in a private folder (0700) holding one file (0600) under
//! the app's cache dir; dropping the [`DraftFile`] removes both.

use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::Global;
use notify::{EventKind, RecursiveMode, Watcher as _};

/// Why an editor command could not be split into words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitError {
    /// Nothing but whitespace.
    Empty,
    /// An open quote, or a trailing backslash.
    Unterminated,
}

/// Splits `command` into words the way a POSIX shell would, without any of
/// its expansions: whitespace separates words; single quotes keep
/// everything literally; double quotes keep everything but `\"` and `\\`;
/// a backslash outside quotes keeps the next character. `$`, `;`, `|`, `~`
/// and backticks are ordinary characters.
pub fn split_command(command: &str) -> Result<Vec<String>, SplitError> {
    let mut words = Vec::new();
    let mut word = String::new();
    // A quoted empty string (`''`) is still a word.
    let mut in_word = false;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '\\' => {
                word.push(chars.next().ok_or(SplitError::Unterminated)?);
                in_word = true;
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next().ok_or(SplitError::Unterminated)? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next().ok_or(SplitError::Unterminated)? {
                        '"' => break,
                        '\\' => match chars.next().ok_or(SplitError::Unterminated)? {
                            c @ ('"' | '\\') => word.push(c),
                            c => {
                                word.push('\\');
                                word.push(c);
                            }
                        },
                        c => word.push(c),
                    }
                }
            }
            c => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(word);
    }
    if words.is_empty() {
        return Err(SplitError::Empty);
    }
    Ok(words)
}

/// How the draft is edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// Run this argv (plus the file) and take the file back when it exits.
    Wait(Vec<String>),
    /// Open the file in the system's default text app and take each save.
    Watch,
}

impl Launch {
    /// The editor's program file name (`zed`), for the banner; `None` for
    /// the default app.
    pub fn editor_name(&self) -> Option<String> {
        match self {
            Launch::Wait(argv) => {
                let program = argv.first()?;
                Path::new(program)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            }
            Launch::Watch => None,
        }
    }
}

/// GUI editors known to run without a terminal: program name, the flags
/// that make it wait until the file is closed, and the one to add.
const GUI_EDITORS: &[(&str, &[&str], &str)] = &[
    ("code", &["--wait", "-w"], "--wait"),
    ("code-insiders", &["--wait", "-w"], "--wait"),
    ("codium", &["--wait", "-w"], "--wait"),
    ("cursor", &["--wait", "-w"], "--wait"),
    ("windsurf", &["--wait", "-w"], "--wait"),
    ("zed", &["--wait", "-w"], "--wait"),
    ("subl", &["-w", "--wait"], "-w"),
    ("mate", &["-w", "--wait"], "-w"),
    ("bbedit", &["-w", "--wait"], "--wait"),
    ("gvim", &["-f", "--nofork"], "-f"),
    ("mvim", &["-f", "--nofork"], "-f"),
    ("kate", &["-b", "--block"], "-b"),
    ("gedit", &["--wait"], "--wait"),
];

/// The argv for a GUI editor named in the environment, with its wait flag;
/// `None` for anything else (a terminal editor cannot run without one).
fn gui_editor(command: &str) -> Option<Vec<String>> {
    let mut argv = split_command(command).ok()?;
    let program = Path::new(argv.first()?).file_stem()?.to_string_lossy();
    let program = program.to_ascii_lowercase();
    let (_, waits, add) = GUI_EDITORS.iter().find(|(name, _, _)| *name == program)?;
    if !argv[1..].iter().any(|a| waits.contains(&a.as_str())) {
        argv.insert(1, (*add).to_string());
    }
    Some(argv)
}

/// Picks the editor: the `setting` as written when it is set, else a GUI
/// editor from `$VISUAL` then `$EDITOR` (read through `var`), else the
/// default app.
pub fn resolve(setting: &str, var: &dyn Fn(&str) -> Option<String>) -> Launch {
    if let Ok(argv) = split_command(setting) {
        return Launch::Wait(argv);
    }
    ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|k| var(k).and_then(|v| gui_editor(&v)))
        .map_or(Launch::Watch, Launch::Wait)
}

/// The draft on disk for one editing session: a private folder with one
/// file in it, both removed on drop.
pub struct DraftFile {
    dir: tempfile::TempDir,
    path: PathBuf,
}

impl DraftFile {
    /// Writes `text` to a new private file under `parent` (created if missing).
    pub fn create(parent: &Path, text: &str) -> io::Result<Self> {
        Self::create_named(parent, "draft.txt", text)
    }

    /// Like [`Self::create`], with the file called `name` (made safe with
    /// [`safe_file_name`]) so an editor picks the language from it.
    pub fn create_named(parent: &Path, name: &str, text: &str) -> io::Result<Self> {
        std::fs::create_dir_all(parent)?;
        let mut builder = tempfile::Builder::new();
        builder.prefix("draft-");
        // Created 0700: only the user can list the folder.
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let dir = builder.tempdir_in(parent)?;
        let path = dir.path().join(safe_file_name(name));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&path)?.write_all(text.as_bytes())?;
        Ok(Self { dir, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The folder holding only this file.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// The file's text now.
    pub fn read(&self) -> io::Result<String> {
        std::fs::read_to_string(&self.path)
    }
}

/// The last part of `name` (a file name from a conversation) with control
/// characters replaced, never a path, `.` or `..`; `snippet.txt` when
/// nothing usable is left.
pub fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| if c.is_control() { '_' } else { c })
        .collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "snippet.txt".into();
    }
    trimmed.to_string()
}

/// Empties `dir` (the editor copies of an earlier run), best effort: folders
/// are removed with what is in them, links as links, never followed. Run
/// once at app start, before any session can make a copy.
pub fn sweep_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let _ = if kind.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
    }
}

/// Opens `file` to read it in the user's editor (the code viewer's "Open in
/// editor"): the `setting` command when one is set, else the system's
/// default app for its type. Nothing comes back from the editor.
pub fn open_for_viewing(
    host: &EditorHost,
    setting: &str,
    file: &Path,
    cx: &mut gpui::App,
) -> io::Result<()> {
    match split_command(setting) {
        Ok(argv) => {
            let wait = (host.spawn)(&argv, file)?;
            // Reaps the editor process when it exits; nothing waits on it.
            std::thread::spawn(wait);
        }
        Err(_) => match &host.open {
            Some(open) => open(file),
            None => cx.open_with_system(file),
        },
    }
    Ok(())
}

/// Watches one draft file; dropping it stops the watch and ends its stream.
pub struct FileWatch {
    _watcher: notify::RecommendedWatcher,
}

/// Watches `file` for writes. The folder is watched (it holds only this
/// file) so an editor that saves by replacing the file is still seen. Each
/// change sends `()`; the stream ends when the [`FileWatch`] is dropped.
pub fn watch_file(file: &Path) -> notify::Result<(FileWatch, UnboundedReceiver<()>)> {
    let (tx, rx) = unbounded();
    let name = file.file_name().map(|n| n.to_os_string());
    let dir = file
        .parent()
        .ok_or_else(|| notify::Error::path_not_found().add_path(file.to_path_buf()))?;
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        if matches!(event.kind, EventKind::Access(_) | EventKind::Remove(_)) {
            return;
        }
        if event
            .paths
            .iter()
            .any(|p| p.file_name().map(|n| n.to_os_string()) == name)
        {
            let _ = tx.unbounded_send(());
        }
    })?;
    watcher.watch(dir, RecursiveMode::NonRecursive)?;
    Ok((FileWatch { _watcher: watcher }, rx))
}

/// Blocks until the editor exits; run on its own thread.
pub type Waiter = Box<dyn FnOnce() + Send>;
/// Starts an editor `argv` with the file as its last argument.
pub type SpawnFn = dyn Fn(&[String], &Path) -> io::Result<Waiter> + Send + Sync;
/// Opens a file in the system's default app.
pub type OpenFn = dyn Fn(&Path) + Send + Sync;
/// Reads an environment variable.
pub type VarFn = dyn Fn(&str) -> Option<String> + Send + Sync;

/// What "Open in editor" uses from the system. The app uses
/// [`EditorHost::system`] (also when the global is absent); tests pin a fake.
#[derive(Clone)]
pub struct EditorHost {
    pub spawn: Arc<SpawnFn>,
    /// `None`: the platform's open (`App::open_with_system`).
    pub open: Option<Arc<OpenFn>>,
    pub var: Arc<VarFn>,
    /// Where drafts are written.
    pub dir: PathBuf,
}

impl Global for EditorHost {}

impl EditorHost {
    /// Real processes, the real environment, the app's cache dir.
    pub fn system() -> Self {
        Self {
            spawn: Arc::new(spawn_editor),
            open: None,
            var: Arc::new(|k| std::env::var(k).ok()),
            dir: editor_dir(),
        }
    }
}

/// `<cache>/parla/editor`, beside the pasted uploads.
pub fn editor_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("parla")
        .join("editor")
}

/// Starts `argv` directly (no shell) with `file` appended.
fn spawn_editor(argv: &[String], file: &Path) -> io::Result<Waiter> {
    let (program, args) = argv
        .split_first()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .arg(file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(Box::new(move || {
        let _ = child.wait();
    }))
}

/// The edited text as the draft takes it back: an editor's added final
/// newline is dropped unless the draft had one.
pub fn returned_text(edited: String, original: &str) -> String {
    let mut t = edited;
    if !original.ends_with('\n') && t.ends_with('\n') {
        t.pop();
        if t.ends_with('\r') {
            t.pop();
        }
    }
    t
}

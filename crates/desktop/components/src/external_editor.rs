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

#[cfg(feature = "native")]
use std::fs::OpenOptions;
use std::io;
#[cfg(feature = "native")]
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::channel::mpsc::UnboundedReceiver;
#[cfg(feature = "native")]
use futures::channel::mpsc::unbounded;
use gpui::Global;
#[cfg(feature = "native")]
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
    ("gedit", &["--wait", "-w"], "--wait"),
    ("code-oss", &["--wait", "-w"], "--wait"),
    ("vscodium", &["--wait", "-w"], "--wait"),
    ("zeditor", &["--wait", "-w"], "--wait"),
    ("nvim-qt", &["--nofork"], "--nofork"),
    ("neovide", &["--no-fork"], "--no-fork"),
];

/// Adds the wait flag to `argv` when its program is a known GUI editor
/// without one; an unknown program is left as written. `None` when the
/// program is not a known GUI editor.
fn with_wait_flag(mut argv: Vec<String>) -> Option<Vec<String>> {
    let program = Path::new(argv.first()?).file_stem()?.to_string_lossy();
    let program = program.to_ascii_lowercase();
    let (_, waits, add) = GUI_EDITORS.iter().find(|(name, _, _)| *name == program)?;
    if !argv[1..].iter().any(|a| waits.contains(&a.as_str())) {
        argv.insert(1, (*add).to_string());
    }
    Some(argv)
}

/// The argv for a GUI editor named in the environment, with its wait flag;
/// `None` for anything else (a terminal editor cannot run without one).
fn gui_editor(command: &str) -> Option<Vec<String>> {
    with_wait_flag(split_command(command).ok()?)
}

/// Picks the editor: the `setting` when it is set (a known GUI editor gets
/// its wait flag if missing, anything else runs as written), else a GUI
/// editor from `$VISUAL` then `$EDITOR` (read through `var`), else the
/// default app.
pub fn resolve(setting: &str, var: &dyn Fn(&str) -> Option<String>) -> Launch {
    if let Ok(argv) = split_command(setting) {
        return Launch::Wait(with_wait_flag(argv.clone()).unwrap_or(argv));
    }
    ["VISUAL", "EDITOR"]
        .iter()
        .find_map(|k| var(k).and_then(|v| gui_editor(&v)))
        .map_or(Launch::Watch, Launch::Wait)
}

/// The draft on disk for one editing session: a private folder with one
/// file in it, both removed on drop.
#[cfg(feature = "native")]
pub struct DraftFile {
    dir: tempfile::TempDir,
    path: PathBuf,
}

#[cfg(feature = "native")]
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

/// Without the `native` feature (the web build) there is no file system to
/// hold a draft: nothing can be created, so no session ever starts.
#[cfg(not(feature = "native"))]
pub struct DraftFile {
    path: PathBuf,
}

#[cfg(not(feature = "native"))]
impl DraftFile {
    pub fn create(parent: &Path, text: &str) -> io::Result<Self> {
        Self::create_named(parent, "draft.txt", text)
    }

    pub fn create_named(_parent: &Path, _name: &str, _text: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    pub fn read(&self) -> io::Result<String> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The longest file name kept, in bytes (what common file systems allow).
const NAME_MAX_BYTES: usize = 255;

/// Longest extension kept whole when a long name is shortened.
const EXT_KEEP_MAX_BYTES: usize = 32;

/// Names Windows reserves for devices, with or without an extension.
const WINDOWS_RESERVED: &[&str] = &[
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "CONIN$",
    "CONOUT$",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

/// `name` cut to `max` bytes on a character boundary, keeping a short
/// extension (`.rs`) whole and shortening what is before it. Trailing dots
/// and spaces left by the cut are dropped; `snippet.txt` when nothing is left.
fn cap_name(name: &str, max: usize) -> String {
    let capped = cut_name(name, max);
    let trimmed = capped.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        "snippet.txt".into()
    } else {
        trimmed.to_string()
    }
}

fn cut_name(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() < EXT_KEEP_MAX_BYTES => {
            (stem, &name[stem.len()..])
        }
        _ => (name, ""),
    };
    let room = max - ext.len();
    let mut end = room.min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", &stem[..end])
}

/// The last part of `name` (a file name from a conversation) made safe on
/// every platform: control characters and `: < > | " ? * & ^ % !` replaced
/// with `_` (`:` starts a Windows alternate data stream; the rest are special
/// to a Windows shell), trailing dots and spaces
/// dropped (Windows strips them), a Windows device name (`CON`, `nul.txt`)
/// prefixed with `_`, and at most 255 bytes with the extension kept. Never a
/// path, `.` or `..`; `snippet.txt` when nothing usable is left.
pub fn safe_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    ':' | '<' | '>' | '|' | '"' | '?' | '*' | '&' | '^' | '%' | '!'
                )
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = clean.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "snippet.txt".into();
    }
    let base = trimmed.split('.').next().unwrap_or_default().trim_end();
    let reserved = WINDOWS_RESERVED
        .iter()
        .any(|r| r.eq_ignore_ascii_case(base));
    let named = if reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    };
    cap_name(&named, NAME_MAX_BYTES)
}

/// Extensions treated as plain text (never a program).
const INERT_EXTENSIONS: &[&str] = &["txt", "md", "log"];

/// `name` (from a conversation) made safe to hand to the system's default
/// app: [`safe_file_name`], then `.txt` appended unless the extension is
/// `txt`, `md` or `log` (any case), within 255 bytes. A sender cannot pick a
/// type the OS would run (`.command`, `.terminal`, `.bat`, `.desktop`,
/// `.html`, ...). It lowers the risk; it does not promise an app never
/// treats the text specially.
pub fn inert_file_name(name: &str) -> String {
    let safe = safe_file_name(name);
    let inert = safe.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && INERT_EXTENSIONS.iter().any(|i| i.eq_ignore_ascii_case(ext))
    });
    if inert {
        safe
    } else {
        cap_name(&format!("{safe}.txt"), NAME_MAX_BYTES)
    }
}

/// Programs that only forward the file to the system's default app.
const SYSTEM_OPENERS: &[&str] = &[
    "open",
    "xdg-open",
    "gio",
    "gnome-open",
    "kde-open",
    "kde-open5",
    "kde-open6",
    "kioclient",
    "kioclient5",
    "kioclient6",
    "exo-open",
    "gvfs-open",
    "mimeopen",
    "mimeo",
    "kfmclient",
    "see",
    "rifle",
    "nautilus",
    "dolphin",
    "run-mailcap",
    "handlr",
    "dde-open",
    "cygstart",
    "wslview",
    "osascript",
    "start",
    "explorer",
    "cmd",
    "powershell",
    "pwsh",
    "rundll32",
];

/// The program name in `word`: last path segment, lower case, without a
/// Windows executable suffix.
fn program_name(word: &str) -> String {
    let base = word
        .rsplit(['/', '\\', ':'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    ["exe", "cmd", "bat", "com"]
        .iter()
        .find_map(|e| base.strip_suffix(&format!(".{e}")))
        .map_or_else(|| base.clone(), str::to_string)
}

fn is_opener(word: &str) -> bool {
    SYSTEM_OPENERS.contains(&program_name(word).as_str())
}

/// Whether `args` (after the program) name an app for `open`: `-a`, `-b`,
/// `-na` or `-nb` followed by a value, before any `--args`, and that app is
/// not the file manager.
fn open_names_an_app(args: &[String]) -> bool {
    let end = args
        .iter()
        .position(|a| a == "--args")
        .unwrap_or(args.len());
    let args = &args[..end];
    args.iter().enumerate().any(|(i, a)| {
        matches!(a.as_str(), "-a" | "-b" | "-na" | "-nb")
            && args.get(i + 1).is_some_and(|v| {
                let v = v.to_ascii_lowercase();
                !v.starts_with('-')
                    && !matches!(v.as_str(), "finder" | "finder.app" | "com.apple.finder")
            })
    })
}

/// Whether opening a file under `setting` ends in the system's default app:
/// no usable command, or a command with a system opener anywhere in it (a
/// word of its own, or a word inside a `sh -c` string, so `env xdg-open` and
/// `sh -c 'open "$0"'` count; so does any `cmd`). One form names the app the
/// user chose and so does not count: `open -a App` / `open -b id` (not
/// Finder, and with a value before any `--args`). A direct `code.cmd` is not
/// `cmd`. Wrapper scripts are not looked into.
pub fn opens_with_system(setting: &str) -> bool {
    let Ok(argv) = split_command(setting) else {
        return true;
    };
    let Some(program) = argv.first() else {
        return true;
    };
    if program_name(program) == "open" && open_names_an_app(&argv[1..]) {
        return false;
    }
    argv.iter().any(|word| {
        word.split(|c: char| {
            !(c.is_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | '\\' | ':' | '+'))
        })
        .filter(|w| !w.is_empty())
        .any(is_opener)
    })
}

/// The name for the copy of a received file shown with `setting`: the
/// [`safe_file_name`] for an editor (so it picks the language), the
/// [`inert_file_name`] when the system opener gets it.
pub fn viewing_file_name(setting: &str, name: &str) -> String {
    if opens_with_system(setting) {
        inert_file_name(name)
    } else {
        safe_file_name(name)
    }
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
        // A command that is itself a system opener (`open`, `xdg-open`) still
        // runs, but the caller named the file inertly ([`viewing_file_name`]).
        Ok(argv) => {
            let wait = (host.spawn)(&argv, file)?;
            // Reaps the editor process when it exits; nothing waits on it.
            #[cfg(feature = "native")]
            std::thread::spawn(wait);
            #[cfg(not(feature = "native"))]
            drop(wait);
        }
        Err(_) => match &host.open {
            Some(open) => open(file),
            None => cx.open_with_system(file),
        },
    }
    Ok(())
}

/// Watches one draft file; dropping it stops the watch and ends its stream.
#[cfg(feature = "native")]
pub struct FileWatch {
    _watcher: notify::RecommendedWatcher,
}

/// Watches `file` for writes. The folder is watched (it holds only this
/// file) so an editor that saves by replacing the file is still seen. Each
/// change sends `()`; the stream ends when the [`FileWatch`] is dropped.
#[cfg(feature = "native")]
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

/// Without the `native` feature there is nothing to watch.
#[cfg(not(feature = "native"))]
pub struct FileWatch;

#[cfg(not(feature = "native"))]
pub fn watch_file(_file: &Path) -> io::Result<(FileWatch, UnboundedReceiver<()>)> {
    Err(io::ErrorKind::Unsupported.into())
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
    /// Real processes, the real environment, the app's cache dir. `None`
    /// where there is no folder to write drafts to (the browser app).
    pub fn system() -> Option<Self> {
        Some(Self {
            #[cfg(feature = "native")]
            spawn: Arc::new(spawn_editor),
            #[cfg(not(feature = "native"))]
            spawn: Arc::new(|_, _| Err(io::ErrorKind::Unsupported.into())),
            open: None,
            var: Arc::new(|k| std::env::var(k).ok()),
            dir: editor_dir()?,
        })
    }
}

/// Pinned as a global where there is no external editor: no host is made from
/// the system's, and the "Open in editor" button and action are left out. The
/// browser app has no filesystem or processes; tests pin it for that case.
pub struct NoEditorHost;

impl Global for NoEditorHost {}

/// The host "Open in editor" uses: the pinned one, else the system's; `None`
/// where there is no external editor ([`NoEditorHost`]).
pub fn host(cx: &gpui::App) -> Option<EditorHost> {
    if cx.has_global::<NoEditorHost>() {
        return None;
    }
    cx.try_global::<EditorHost>()
        .cloned()
        .or_else(EditorHost::system)
}

/// Whether [`host`] gives one, without building it: the composer asks on every
/// frame.
pub fn available(cx: &gpui::App) -> bool {
    // The system's host needs only a folder, and a native build always has one
    // (the temp folder is the fallback of [`editor_dir`]).
    !cx.has_global::<NoEditorHost>() && (cx.has_global::<EditorHost>() || cfg!(feature = "native"))
}

/// `<cache>/parla/editor`, beside the pasted uploads; `None` without a
/// folder to put it in.
pub fn editor_dir() -> Option<PathBuf> {
    #[cfg(feature = "native")]
    {
        editor_dir_in(dirs::cache_dir(), Some(&std::env::temp_dir))
    }
    #[cfg(not(feature = "native"))]
    {
        editor_dir_in(None, None)
    }
}

/// The editor folder under `cache`, else under what `temp` yields. `temp` is
/// only called when `cache` is missing, so a platform without a temp folder
/// passes `None` and never reaches for one.
pub fn editor_dir_in(
    cache: Option<PathBuf>,
    temp: Option<&dyn Fn() -> PathBuf>,
) -> Option<PathBuf> {
    cache
        .or_else(|| temp.map(|t| t()))
        .map(|d| d.join("parla").join("editor"))
}

/// Starts `argv` directly (no shell) with `file` appended.
#[cfg(feature = "native")]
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

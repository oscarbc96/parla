//! Deleting local data: one workspace's files, or everything Parla stores.
//! "Remove all local data" also deletes the installed plugins under the config
//! directory, and the settings, keymap and themes only when asked.

use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use settings::WorkspaceKey;

/// The directories "Delete all data" empties. The config dir is not among them
/// (only its plugins, and on request its settings files, go).
#[derive(Clone, Debug)]
pub struct AppDirs {
    pub data: PathBuf,
    pub cache: PathBuf,
}

impl gpui::Global for AppDirs {}

impl AppDirs {
    /// The platform (or `PARLA_DATA_DIR` / `PARLA_CACHE_DIR`) locations.
    pub fn discover() -> Self {
        Self {
            data: settings::paths::data_dir(),
            cache: settings::paths::cache_dir(),
        }
    }
}

/// Why [`remove_dir_all_checked`] refused a path (shown in the log only).
#[derive(Debug)]
enum Unsafe {
    Relative,
    FilesystemRoot,
    HomeDir,
}

/// Removes a directory tree, refusing paths that cannot be Parla's own: empty,
/// relative, a filesystem root or the home directory. A missing path is fine.
pub fn remove_dir_all_checked(path: &Path) -> io::Result<()> {
    let refuse = |why: Unsafe| {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{why:?}"),
        ))
    };
    if !path.is_absolute() {
        return refuse(Unsafe::Relative);
    }
    if path.parent().is_none() {
        return refuse(Unsafe::FilesystemRoot);
    }
    if dirs::home_dir().is_some_and(|h| h == path) {
        return refuse(Unsafe::HomeDir);
    }
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Deletes `<cache>/media/<provider>/<id>/`.
pub fn remove_workspace_media(cache_root: &Path, ws: &WorkspaceKey) -> io::Result<()> {
    remove_dir_all_checked(&crate::media::workspace_media_dir(cache_root, ws))
}

/// Deletes the config directory's installed plugins and, when `settings` is
/// set, `settings.json` (and its schema), `keymap.json`, the themes and the
/// per-workspace settings. Kept settings lose the cloud AI consent: it goes
/// with the data, like the API keys. Missing files are fine.
pub fn remove_config(paths: &settings::ConfigPaths, settings: bool) -> io::Result<()> {
    remove_dir_all_checked(&paths.plugins_dir)?;
    if !settings {
        return withdraw_cloud_consent(&paths.settings);
    }
    for file in [&paths.settings, &paths.schema, &paths.keymap] {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    remove_dir_all_checked(&paths.themes_dir)?;
    remove_dir_all_checked(&paths.workspaces_dir)
}

/// Removes `ai.cloud_consent`, `ai.opted_in` and `ai.semantic_search` from the kept
/// settings and, when they name a cloud provider, that provider with its
/// endpoint and model: the AI page comes back on Ollama's defaults rather
/// than a provider without its key.
fn withdraw_cloud_consent(file: &Path) -> io::Result<()> {
    let cloud = settings::layer_value(file, &["ai", "provider"])
        .and_then(|v| serde_json::from_value::<settings::AiProvider>(v).ok())
        .is_some_and(settings::AiProvider::is_cloud);
    settings::remove_key_in_file(file, &["ai", "cloud_consent"])?;
    // Semantic search is off again: its indexes went with the data.
    settings::remove_key_in_file(file, &["ai", "semantic_search"])?;
    // Opting a workspace in is consent too.
    settings::remove_key_in_file(file, &["ai", "opted_in"])?;
    if cloud {
        for key in ["provider", "endpoint", "model", "embeddings_model"] {
            settings::remove_key_in_file(file, &["ai", key])?;
        }
    }
    Ok(())
}

/// The plugins that may have secrets: every folder under the plugins dir
/// and every id with an entry in the settings, valid plugin ids only, sorted.
pub fn plugin_ids(
    paths: Option<&settings::ConfigPaths>,
    settings_ids: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let mut ids: Vec<String> = settings_ids.into_iter().collect();
    if let Some(entries) = paths.and_then(|p| std::fs::read_dir(&p.plugins_dir).ok()) {
        ids.extend(
            entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter_map(|e| e.file_name().into_string().ok()),
        );
    }
    ids.retain(|id| client_plugin_host::manifest::PluginId::parse(id).is_some());
    ids.sort();
    ids.dedup();
    ids
}

/// The folder name an export starts from (then `-1`, `-2`, ...).
const EXPORT_DIR: &str = "parla-settings";

/// Copies `settings.json`, `keymap.json` and the themes folder into a new
/// `parla-settings` folder under `parent` (never over an earlier export) and
/// returns it. Files that do not exist are skipped.
pub fn export_settings(paths: &settings::ConfigPaths, parent: &Path) -> io::Result<PathBuf> {
    let mut to = parent.join(EXPORT_DIR);
    let mut n = 1;
    while to.exists() {
        to = parent.join(format!("{EXPORT_DIR}-{n}"));
        n += 1;
    }
    std::fs::create_dir_all(&to)?;
    for file in [&paths.settings, &paths.keymap] {
        if file.is_file()
            && let Some(name) = file.file_name()
        {
            std::fs::copy(file, to.join(name))?;
        }
    }
    if paths.themes_dir.is_dir() {
        copy_dir(&paths.themes_dir, &to.join("themes"))?;
    }
    Ok(to)
}

/// Copies the files of `from` into `to`, recursively (symlinks skipped).
fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

/// Replaces `cx.quit()` after "Remove and quit" (tests count the request
/// instead of ending the test app).
pub struct QuitHook(pub Rc<dyn Fn(&mut gpui::App)>);

impl gpui::Global for QuitHook {}

/// Quits the app, or runs the [`QuitHook`] when one is set.
pub fn quit(cx: &mut gpui::App) {
    match cx.try_global::<QuitHook>().map(|h| h.0.clone()) {
        Some(f) => f(cx),
        None => cx.quit(),
    }
}

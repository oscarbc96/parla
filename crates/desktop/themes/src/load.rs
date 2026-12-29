//! Loading theme-family JSON (built-in or user) into the registry.

use std::path::{Path, PathBuf};

use crate::model::{ThemeKind, ThemeRegistry};
use crate::theme_json;

/// A theme file that could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeLoadError {
    /// The offending file.
    pub path: PathBuf,
    /// Human-readable reason.
    pub message: String,
}

/// Parses one theme-family file and inserts its themes as `kind` (replacing same-named
/// ones). Nothing is registered when the file cannot be parsed.
pub(crate) fn load_family_as(
    registry: &ThemeRegistry,
    bytes: &[u8],
    kind: ThemeKind,
) -> anyhow::Result<()> {
    for theme in theme_json::parse_family(bytes)? {
        registry.insert(theme.with_kind(kind));
    }
    Ok(())
}

/// Adds the themes of one theme-family file held in memory as user themes, for
/// a target without a filesystem. Nothing is registered when it does not parse.
pub fn load_user_family(registry: &ThemeRegistry, bytes: &[u8]) -> anyhow::Result<()> {
    load_family_as(registry, bytes, ThemeKind::User)
}

/// Loads every `*.json` theme file in `dir` into `registry`, in file-name order,
/// replacing the registry's user themes: one whose file is gone is forgotten and
/// a built-in it replaced comes back. A bad file is reported with its path and
/// skipped, and then nothing is forgotten (its themes keep their last good copy);
/// a missing directory yields no errors. A user theme with a built-in's name
/// replaces it.
pub fn load_user_themes(registry: &ThemeRegistry, dir: &Path) -> Vec<ThemeLoadError> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        registry.reload_user(Vec::new());
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    let mut errors = Vec::new();
    let mut user = Vec::new();
    for path in paths {
        let result = std::fs::read(&path)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| theme_json::parse_family(&bytes));
        match result {
            Ok(themes) => user.extend(themes.into_iter().map(|t| t.with_kind(ThemeKind::User))),
            Err(err) => errors.push(ThemeLoadError {
                path,
                message: format!("{err:#}"),
            }),
        }
    }
    if errors.is_empty() {
        registry.reload_user(user);
    } else {
        // A file being edited may be half-written: keep its last good themes
        // and only add or update, so the active theme does not flicker away.
        for theme in user {
            registry.insert(theme);
        }
    }
    errors
}

//! Config-error banner: the latest settings error and keymap/theme warnings.

use std::path::PathBuf;

use gpui::{Global, SharedString};
use settings::SettingsError;

/// Where a warning comes from; each source keeps its own list so a reload of
/// one file never drops the warnings of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WarningSource {
    Settings,
    Theme,
    Keymap,
    Disk,
    /// Bad values in the theme on screen (it still applies).
    ThemeValues,
}

/// A crash report from the previous run: its folder and the newest report's
/// opening lines, for the crash dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CrashNotice {
    pub dir: PathBuf,
    pub preview: Option<String>,
}

use crate::updates::UpdateNotice;

/// Latest problems with the user's config files. Cleared when the files are fixed.
#[derive(Default)]
pub struct ConfigBanner {
    /// The settings file is invalid; the last good settings stay active.
    pub error: Option<SettingsError>,
    /// Dropped keymap bindings and theme problems, already formatted.
    pub warnings: Vec<String>,
    /// Standing notices from the app (the MCP server's problems), already
    /// formatted; replaced by their owner, not by a config reload.
    pub notices: Vec<(&'static str, String)>,
    /// A crash report notice from the previous run.
    pub crash: Option<CrashNotice>,
    /// Plugins turned off at launch because the previous run closed while
    /// loading them, oldest first; the main window shows the first.
    pub plugins_off: Vec<crate::plugins::safe_mode::TurnedOff>,
    /// An available update.
    pub update: Option<UpdateNotice>,
    /// The user closed the banner; shown again on the next new problem.
    pub dismissed: bool,
    /// The warnings per source; `warnings` is rebuilt from all of them.
    sources: [Vec<String>; 5],
}

impl Global for ConfigBanner {}

impl ConfigBanner {
    /// One line for the banner, `path:line:col: message` for parse errors.
    pub fn line(&self) -> Option<SharedString> {
        if self.dismissed {
            return None;
        }
        if let Some(m) = self.message_line() {
            return Some(m);
        }
        self.update.as_ref().map(|u| u.text.clone().into())
    }

    /// The text of an error, warning or standing notice (no update, no crash).
    pub fn message_line(&self) -> Option<SharedString> {
        if let Some(e) = &self.error {
            return Some(e.to_string().into());
        }
        self.warnings
            .first()
            .or(self.notices.first().map(|(_, t)| t))
            .map(|w| w.clone().into())
    }

    /// Sets or clears the notice under `key` (its owner's id).
    pub fn set_notice(&mut self, key: &'static str, text: Option<String>) {
        self.notices.retain(|(k, _)| *k != key);
        if let Some(t) = text {
            self.notices.push((key, t));
            self.dismissed = false;
        }
    }

    /// Asks about the previous run's crash report (the crash dialog).
    pub fn set_crash_notice(&mut self, dir: PathBuf, preview: Option<String>) {
        self.crash = Some(CrashNotice { dir, preview });
    }

    /// Shows an available update with "Download" and "Skip this version" actions.
    pub fn set_update_notice(&mut self, notice: UpdateNotice) {
        self.update = Some(notice);
        self.dismissed = false;
    }

    /// Clears the update notice.
    pub fn clear_update_notice(&mut self) {
        self.update = None;
    }

    /// Replaces the settings error. A new error shows the banner again.
    pub(crate) fn set_error(&mut self, error: Option<SettingsError>) {
        if self.error != error {
            self.dismissed = false;
        }
        self.error = error;
    }

    pub(crate) fn warnings_of(&self, source: WarningSource) -> &[String] {
        &self.sources[source as usize]
    }

    /// Replaces the warnings of `source` and rebuilds the combined list. A
    /// changed set shows the banner again.
    pub(crate) fn set_warnings(&mut self, source: WarningSource, warnings: Vec<String>) {
        let slot = &mut self.sources[source as usize];
        if *slot != warnings {
            self.dismissed = false;
            *slot = warnings;
        }
        self.warnings = self.sources.iter().flatten().cloned().collect();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use settings::SettingsError;

    use super::ConfigBanner;

    #[test]
    fn dismissed_crash_yields_to_error() {
        let mut b = ConfigBanner::default();
        b.set_crash_notice(PathBuf::from("/tmp/crashes"), None);
        b.dismissed = true;
        b.set_error(Some(SettingsError::Type {
            path: PathBuf::from("settings.json"),
            pointer: "/x".into(),
            message: "bad".into(),
        }));
        assert_eq!(b.line().as_deref(), Some("settings.json: /x: bad"));
    }
}

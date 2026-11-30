//! The plugin browser's model (Settings › Plugins › Browse plugins, board
//! PluginRegistry): the official catalog as listings, which ones each tab
//! shows, what a search matches, the per-category counts and the capability
//! chips each card shows.
//!
//! There is no remote registry: Discover lists [`super::official::all`], the
//! plugins this build can install. No download counts or release dates are
//! known, so the board's Popular and New sorts are left out; the list keeps
//! the catalog's order.

use plugin_host::manifest::Manifest;
use semver::Version;

use super::official::OfficialKind;

/// The browser's three lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// Every official plugin.
    #[default]
    Discover,
    /// The installed ones.
    Installed,
    /// Installed ones whose catalog version is newer.
    Updates,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Discover, Tab::Installed, Tab::Updates];

    /// Stable id: control ids and catalog keys use it.
    pub fn id(self) -> &'static str {
        match self {
            Tab::Discover => "discover",
            Tab::Installed => "installed",
            Tab::Updates => "updates",
        }
    }
}

/// The categories, in nav order: one per [`OfficialKind`].
pub const CATEGORIES: [OfficialKind; 2] = [OfficialKind::Media, OfficialKind::Renderer];

/// Stable id of a category: control ids and catalog keys use it.
pub fn category_id(kind: OfficialKind) -> &'static str {
    match kind {
        OfficialKind::Media => "media",
        OfficialKind::Renderer => "renderer",
    }
}

/// One capability a card names, read from the plugin's manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chip {
    /// The https hosts it may reach.
    Network {
        hosts: usize,
    },
    /// Workspace areas it may read.
    Reads(usize),
    /// Workspace areas it may change (shown in the danger colours).
    Writes(usize),
    /// A local program it may run; `writes` when some of its commands post
    /// as the user.
    Exec {
        program: String,
        writes: bool,
    },
    Panel,
    Windows,
    Storage,
    Notifications,
    Clipboard,
}

impl Chip {
    /// Whether the chip names something that acts as the user.
    pub fn writes(&self) -> bool {
        match self {
            Chip::Writes(_) => true,
            Chip::Exec { writes, .. } => *writes,
            _ => false,
        }
    }
}

/// The chips of `manifest`, in a fixed order: network, workspace reads and
/// writes, programs, then the surfaces it may open.
pub fn chips(manifest: &Manifest) -> Vec<Chip> {
    let caps = &manifest.capabilities;
    let mut out = Vec::new();
    if !caps.network.is_empty() {
        out.push(Chip::Network {
            hosts: caps.network.len(),
        });
    }
    if !caps.workspace_read.is_empty() {
        out.push(Chip::Reads(caps.workspace_read.len()));
    }
    if !caps.workspace_write.is_empty() {
        out.push(Chip::Writes(caps.workspace_write.len()));
    }
    for rule in &caps.exec {
        out.push(Chip::Exec {
            program: rule.program.clone(),
            writes: !rule.write.is_empty(),
        });
    }
    for (on, chip) in [
        (caps.panel, Chip::Panel),
        (caps.windows, Chip::Windows),
        (caps.storage, Chip::Storage),
        (caps.notifications, Chip::Notifications),
        (caps.clipboard_write, Chip::Clipboard),
    ] {
        if on {
            out.push(chip);
        }
    }
    out
}

/// What a card's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Not installed: the install consent flow.
    Install,
    /// Installed and current: nothing to do here.
    Installed,
    /// Installed and older than the catalog: the install flow again.
    Update,
    /// This build has no package for it.
    Unavailable,
    /// Install or Update, but a program it declares does not resolve
    /// (the GitHub previewer without gh): the button is disabled.
    MissingProgram,
}

/// One official plugin as the browser lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub id: &'static str,
    pub title: String,
    /// The one-line description, in the active language.
    pub description: String,
    pub kind: OfficialKind,
    /// This build has a package for it.
    pub available: bool,
    /// The installed version, if it is installed.
    pub installed: Option<Version>,
    /// The catalog's (this build's package) version.
    pub latest: Option<Version>,
    pub chips: Vec<Chip>,
    /// Programs its manifest declares that do not resolve on this machine
    /// (the same check the manager makes before it downloads a package).
    pub missing_programs: Vec<String>,
}

impl Listing {
    /// Installed, and the catalog has a newer version.
    pub fn outdated(&self) -> bool {
        match (&self.installed, &self.latest) {
            (Some(installed), Some(latest)) => self.available && latest > installed,
            _ => false,
        }
    }

    pub fn action(&self) -> Action {
        let install = if self.outdated() {
            Action::Update
        } else if self.installed.is_some() {
            return Action::Installed;
        } else if self.available {
            Action::Install
        } else {
            return Action::Unavailable;
        };
        if self.missing_programs.is_empty() {
            install
        } else {
            Action::MissingProgram
        }
    }

    /// Whether tab `tab` lists it.
    pub fn in_tab(&self, tab: Tab) -> bool {
        match tab {
            Tab::Discover => true,
            Tab::Installed => self.installed.is_some(),
            Tab::Updates => self.outdated(),
        }
    }

    /// Every word of `query` appears in the title or the description,
    /// ignoring case. An empty query matches everything.
    pub fn matches(&self, query: &str) -> bool {
        let title = self.title.to_lowercase();
        let description = self.description.to_lowercase();
        query
            .split_whitespace()
            .map(str::to_lowercase)
            .all(|word| title.contains(&word) || description.contains(&word))
    }
}

/// The listings tab `tab` shows for `query`, in `category` (all when
/// `None`), in catalog order.
pub fn shown<'a>(
    all: &'a [Listing],
    tab: Tab,
    category: Option<OfficialKind>,
    query: &str,
) -> Vec<&'a Listing> {
    all.iter()
        .filter(|l| l.in_tab(tab) && l.matches(query))
        .filter(|l| category.is_none_or(|k| l.kind == k))
        .collect()
}

/// How many listings tab `tab` holds, before any search or category.
pub fn tab_count(all: &[Listing], tab: Tab) -> usize {
    all.iter().filter(|l| l.in_tab(tab)).count()
}

/// Per category (in [`CATEGORIES`] order), how many listings tab `tab`
/// shows for `query`.
pub fn category_counts(all: &[Listing], tab: Tab, query: &str) -> Vec<(OfficialKind, usize)> {
    CATEGORIES
        .iter()
        .map(|&kind| (kind, shown(all, tab, Some(kind), query).len()))
        .collect()
}

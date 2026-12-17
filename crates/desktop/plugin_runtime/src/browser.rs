//! The plugin browser's model (Settings › Plugins › Browse plugins, board
//! PluginRegistry): the official catalog as listings, which ones each tab
//! shows, what a search matches, the per-category counts and the capability
//! chips each card shows.
//!
//! There is no remote registry: Discover lists [`super::official::all`], the
//! plugins this build can install. No download counts or release dates are
//! known, so the board's Popular, New and Updated sorts are left out; the
//! list keeps the catalog's order.

use client_plugin_host::manifest::Manifest;
use components::icon::IconName;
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

    /// Its glyph in the store column.
    pub fn icon(self) -> IconName {
        match self {
            Tab::Discover => IconName::Grid,
            Tab::Installed => IconName::Check,
            Tab::Updates => IconName::Download,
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

/// A category's glyph in the store column.
pub fn category_icon(kind: OfficialKind) -> IconName {
    match kind {
        OfficialKind::Media => IconName::Image,
        OfficialKind::Renderer => IconName::Link,
    }
}

/// How many card columns fit a Settings window `window_width` wide: the
/// card area is what the Settings nav, the store column and the area's
/// side padding leave: two at the default size, three from about 1400
/// wide, one at the minimum.
pub fn grid_columns(window_width: f32) -> u16 {
    use themes::metrics;
    let area = window_width
        - f32::from(metrics::LAYOUT_SETTINGS_NAV)
        - f32::from(metrics::LAYOUT_PLUGIN_BROWSER_NAV)
        - 2.0 * f32::from(metrics::SPACE_8);
    let gap = f32::from(metrics::LAYOUT_INLINE_GAP);
    let fit = ((area + gap) / (f32::from(metrics::LAYOUT_PLUGIN_CARD_MIN) + gap)).floor();
    // `as` saturates: a negative or NaN width is 0, then 1.
    (fit.clamp(0.0, 3.0) as u16).max(1)
}

/// One capability a card names, read from the plugin's manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chip {
    /// The https hosts it may reach.
    Network {
        hosts: usize,
    },
    /// `*.name` entries: every site under that many domains. Drawn in the
    /// danger colours, like the consent card's own row for them.
    NetworkWildcard {
        domains: usize,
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
    /// Whether the chip names something that acts as the user, or reaches
    /// every site under a domain (drawn in the danger colours).
    pub fn writes(&self) -> bool {
        match self {
            Chip::Writes(_) | Chip::NetworkWildcard { .. } => true,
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
    let wild = caps.network.iter().filter(|h| h.is_wildcard()).count();
    let exact = caps.network.len() - wild;
    if exact > 0 {
        out.push(Chip::Network { hosts: exact });
    }
    if wild > 0 {
        out.push(Chip::NetworkWildcard { domains: wild });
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
    /// (the GitHub plugin without gh): the button is disabled.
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
    /// The newest version on its channel, whatever it is pinned to; `None`
    /// without a signed index.
    pub newest: Option<Version>,
    pub chips: Vec<Chip>,
    /// Programs its manifest declares that do not resolve on this machine
    /// (the same check the manager makes before it downloads a package).
    pub missing_programs: Vec<String>,
    /// The manifest's authors, joined; `None` when it names nobody.
    pub author: Option<String>,
    /// Its own glyph (the catalog's).
    pub glyph: IconName,
    /// The version the user pinned it to, if any.
    pub pinned: Option<Version>,
    /// The release line it follows.
    pub channel: settings::PluginChannel,
}

impl Listing {
    /// Installed, and the catalog has a newer version. A plugin pinned to
    /// the version it has installed has nothing to update to.
    pub fn outdated(&self) -> bool {
        match (&self.installed, &self.latest) {
            (Some(installed), Some(latest)) => {
                self.available && latest > installed && self.pinned.as_ref() != Some(installed)
            }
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

    /// The version its button offers to update to: the catalog's, when it
    /// is installed and older (even while a missing program disables it).
    pub fn update_to(&self) -> Option<&Version> {
        match self.action() {
            Action::Update => self.latest.as_ref(),
            Action::MissingProgram if self.installed.is_some() => self.latest.as_ref(),
            _ => None,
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

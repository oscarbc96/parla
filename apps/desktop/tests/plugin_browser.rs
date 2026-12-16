//! The plugin browser's model on Settings › Plugins: which official plugins
//! each tab lists, what the search matches, the category counts and the
//! capability chips read from a manifest.

use components::icon::IconName;
use parla::plugins::browser::{
    Action, Chip, Listing, Tab, category_counts, category_icon, chips, grid_columns, shown,
    tab_count,
};
use parla::plugins::official::{self, OfficialKind};

fn listing(
    id: &'static str,
    title: &str,
    description: &str,
    kind: OfficialKind,
    installed: Option<&str>,
    latest: Option<&str>,
) -> Listing {
    Listing {
        id,
        title: title.into(),
        description: description.into(),
        kind,
        available: latest.is_some(),
        installed: installed.map(|v| semver::Version::parse(v).unwrap()),
        latest: latest.map(|v| semver::Version::parse(v).unwrap()),
        newest: None,
        chips: Vec::new(),
        missing_programs: Vec::new(),
        author: None,
        glyph: IconName::Plug,
        pinned: None,
        channel: settings::PluginChannel::Stable,
    }
}

fn catalog() -> Vec<Listing> {
    vec![
        listing(
            "giphy",
            "GIPHY",
            "Search GIFs from GIPHY in the composer.",
            OfficialKind::Media,
            Some("0.1.0"),
            Some("0.2.0"),
        ),
        listing(
            "klipy",
            "KLIPY",
            "Search GIFs and stickers from KLIPY.",
            OfficialKind::Media,
            None,
            Some("0.1.0"),
        ),
        listing(
            "github",
            "GitHub",
            "Previews pasted github.com links over the GitHub API.",
            OfficialKind::Renderer,
            Some("0.1.0"),
            Some("0.1.0"),
        ),
        listing(
            "offline",
            "Offline",
            "Not packaged in this build.",
            OfficialKind::Renderer,
            None,
            None,
        ),
    ]
}

fn ids(list: &[&Listing]) -> Vec<&'static str> {
    list.iter().map(|l| l.id).collect()
}

#[test]
fn tabs_list_every_installed_and_outdated_plugin() {
    let all = catalog();
    assert_eq!(
        ids(&shown(&all, Tab::Discover, None, "")),
        ["giphy", "klipy", "github", "offline"]
    );
    assert_eq!(
        ids(&shown(&all, Tab::Installed, None, "")),
        ["giphy", "github"]
    );
    assert_eq!(ids(&shown(&all, Tab::Updates, None, "")), ["giphy"]);
    assert_eq!(tab_count(&all, Tab::Discover), 4);
    assert_eq!(tab_count(&all, Tab::Installed), 2);
    assert_eq!(tab_count(&all, Tab::Updates), 1);
}

#[test]
fn updates_is_empty_when_every_install_is_current() {
    let mut all = catalog();
    all[0].latest = all[0].installed.clone();
    assert!(shown(&all, Tab::Updates, None, "").is_empty());
    assert_eq!(tab_count(&all, Tab::Updates), 0);
}

#[test]
fn each_card_offers_the_action_its_state_allows() {
    let all = catalog();
    assert_eq!(all[0].action(), Action::Update);
    assert_eq!(all[1].action(), Action::Install);
    assert_eq!(all[2].action(), Action::Installed);
    assert_eq!(all[3].action(), Action::Unavailable);
}

/// A plugin whose declared program does not resolve (the GitHub plugin
/// without gh) cannot be installed or updated from its card, as on the
/// page's own card; once it is installed and current it just says so.
#[test]
fn a_missing_program_blocks_install_and_update() {
    let mut all = catalog();
    all[1].missing_programs = vec!["gh".into()];
    assert_eq!(all[1].action(), Action::MissingProgram);
    all[0].missing_programs = vec!["gh".into()];
    assert_eq!(all[0].action(), Action::MissingProgram);
    all[2].missing_programs = vec!["gh".into()];
    assert_eq!(all[2].action(), Action::Installed);
    all[3].missing_programs = vec!["gh".into()];
    assert_eq!(all[3].action(), Action::Unavailable);
}

#[test]
fn search_matches_title_and_description_ignoring_case() {
    let all = catalog();
    assert_eq!(
        ids(&shown(&all, Tab::Discover, None, "gif")),
        ["giphy", "klipy"]
    );
    assert_eq!(
        ids(&shown(&all, Tab::Discover, None, "  GITHUB ")),
        ["github"]
    );
    // Every word must match, in any order.
    assert_eq!(
        ids(&shown(&all, Tab::Discover, None, "stickers klipy")),
        ["klipy"]
    );
    assert!(shown(&all, Tab::Discover, None, "calendar").is_empty());
}

#[test]
fn categories_narrow_the_list_and_count_what_the_tab_and_search_show() {
    let all = catalog();
    assert_eq!(
        ids(&shown(
            &all,
            Tab::Discover,
            Some(OfficialKind::Renderer),
            ""
        )),
        ["github", "offline"]
    );
    assert_eq!(
        category_counts(&all, Tab::Discover, ""),
        [(OfficialKind::Media, 2), (OfficialKind::Renderer, 2)]
    );
    assert_eq!(
        category_counts(&all, Tab::Installed, ""),
        [(OfficialKind::Media, 1), (OfficialKind::Renderer, 1)]
    );
    assert_eq!(
        category_counts(&all, Tab::Discover, "gif"),
        [(OfficialKind::Media, 2), (OfficialKind::Renderer, 0)]
    );
}

#[test]
fn chips_come_from_the_manifest() {
    let giphy = official::manifest("giphy").expect("the catalog's GIPHY manifest");
    assert_eq!(chips(&giphy), [Chip::Network { hosts: 8 }]);
    let gh = official::manifest("github").expect("the catalog's manifest");
    assert_eq!(
        chips(&gh),
        [
            Chip::Network { hosts: 3 },
            Chip::Panel,
            Chip::Windows,
            Chip::Storage,
            Chip::Clipboard
        ]
    );
}

#[test]
fn a_wildcard_host_is_its_own_warning_chip() {
    let jira = official::manifest("jira").expect("the catalog's Jira manifest");
    let chips = chips(&jira);
    assert!(chips.contains(&Chip::Network { hosts: 1 }), "{chips:?}");
    let wild = Chip::NetworkWildcard { domains: 1 };
    assert!(chips.contains(&wild), "{chips:?}");
    assert!(wild.writes());
    assert!(!Chip::Network { hosts: 1 }.writes());
}

/// Update names the catalog's version; Install and Installed name none.
#[test]
fn update_names_the_catalog_version() {
    let mut all = catalog();
    assert_eq!(
        all[0].update_to().map(|v| v.to_string()),
        Some("0.2.0".into())
    );
    assert_eq!(all[1].update_to(), None, "not installed: Install");
    assert_eq!(all[2].update_to(), None, "current: Installed");
    assert_eq!(all[3].update_to(), None);
    // Disabled for a missing program, the button still says what it would do.
    all[0].missing_programs = vec!["gh".into()];
    assert_eq!(
        all[0].update_to().map(|v| v.to_string()),
        Some("0.2.0".into())
    );
}

/// The store column's glyphs (board PluginRegistry).
#[test]
fn tabs_and_categories_have_their_board_icons() {
    assert_eq!(Tab::Discover.icon(), IconName::Grid);
    assert_eq!(Tab::Installed.icon(), IconName::Check);
    assert_eq!(Tab::Updates.icon(), IconName::Download);
    assert_eq!(category_icon(OfficialKind::Media), IconName::Image);
    assert_eq!(category_icon(OfficialKind::Renderer), IconName::Link);
}

/// Two card columns at the Settings window's default size, three only on
/// a wide window, one at the minimum size; never none.
#[test]
fn the_grid_keeps_cards_readable_as_the_window_narrows() {
    let default = f32::from(themes::metrics::LAYOUT_WINDOW_SETTINGS_WIDTH);
    let min = f32::from(themes::metrics::LAYOUT_WINDOW_SETTINGS_MIN_WIDTH);
    assert_eq!(grid_columns(default), 2);
    assert_eq!(grid_columns(1399.0), 2);
    assert_eq!(grid_columns(1400.0), 3);
    assert_eq!(grid_columns(4000.0), 3);
    assert_eq!(grid_columns(min), 1);
    assert_eq!(grid_columns(0.0), 1);
}

/// A plugin pinned to the version it has installed has nothing to update
/// to: the Updates tab hides it until Unpin.
#[test]
fn outdated_is_false_when_pinned_to_installed() {
    let mut all = catalog();
    all[0].pinned = Some(semver::Version::parse("0.1.0").unwrap());
    assert!(!all[0].outdated());
    assert_eq!(all[0].action(), Action::Installed);
    assert!(shown(&all, Tab::Updates, None, "").is_empty());
    all[0].pinned = None;
    assert!(all[0].outdated());
}

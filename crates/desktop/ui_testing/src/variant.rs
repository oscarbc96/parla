//! Which operating system and look a test renders in.

/// The operating system the tests run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Macos,
    Windows,
    Linux,
}

impl Os {
    /// The OS this binary was built for.
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Os::Macos
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Linux
        }
    }

    /// The scale factor machines of this OS usually run at.
    pub fn usual_scale(self) -> f32 {
        match self {
            Os::Macos => 2.0,
            Os::Windows | Os::Linux => 1.0,
        }
    }

    /// The scale `scenario`'s baselines render at: the usual one, except for
    /// the large macOS groups.
    pub fn scale_for(self, scenario: &str) -> f32 {
        let group = scenario.split('_').next().unwrap_or(scenario);
        if self == Os::Macos
            && MACOS_1X_GROUPS.contains(&group)
            && !MACOS_2X_SCENARIOS.contains(&scenario)
        {
            1.0
        } else {
            self.usual_scale()
        }
    }
}

/// Scenario name groups rendered at 1x on macOS: at 2x the macOS set was over
/// the 64 MB limit on a platform's baselines. Linux and Windows render every
/// scenario at 1x.
const MACOS_1X_GROUPS: [&str; 10] = [
    "channel", "composer", "plugin", "profile", "rail", "search", "settings", "sidebar", "sign",
    "timeline",
];

/// Scenarios of those groups that stay at 2x: the site shots are made from
/// them (`scripts/site-shots.config.json`).
const MACOS_2X_SCENARIOS: [&str; 1] = ["search_results"];

/// Light or dark theme, chosen explicitly (the system appearance is ignored).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

/// One rendering variant of a scenario.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Variant {
    pub appearance: Appearance,
    pub scale: f32,
}

impl Variant {
    /// Light and dark at the scale `scenario` renders at on this OS.
    pub fn defaults(scenario: &str) -> Vec<Variant> {
        let scale = Os::current().scale_for(scenario);
        [Appearance::Light, Appearance::Dark]
            .into_iter()
            .map(|appearance| Variant { appearance, scale })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_macos_groups_render_at_1x() {
        for name in [
            "settings_general",
            "settings_calls_select_search",
            "plugin_denied_toast",
            "channel_en_xa",
            "composer",
            "timeline_rich",
            "search_date_menu",
            "sidebar_busy",
            "profile_panel",
            "sign_in_long_en_xa",
            "rail_multi",
        ] {
            assert_eq!(Os::Macos.scale_for(name), 1.0, "{name}");
        }
    }

    #[test]
    fn other_scenarios_keep_the_os_usual_scale() {
        // The site shots and everything outside the large groups stay at 2x.
        for name in [
            "thread_open",
            "search_results",
            "quick_switcher_open",
            "live_call_awareness",
        ] {
            assert_eq!(Os::Macos.scale_for(name), 2.0, "{name}");
        }
        assert_eq!(Os::Linux.scale_for("settings_general"), 1.0);
        assert_eq!(Os::Windows.scale_for("thread_open"), 1.0);
    }
}

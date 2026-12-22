//! `Page::sections` lists every section heading the pages draw, so the quick
//! switcher cannot miss one.

use std::collections::BTreeSet;

use settings_window::Page;

const SOURCES: &[&str] = &[
    include_str!("../src/lib.rs"),
    include_str!("../src/accounts_page.rs"),
    include_str!("../src/advanced_page.rs"),
    include_str!("../src/ai_page.rs"),
    include_str!("../src/calls_page.rs"),
    include_str!("../src/gif_page.rs"),
    include_str!("../src/mcp_page.rs"),
];

fn registered() -> BTreeSet<&'static str> {
    Page::ALL
        .iter()
        .flat_map(|p| p.sections().iter().copied())
        .collect()
}

/// Every `section(.., "title", "desc", ..)` call: the title literal before a
/// `-desc` literal.
#[test]
fn every_section_call_is_registered() {
    let registered = registered();
    for source in SOURCES {
        let lines: Vec<&str> = source.lines().map(str::trim).collect();
        for pair in lines.windows(2) {
            let literal = |s: &'static str| {
                s.strip_prefix('"')
                    .and_then(|s| s.strip_suffix("\","))
                    .filter(|s| s.starts_with("settings-"))
            };
            if let (Some(title), Some(desc)) = (literal(pair[0]), literal(pair[1]))
                && desc.ends_with("-desc")
            {
                assert!(
                    registered.contains(title),
                    "{title} is in no Page::sections"
                );
            }
        }
    }
}

#[test]
fn every_registered_heading_is_drawn() {
    for key in registered() {
        let quoted = format!("\"{key}\"");
        assert!(
            SOURCES
                .iter()
                .map(|s| s.matches(&quoted).count())
                .sum::<usize>()
                > 1,
            "{key} is registered but no page draws it"
        );
    }
}

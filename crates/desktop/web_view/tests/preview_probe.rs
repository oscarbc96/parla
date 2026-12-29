//! The HTML preview's sandbox against the real WebKit (`mac.rs`). WebKit
//! needs the main thread, which libtest never gives a test, so this target
//! runs its tests from `main` and answers the runner's `--list` itself.

#[cfg(target_os = "macos")]
#[path = "preview_probe/mac.rs"]
mod mac;

#[cfg(target_os = "macos")]
const TESTS: &[(&str, fn())] = &[
    (
        "an_ordinary_web_view_leaks",
        mac::an_ordinary_web_view_leaks,
    ),
    (
        "an_ordinary_web_view_follows_a_refresh",
        mac::an_ordinary_web_view_follows_a_refresh,
    ),
    (
        "the_preview_reaches_nothing",
        mac::the_preview_reaches_nothing,
    ),
    (
        "remote_content_loads_pictures_styles_and_fonts_only",
        mac::remote_content_loads_pictures_styles_and_fonts_only,
    ),
    (
        "a_meta_refresh_goes_nowhere",
        mac::a_meta_refresh_goes_nowhere,
    ),
    (
        "a_link_inside_the_page_works",
        mac::a_link_inside_the_page_works,
    ),
    ("tab_goes_in_and_out", mac::tab_goes_in_and_out),
    (
        "a_deck_renders_in_its_place",
        mac::a_deck_renders_in_its_place,
    ),
    (
        "every_process_gets_its_rules",
        mac::every_process_gets_its_rules,
    ),
];

/// The preview exists on macOS only.
#[cfg(not(target_os = "macos"))]
const TESTS: &[(&str, fn())] = &[];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--list") {
        if !has("--ignored") {
            for (name, _) in TESTS {
                println!("{name}: test");
            }
        }
        return;
    }
    // Arguments that are not flags name the tests to run.
    let asked: Vec<&String> = args.iter().filter(|a| !a.starts_with('-')).collect();
    for (name, run) in TESTS {
        if asked.is_empty() || asked.iter().any(|a| a == name) {
            println!("test {name}");
            run();
        }
    }
}

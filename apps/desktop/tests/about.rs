//! About box shows required links and notices.

use crate::support;

use domain::test_support::fake_catalog;
use i18n::{LocalePref, Localizer};

fn localizer(code: &str) -> Localizer {
    support::localizer(code, &[parla::catalog(), fake_catalog()])
}

#[test]
fn about_links_website_docs_source_release_notes_and_licences() {
    let catalogs = [fake_catalog()];
    let l = localizer("en");
    // Board About: these five, in this order, at the project's real addresses.
    let links: Vec<(String, String)> = parla::about::about_links(&l)
        .into_iter()
        .map(|k| (k.label, k.url))
        .collect();
    let labels: Vec<&str> = links.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(
        labels,
        [
            "Website",
            "Docs",
            "Source code",
            "Release notes",
            "Third-party licences"
        ]
    );
    assert_eq!(links[0].1, "https://oscarbc96.github.io/parla/");
    assert_eq!(links[1].1, "https://oscarbc96.github.io/parla/docs/");
    assert_eq!(links[2].1, "https://github.com/oscarbc96/parla");
    assert_eq!(links[3].1, "https://github.com/oscarbc96/parla/releases");
    assert_eq!(links[4].1, parla::about::licences_url());
    // The quieter second row keeps privacy, terms and security.
    let legal: Vec<(String, String)> = parla::about::about_legal_links(&l)
        .into_iter()
        .map(|k| (k.label, k.url))
        .collect();
    assert_eq!(
        legal,
        [
            (
                "Privacy".to_string(),
                "https://oscarbc96.github.io/parla/docs/privacy/".to_string()
            ),
            (
                "Terms".to_string(),
                "https://oscarbc96.github.io/parla/docs/terms/".to_string()
            ),
            (
                "Report a security issue".to_string(),
                "https://github.com/oscarbc96/parla/blob/main/SECURITY.md".to_string()
            ),
        ]
    );
    // The copied version info lists every link, both rows.
    let text = parla::about::about_text(&l, &catalogs, "1.2.3");
    for (label, url) in links.iter().chain(&legal) {
        assert!(text.contains(&format!("{label}: {url}")), "{text}");
    }
    assert!(
        text.contains("This is the fake provider used in tests."),
        "{text}"
    );
}

fn open_about(
    cx: &mut gpui::TestAppContext,
) -> (
    gpui::Entity<parla::about::About>,
    &mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            LocalePref::Code("en".parse().unwrap()),
        );
    });
    let (view, vcx) = cx.add_window_view(|_, _| parla::about::view(Vec::new(), "1.2.3"));
    vcx.run_until_parked();
    (view, vcx)
}

fn expected(vcx: &mut gpui::VisualTestContext) -> String {
    vcx.update(|_, cx| parla::about::about_text(&i18n::gpui::localizer(cx), &[], "1.2.3"))
}

#[gpui::test]
fn clicking_copy_version_info_copies_the_text_and_says_copied(cx: &mut gpui::TestAppContext) {
    let (_view, vcx) = open_about(cx);
    assert!(vcx.debug_bounds("about-copy").is_some());
    assert!(vcx.read_from_clipboard().is_none());
    let b = vcx.debug_bounds("about-copy").unwrap();
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    let want = expected(vcx);
    assert!(want.contains("Parla 1.2.3"), "{want}");
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some(want));
    assert!(
        vcx.update(|_, cx| components::copy_feedback::is_copied("about-copy", cx)),
        "label says Copied"
    );
}

#[gpui::test]
fn enter_on_the_focused_copy_button_copies_and_says_copied(cx: &mut gpui::TestAppContext) {
    let (view, vcx) = open_about(cx);
    view.update_in(vcx, |v, w, cx| v.focus_copy(w, cx));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let want = expected(vcx);
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some(want));
    assert!(
        vcx.update(|_, cx| components::copy_feedback::is_copied("about-copy", cx)),
        "label says Copied"
    );
}

#[gpui::test]
fn the_about_card_has_build_updates_and_a_licence_link(cx: &mut gpui::TestAppContext) {
    let (_view, vcx) = open_about(cx);
    for sel in [
        "about-build",
        "about-updates",
        "about-licence-link",
        "about-check",
        "about-copy",
        "about-signature",
        "about-legal",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
    // No update manager here: nothing has been checked.
    assert_eq!(
        vcx.update(|_, cx| parla::about::updates_row(cx)),
        parla::about::UpdatesRow::Unknown
    );
}

#[test]
fn build_info_names_the_target() {
    let build = parla::about::build_info();
    assert!(
        build.contains(std::env::consts::ARCH) || build.contains("aarch64"),
        "{build}"
    );
}

#[test]
fn a_check_result_becomes_the_updates_row_outcome() {
    use parla::updates::{CheckOutcome, UpdateStatus};
    assert_eq!(
        CheckOutcome::from(&UpdateStatus::UpToDate),
        CheckOutcome::UpToDate
    );
    assert_eq!(
        CheckOutcome::from(&UpdateStatus::Failed),
        CheckOutcome::Failed
    );
    let available = UpdateStatus::Available {
        version: semver::Version::new(0, 9, 0),
        url: url::Url::parse("https://example.com/r").unwrap(),
        package: None,
    };
    assert_eq!(
        CheckOutcome::from(&available),
        CheckOutcome::Available("0.9.0".into())
    );
}

#[test]
fn version_label_names_the_beta_channel_only() {
    use settings::UpdateChannel::{Beta, Stable};
    let en = localizer("en");
    assert_eq!(parla::about::version_label(&en, "0.0.9", Stable), "0.0.9");
    assert_eq!(
        parla::about::version_label(&en, "0.0.9-beta.2", Beta),
        "0.0.9-beta.2 (Beta)"
    );
}

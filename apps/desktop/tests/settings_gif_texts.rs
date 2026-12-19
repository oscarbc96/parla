//! Settings > Plugins: install failures and executable path problems have
//! their own words (moved with the settings window crate).

use parla::plugins::InstallFailure;
use parla::plugins::exec::ExecPathProblem;
use parla::settings_window::{InstallCard, install_failure_text, path_problem_text};

fn en() -> i18n::Localizer {
    let chain = i18n::chain(
        &i18n::LocalePref::Code("en".parse().unwrap()),
        &[],
        i18n::LocaleSet::embedded(),
    );
    i18n::Localizer::new(chain, &[parla::catalog()]).unwrap()
}

/// Every install failure but the catch-all has its own words, and a
/// missing program says what to do where the user is.
#[test]
fn install_failures_say_why() {
    let l = en();
    let missing = InstallFailure::ProgramMissing("gh".into());
    let card = install_failure_text(&l, InstallCard::Github, &missing).unwrap();
    assert!(card.contains("gh") && card.contains("below"), "{card}");
    let browser = install_failure_text(&l, InstallCard::Browser, &missing).unwrap();
    assert!(browser.contains("Plugins page"), "{browser}");
    let offline = install_failure_text(&l, InstallCard::Github, &InstallFailure::Offline);
    assert!(offline.unwrap().contains("connection"));
    let mut seen = std::collections::HashSet::new();
    for f in [
        InstallFailure::NotInBuild,
        InstallFailure::IndexUnavailable,
        InstallFailure::IndexExpired,
        InstallFailure::Offline,
        InstallFailure::NotPublished,
        InstallFailure::Download,
        InstallFailure::Verification,
        InstallFailure::NeedsNewerApp,
        InstallFailure::GrantChanged,
        InstallFailure::Blocked,
        InstallFailure::VersionUnavailable,
        InstallFailure::AlreadyInstalled,
    ] {
        let text = install_failure_text(&l, InstallCard::Github, &f)
            .unwrap_or_else(|| panic!("{f:?} has its own text"));
        assert!(seen.insert(text.clone()), "{f:?}: {text}");
    }
    assert_eq!(
        install_failure_text(&l, InstallCard::Github, &InstallFailure::Failed),
        None
    );
}

#[test]
fn path_problems_say_why() {
    let l = en();
    let texts: std::collections::HashSet<String> = [
        ExecPathProblem::NotAbsolute,
        ExecPathProblem::NotFound,
        ExecPathProblem::Directory,
        ExecPathProblem::NotExecutable,
    ]
    .into_iter()
    .map(|p| path_problem_text(&l, p))
    .collect();
    assert_eq!(texts.len(), 4, "{texts:?}");
    assert!(path_problem_text(&l, ExecPathProblem::NotAbsolute).contains("~/"));
}

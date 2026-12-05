//! Shared helpers of the components tests.
//!
//! Both test targets (`it` and `icon_alloc`) could declare `mod common` and
//! compile all of it, so a helper only one uses may sit unused in the other.
#![allow(dead_code)]

use i18n::{LocalePref, LocaleSet, Localizer, chain};

/// A localizer for `code` (falling back to English), with the components catalog.
#[allow(dead_code)]
pub fn localizer(code: &str) -> Localizer {
    let pref = LocalePref::Code(code.parse().expect("language tag"));
    Localizer::new(
        chain(&pref, &[], LocaleSet::embedded()),
        &[components::catalog()],
    )
    .expect("catalogs build")
}

#[allow(dead_code)]
pub fn en() -> Localizer {
    localizer("en")
}

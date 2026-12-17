//! The client plugins' own Fluent catalogs, embedded from
//! `plugins/client/<id>/i18n/*.ftl` by `build.rs`.
//!
//! The client resolves a plugin's text by its catalog, never from the
//! client's own files: moving a plugin's strings to the plugin cannot leave a
//! stale copy behind.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::manifest::LocalisedText;

include!(concat!(env!("OUT_DIR"), "/official_i18n.rs"));

/// The source locale every catalog ships.
const SOURCE: &str = "en";

/// Every client plugin's catalog, in id order.
pub fn catalogs() -> &'static [&'static ::i18n::Catalog] {
    CATALOGS
}

/// The catalog of plugin `id`, if this build ships one.
pub fn catalog(id: &str) -> Option<&'static ::i18n::Catalog> {
    CATALOGS.iter().copied().find(|c| c.namespace() == id)
}

/// Message `key` of plugin `id` in `l`'s language. Falls back to the
/// plugin's source catalog and then to `key`, so a client built without a
/// plugin's catalog still shows text rather than a namespace prefix.
pub fn text(l: &::i18n::Localizer, id: &str, key: &str) -> String {
    if l.has(id, key) {
        return l.format(id, key, None).into_owned();
    }
    source().format(id, key, None).into_owned()
}

/// A manifest string: the literal, or `key` from the plugin's own catalog.
pub fn manifest_text(
    l: &::i18n::Localizer,
    id: &str,
    text: &LocalisedText,
    fallback: &str,
) -> String {
    match text {
        LocalisedText::Literal(value) => value.clone(),
        LocalisedText::Key(key) if catalog(id).is_some() => self::text(l, id, key),
        LocalisedText::Key(_) => fallback.to_owned(),
    }
}

/// Message `key` of plugin `id` with `args`, for host calls.
pub fn format(id: &str, locale: &str, key: &str, args: &[(String, String)]) -> String {
    let l = localizer(locale);
    let Some(catalog) = catalog(id) else {
        return key.to_owned();
    };
    if !l.has(catalog.namespace(), key) {
        return source().format(id, key, None).into_owned();
    }
    if args.is_empty() {
        return l.format(id, key, None).into_owned();
    }
    let mut fluent = ::i18n::FluentArgs::new();
    for (name, value) in args {
        fluent.set(name.as_str(), value.as_str());
    }
    l.format(id, key, Some(&fluent)).into_owned()
}

/// The source-language localizer, built once from the embedded catalogs.
fn source() -> &'static ::i18n::Localizer {
    static L: OnceLock<&'static ::i18n::Localizer> = OnceLock::new();
    L.get_or_init(|| localizer_for(SOURCE).expect("the client plugins' source catalogs build"))
}

/// The localizer for `locale`, built once per locale. A language without a
/// catalog falls back to the source locale.
fn localizer(locale: &str) -> &'static ::i18n::Localizer {
    static ALL: OnceLock<Mutex<HashMap<String, &'static ::i18n::Localizer>>> = OnceLock::new();
    let all = ALL.get_or_init(|| Mutex::new(HashMap::new()));
    let mut all = all.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(l) = all.get(locale) {
        return l;
    }
    let built = localizer_for(locale)
        .or_else(|| Some(source()))
        .expect("a plugin localizer");
    all.insert(locale.to_owned(), built);
    built
}

fn localizer_for(locale: &str) -> Option<&'static ::i18n::Localizer> {
    let lang = locale.parse().ok()?;
    let l = ::i18n::Localizer::new(vec![lang], CATALOGS).ok()?;
    Some(Box::leak(Box::new(l)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_client_plugin_has_a_catalog() {
        for id in ["giphy", "klipy", "github", "linear", "notion"] {
            let catalog = catalog(id).unwrap_or_else(|| panic!("{id} catalog"));
            assert_eq!(catalog.namespace(), id);
        }
    }

    #[test]
    fn the_plugin_catalog_answers_in_the_active_language() {
        let en = localizer_for("en").expect("source localizer");
        let es = localizer_for("es").expect("Spanish localizer");
        assert_eq!(
            text(en, "giphy", "about"),
            "Search GIPHY and send GIFs from the composer."
        );
        assert_eq!(
            text(es, "giphy", "about"),
            "Busca en GIPHY y envía GIF desde el editor."
        );
        assert_eq!(text(es, "github", "settings-title"), "GitHub");
    }

    #[test]
    fn a_missing_plugin_falls_back_to_the_key() {
        let en = localizer_for("en").expect("source localizer");
        assert_eq!(text(en, "not-a-plugin", "about"), "not-a-plugin.about");
    }

    #[test]
    fn a_manifest_key_reads_the_plugin_catalog() {
        let es = localizer_for("es").expect("Spanish localizer");
        let key = LocalisedText::Key("settings-title".into());
        assert_eq!(manifest_text(es, "github", &key, "github"), "GitHub");
        let literal = LocalisedText::Literal("Literal".into());
        assert_eq!(manifest_text(es, "github", &literal, "github"), "Literal");
    }

    #[test]
    fn host_arguments_reach_the_message() {
        assert_eq!(
            format("github", "en", "gh-status-found", &[]),
            "gh found at"
        );
    }
}

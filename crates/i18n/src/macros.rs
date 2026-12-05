/// Defines this crate's `CATALOG` (embedded `i18n/*.ftl`) and its local `t!`.
/// Invoke once at the crate root before the modules that use `t!`:
///
/// ```ignore
/// i18n::namespace!("components");
/// // t!(cx, "sidebar-unreads"); t!(cx, "thread-replies", count = n);
/// ```
///
/// A catalog is `i18n/en.ftl`, or one `i18n/en.<component>.ftl` per component;
/// the getter below concatenates the component files for a locale.
///
/// `cx` is anything that derefs to a [`Translate`](crate::Translate): a
/// `Localizer`, the app (and so any `Context`) once the global is installed.
#[macro_export]
macro_rules! namespace {
    ($ns:literal) => {
        $crate::namespace!($ns, folder = "i18n");
    };
    ($ns:literal, folder = $folder:literal) => {
        $crate::namespace!(@define $ns, $folder, $);
    };
    (@define $ns:literal, $folder:literal, $d:tt) => {
        #[derive($crate::rust_embed::RustEmbed)]
        #[crate_path = "i18n::rust_embed"]
        #[folder = $folder]
        struct I18nEmbedded;

        // One file per locale (`en.ftl`) or several, one per component
        // (`en.composer.ftl`, `en.timeline.ftl`, ...); the catalog concatenates
        // the component files in name order. Small crates keep one file.
        fn i18n_embedded_get(path: &str) -> Option<::std::borrow::Cow<'static, [u8]>> {
            if let Some(f) = <I18nEmbedded as $crate::rust_embed::Embed>::get(path) {
                return Some(f.data);
            }
            let code = path.strip_suffix(".ftl")?;
            let prefix = format!("{code}.");
            let mut names: Vec<_> =
                <I18nEmbedded as $crate::rust_embed::Embed>::iter()
                    .filter(|name| name.starts_with(&prefix) && name.ends_with(".ftl"))
                    .collect();
            names.sort();
            if names.is_empty() {
                return None;
            }
            let mut out = Vec::new();
            for name in names {
                let file = <I18nEmbedded as $crate::rust_embed::Embed>::get(&name)?;
                out.extend_from_slice(&file.data);
                out.push(b'\n');
            }
            Some(::std::borrow::Cow::Owned(out))
        }

        pub(crate) static CATALOG: $crate::Catalog =
            $crate::Catalog::new($ns, i18n_embedded_get);

        #[allow(unused_macros)]
        macro_rules! t {
            ($d cx:expr, $d id:literal $d(, $d k:ident = $d v:expr)* $d(,)?) => {{
                // A `match`, not a `let`: the arguments are evaluated before
                // `cx` is borrowed, and a value borrowed from a temporary
                // lives until the message is formatted.
                match $crate::__private::args([
                    $d((stringify!($d k), $crate::__private::ArgValue::into_value($d v)),)*
                ]) {
                    args => {
                        use $crate::Translate as _;
                        ($d cx).localizer().format($ns, $d id, Some(&args))
                    }
                }
            }};
        }
    };
}

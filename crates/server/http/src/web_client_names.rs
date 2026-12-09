//! The file rules of a web client bundle, shared by `build.rs` (which refuses
//! a bad bundle at build time) and `web_client::WebClient::from_files`.

/// The content type of an asset, by extension; `None` for a type the client
/// may not ship.
pub fn content_type(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "woff2" => "font/woff2",
        // The canvas text system of the browser app reads TrueType, not WOFF2.
        "ttf" => "font/ttf",
        "json" | "webmanifest" => "application/json",
        _ => return None,
    })
}

/// A file name without a path, a leading dot or an unusual character.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

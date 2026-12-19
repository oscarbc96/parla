//! What a Notion link points at. Every piece taken from the URL is checked
//! here before it can reach an API path or an `open` click: nothing that is
//! not a [`Target`] is ever sent. Ids are normalised to a dashed lowercase
//! UUID, whatever form the link wrote them in.

/// Longest URL the plugin looks at.
const MAX_URL: usize = 2_048;
const MAX_SEGMENT: usize = 200;

/// A page, or a database row (a row is a page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The page id as a dashed lowercase UUID.
    pub id: String,
    /// The host the link was on (`www.notion.so` or `notion.so`), lowercase.
    pub host: String,
}

impl Target {
    /// The link again, built only from the checked pieces.
    pub fn url(&self) -> String {
        format!("https://{}/{}", self.host, self.id.replace('-', ""))
    }
}

/// The target of a Notion link, or `None` for anything else.
pub fn parse(url: &str) -> Option<Target> {
    if url.len() > MAX_URL {
        return None;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.split('#').next()?;
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    if !host_ok(&host) {
        return None;
    }
    let mut segments: Vec<&str> = path.split('/').collect();
    if segments.last() == Some(&"") {
        segments.pop();
    }
    if segments.is_empty() || segments.len() > 2 || segments.iter().any(|s| !segment_ok(s)) {
        return None;
    }
    // `?p=<id>` is a row opened in a peek over its database view: the row
    // wins over the database in the path. A database view alone (`?v=`) is
    // not a page.
    let mut peek = None;
    let mut view = false;
    for pair in query.split('&') {
        match pair.split_once('=') {
            Some(("p", value)) => peek = Some(value),
            Some(("v", _)) => view = true,
            _ => {}
        }
    }
    let id = match peek {
        Some(value) => normalize(value)?,
        None if view => return None,
        None => id_of(segments.last()?)?,
    };
    Some(Target { id, host })
}

fn host_ok(host: &str) -> bool {
    host == "www.notion.so" || host == "notion.so"
}

fn segment_ok(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= MAX_SEGMENT
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'%' | b'.' | b'~'))
}

/// The id at the end of `Title-slug-<32 hex>`, or the whole segment when it
/// is an id.
fn id_of(segment: &str) -> Option<String> {
    if let Some(id) = normalize(segment) {
        return Some(id);
    }
    // A dashed UUID after a slug: `Title-xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`.
    if segment.len() > 37
        && let Some(tail) = segment.get(segment.len() - 36..)
        && segment.as_bytes()[segment.len() - 37] == b'-'
        && let Some(id) = normalize(tail)
    {
        return Some(id);
    }
    // 32 hex after a slug.
    let cut = segment.len().checked_sub(33)?;
    if segment.as_bytes()[cut] == b'-' {
        return normalize(segment.get(cut + 1..)?);
    }
    None
}

/// A 32 hex or dashed UUID id as a dashed lowercase UUID.
pub fn normalize(id: &str) -> Option<String> {
    let hex: String = match id.len() {
        32 => id.to_string(),
        36 => {
            let dashes = [8, 13, 18, 23];
            if !dashes.iter().all(|&i| id.as_bytes()[i] == b'-') {
                return None;
            }
            id.replace('-', "")
        }
        _ => return None,
    };
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

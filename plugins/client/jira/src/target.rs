//! What a link or a typed site is, checked before anything reaches a URL:
//! a Jira Cloud site (`acme.atlassian.net`) and an issue key (`PROJ-123`).

/// The only host suffix the plugin talks to.
pub const SITE_SUFFIX: &str = ".atlassian.net";
/// Longest issue key accepted (Jira's own limit is far lower).
const MAX_KEY_BYTES: usize = 40;
/// Longest site accepted, in bytes.
const MAX_SITE_BYTES: usize = 80;

/// An issue of one Jira Cloud site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The site host, lowercase: `acme.atlassian.net`.
    pub site: String,
    /// The issue key, uppercase: `PROJ-123`.
    pub key: String,
}

impl Target {
    /// The issue in the browser.
    pub fn url(&self) -> String {
        format!("https://{}/browse/{}", self.site, self.key)
    }

    /// The reference cards show: `PROJ-123`.
    pub fn reference(&self) -> &str {
        &self.key
    }
}

/// An issue link: `https://acme.atlassian.net/browse/PROJ-123`, with any
/// query, fragment or trailing slash ignored. Anything else is `None`.
pub fn parse(url: &str) -> Option<Target> {
    let url = url.trim();
    let rest = strip_prefix_ci(url, "https://")?;
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let rest = &rest[..end];
    let (host, path) = rest.split_once('/')?;
    let site = site_of_host(host)?;
    let path = path.strip_suffix('/').unwrap_or(path);
    let key = path.strip_prefix("browse/")?;
    Some(Target {
        site,
        key: valid_key(key)?,
    })
}

/// What the user typed as a site: a bare host (`acme.atlassian.net`) or a
/// full https URL, normalised to the host. `None` unless it is one
/// `*.atlassian.net` site: no other scheme, port, user name or nested name.
pub fn normalise_site(input: &str) -> Option<String> {
    let input = input.trim();
    let rest = match input.find("://") {
        Some(at) => strip_prefix_ci(input, "https://").filter(|_| at == "https".len())?,
        None => input,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    site_of_host(&rest[..end])
}

/// The host of a link or a typed site when it is one `<name>.atlassian.net`.
fn site_of_host(host: &str) -> Option<String> {
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if host.len() > MAX_SITE_BYTES {
        return None;
    }
    let name = host.strip_suffix(SITE_SUFFIX)?;
    let ok = !name.is_empty()
        && !name.starts_with('-')
        && !name.ends_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    ok.then_some(host)
}

/// A project key, `[A-Z][A-Z0-9_]+`; lowercase is read as uppercase.
pub fn valid_project(key: &str) -> Option<String> {
    let key = key.trim().to_ascii_uppercase();
    let mut chars = key.chars();
    let first = chars.next()?;
    let rest: Vec<char> = chars.collect();
    let ok = key.len() <= 10
        && first.is_ascii_uppercase()
        && !rest.is_empty()
        && rest
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_');
    ok.then_some(key)
}

/// The project of a key, `PLAT` for `PLAT-214`.
pub fn project_of_key(key: &str) -> Option<String> {
    valid_project(valid_key(key)?.rsplit_once('-')?.0)
}

/// `[A-Z][A-Z0-9_]+-[0-9]+`; a lowercase key is read as its uppercase.
pub fn valid_key(key: &str) -> Option<String> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return None;
    }
    let key = key.to_ascii_uppercase();
    let (project, number) = key.rsplit_once('-')?;
    let mut chars = project.chars();
    let first = chars.next()?;
    let rest: Vec<char> = chars.collect();
    let ok = first.is_ascii_uppercase()
        && !rest.is_empty()
        && rest
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
        && !number.is_empty()
        && number.len() <= 10
        && number.bytes().all(|b| b.is_ascii_digit());
    ok.then_some(key)
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

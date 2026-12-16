//! What a linear.app link points at. Every piece taken from the URL is
//! checked here before it can reach a GraphQL variable or an `open` click:
//! nothing that is not a [`Target`] is ever sent.

/// Longest URL the plugin looks at.
const MAX_URL: usize = 2_048;
const MAX_WORKSPACE: usize = 64;
const MAX_TEAM_KEY: usize = 10;
const MAX_NUMBER_DIGITS: usize = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Issue {
        ws: String,
        identifier: String,
    },
    Project {
        ws: String,
        slug_id: String,
    },
    Cycle {
        ws: String,
        team_key: String,
        number: u32,
    },
}

impl Target {
    /// The link again, built only from the checked pieces.
    pub fn url(&self) -> String {
        match self {
            Self::Issue { ws, identifier } => {
                format!("https://linear.app/{ws}/issue/{identifier}")
            }
            Self::Project { ws, slug_id } => {
                format!("https://linear.app/{ws}/project/{slug_id}")
            }
            Self::Cycle {
                ws,
                team_key,
                number,
            } => format!("https://linear.app/{ws}/team/{team_key}/cycle/{number}"),
        }
    }
}

/// The target of a linear.app link, or `None` for anything else.
pub fn parse(url: &str) -> Option<Target> {
    if url.len() > MAX_URL {
        return None;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("linear.app") {
        return None;
    }
    let mut segments: Vec<&str> = path.split('/').collect();
    if segments.last() == Some(&"") {
        segments.pop();
    }
    if segments.iter().any(|segment| segment.is_empty()) {
        return None;
    }
    let ws = segments.first().copied().filter(|ws| workspace_ok(ws))?;
    let ws = ws.to_string();
    match segments.as_slice() {
        [_, "issue", id] | [_, "issue", id, _] => Some(Target::Issue {
            ws,
            identifier: identifier(id)?,
        }),
        [_, "project", slug] | [_, "project", slug, _] => Some(Target::Project {
            ws,
            slug_id: slug_id(slug)?,
        }),
        [_, "team", key, "cycle", number] => Some(Target::Cycle {
            ws,
            team_key: team_key(key)?,
            number: cycle_number(number)?,
        }),
        _ => None,
    }
}

fn workspace_ok(ws: &str) -> bool {
    ws.len() <= MAX_WORKSPACE
        && ws
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `ENG` from `eng`: letters and digits, starting with a letter.
fn team_key(key: &str) -> Option<String> {
    let ok = key.len() <= MAX_TEAM_KEY
        && key.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        && key.bytes().all(|b| b.is_ascii_alphanumeric());
    ok.then(|| key.to_ascii_uppercase())
}

/// `ENG-123`, uppercased.
fn identifier(id: &str) -> Option<String> {
    let (key, number) = id.rsplit_once('-')?;
    let number_ok = !number.is_empty()
        && number.len() <= MAX_NUMBER_DIGITS
        && number.bytes().all(|b| b.is_ascii_digit());
    let key = team_key(key)?;
    number_ok.then(|| format!("{key}-{number}"))
}

/// The id after the last `-` of `<name-slug>-<slugId>`, or the whole segment.
fn slug_id(slug: &str) -> Option<String> {
    let id = slug.rsplit('-').next()?;
    let ok = (6..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
    ok.then(|| id.to_ascii_lowercase())
}

fn cycle_number(number: &str) -> Option<u32> {
    if number.is_empty()
        || number.len() > MAX_NUMBER_DIGITS
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    number.parse().ok()
}

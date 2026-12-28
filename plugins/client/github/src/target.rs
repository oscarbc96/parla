//! What a github.com link points at. Every piece taken from the URL is
//! checked here before it can reach an API path: nothing that is not a
//! [`Target`] is ever run.

/// Longest URL the plugin looks at.
const MAX_URL: usize = 2_048;
/// Longest file path, so a GitHub contents URL stays comfortably under the
/// host's 8 KB URL cap.
const MAX_PATH: usize = 800;
const MAX_LINE: u32 = 10_000_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub owner: String,
    pub name: String,
}

impl Repo {
    /// `owner/name`.
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    /// From `owner/name`, checked again.
    pub fn from_slug(slug: &str) -> Option<Self> {
        let (owner, name) = slug.split_once('/')?;
        (name_ok(owner) && name_ok(name)).then(|| Self {
            owner: owner.into(),
            name: name.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Repo {
        repo: Repo,
    },
    Pull {
        repo: Repo,
        number: String,
    },
    Issue {
        repo: Repo,
        number: String,
    },
    Commit {
        repo: Repo,
        sha: String,
    },
    /// A file at a ref, with the `#L40` or `#L40-L58` lines (first, last).
    Blob {
        repo: Repo,
        git_ref: String,
        path: String,
        lines: Option<(u32, u32)>,
    },
    Run {
        repo: Repo,
        id: String,
    },
    Gist {
        owner: Option<String>,
        id: String,
    },
}

impl Target {
    /// The link again, built only from the checked pieces.
    pub fn url(&self) -> String {
        match self {
            Self::Repo { repo } => format!("https://github.com/{}", repo.slug()),
            Self::Pull { repo, number } => {
                format!("https://github.com/{}/pull/{number}", repo.slug())
            }
            Self::Issue { repo, number } => {
                format!("https://github.com/{}/issues/{number}", repo.slug())
            }
            Self::Commit { repo, sha } => {
                format!("https://github.com/{}/commit/{sha}", repo.slug())
            }
            Self::Blob {
                repo,
                git_ref,
                path,
                lines,
            } => {
                let fragment = match lines {
                    Some((a, b)) if a == b => format!("#L{a}"),
                    Some((a, b)) => format!("#L{a}-L{b}"),
                    None => String::new(),
                };
                format!(
                    "https://github.com/{}/blob/{git_ref}/{path}{fragment}",
                    repo.slug()
                )
            }
            Self::Run { repo, id } => {
                format!("https://github.com/{}/actions/runs/{id}", repo.slug())
            }
            Self::Gist {
                owner: Some(owner),
                id,
            } => format!("https://gist.github.com/{owner}/{id}"),
            Self::Gist { owner: None, id } => format!("https://gist.github.com/{id}"),
        }
    }
}

/// The target of `url`, or `None` for anything the plugin does not preview
/// or does not trust.
pub fn parse(url: &str) -> Option<Target> {
    if url.len() > MAX_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let rest = strip_scheme(url)?;
    let (rest, fragment) = match rest.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (rest, None),
    };
    let rest = rest.split_once('?').map_or(rest, |(r, _)| r);
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let path = path.strip_suffix('/').unwrap_or(path);
    let segments: Vec<&str> = path.split('/').collect();
    // No empty segment, and no percent escape: nothing is decoded, so an
    // escaped `..` or `/` can never be smuggled through.
    if segments.iter().any(|s| s.is_empty() || s.contains('%')) {
        return None;
    }
    match host.as_str() {
        "github.com" => parse_repo_link(&segments, fragment),
        "gist.github.com" => parse_gist(&segments),
        _ => None,
    }
}

fn strip_scheme(url: &str) -> Option<&str> {
    ["https://", "http://"].iter().find_map(|scheme| {
        let head = url.get(..scheme.len())?;
        head.eq_ignore_ascii_case(scheme)
            .then(|| &url[scheme.len()..])
    })
}

fn parse_repo_link(segments: &[&str], fragment: Option<&str>) -> Option<Target> {
    let [owner, name, rest @ ..] = segments else {
        return None;
    };
    if !name_ok(owner) || !name_ok(name) {
        return None;
    }
    let repo = Repo {
        owner: (*owner).into(),
        name: (*name).into(),
    };
    match rest {
        [] => (!NOT_OWNERS.contains(owner)).then(|| Target::Repo {
            repo: Repo {
                name: repo.name.strip_suffix(".git").unwrap_or(&repo.name).into(),
                owner: repo.owner,
            },
        }),
        ["pull", n] if number_ok(n) => Some(Target::Pull {
            repo,
            number: (*n).into(),
        }),
        ["issues", n] if number_ok(n) => Some(Target::Issue {
            repo,
            number: (*n).into(),
        }),
        ["commit", sha] if sha_ok(sha) => Some(Target::Commit {
            repo,
            sha: sha.to_ascii_lowercase(),
        }),
        ["actions", "runs", id] if number_ok(id) => Some(Target::Run {
            repo,
            id: (*id).into(),
        }),
        ["blob", git_ref, file @ ..] if !file.is_empty() => {
            let path = file.join("/");
            (ref_ok(git_ref) && path_ok(&path)).then(|| Target::Blob {
                repo,
                git_ref: (*git_ref).into(),
                path,
                lines: fragment.and_then(parse_lines),
            })
        }
        _ => None,
    }
}

fn parse_gist(segments: &[&str]) -> Option<Target> {
    match segments {
        [id] if gist_id_ok(id) => Some(Target::Gist {
            owner: None,
            id: id.to_ascii_lowercase(),
        }),
        [owner, id] if name_ok(owner) && gist_id_ok(id) => Some(Target::Gist {
            owner: Some((*owner).into()),
            id: id.to_ascii_lowercase(),
        }),
        _ => None,
    }
}

/// Whether `url` is a two-segment github.com path, the shape of a repository
/// link: one that is no repository (`/orgs/x`) gets no card at all.
pub fn is_two_segments(url: &str) -> bool {
    let Some(rest) = strip_scheme(url) else {
        return false;
    };
    let rest = rest.split(['#', '?']).next().unwrap_or(rest);
    rest.split_once('/').is_some_and(|(host, path)| {
        host.eq_ignore_ascii_case("github.com")
            && path.trim_end_matches('/').split('/').count() == 2
    })
}

/// An owner or repository name: 1 to 100 of `A-Z a-z 0-9 . _ -`, not
/// starting with `-` (a flag) or `.`, and without `..`.
/// Paths of github.com that are not a repository.
const NOT_OWNERS: [&str; 12] = [
    "orgs",
    "settings",
    "features",
    "marketplace",
    "notifications",
    "topics",
    "collections",
    "sponsors",
    "login",
    "search",
    "explore",
    "apps",
];

/// The repository a github.com link is in: `github.com/<owner>/<repo>`
/// followed by anything. Checked like [`parse`]; gists have none.
pub fn repo_of(url: &str) -> Option<Repo> {
    if url.len() > MAX_URL || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let rest = strip_scheme(url)?;
    let rest = rest.split(['#', '?']).next().unwrap_or(rest);
    let (host, path) = rest.split_once('/')?;
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let mut segments = path.split('/');
    let (owner, name) = (segments.next()?, segments.next()?);
    let name = name.strip_suffix(".git").unwrap_or(name);
    (name_ok(owner) && name_ok(name) && !NOT_OWNERS.contains(&owner)).then(|| Repo {
        owner: owner.into(),
        name: name.into(),
    })
}

pub fn name_ok(s: &str) -> bool {
    (1..=100).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !s.starts_with(['-', '.'])
        && !s.contains("..")
}

/// A pull request, issue or run number: digits only, no leading zero.
pub fn number_ok(s: &str) -> bool {
    (1..=19).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0')
}

fn sha_ok(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn gist_id_ok(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A branch, tag or sha in one path segment.
fn ref_ok(s: &str) -> bool {
    (1..=200).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+' | b'@'))
        && !s.starts_with('-')
        && !s.contains("..")
}

/// A file path of plain ASCII segments, none of them `.` or `..`.
fn path_ok(path: &str) -> bool {
    path.len() <= MAX_PATH
        && !path.contains("..")
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment.len() <= 255
                && segment.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'.' | b'_' | b'-' | b'+' | b'@' | b'~' | b',' | b'=')
                })
        })
}

/// `L40`, `L40-L58` and the column forms `L40C3-L58C10`.
fn parse_lines(fragment: &str) -> Option<(u32, u32)> {
    let (first, last) = match fragment.split_once('-') {
        Some((a, b)) => (parse_line(a)?, parse_line(b)?),
        None => {
            let line = parse_line(fragment)?;
            (line, line)
        }
    };
    Some((first.min(last), first.max(last)))
}

fn parse_line(part: &str) -> Option<u32> {
    let rest = part.strip_prefix('L')?;
    let (digits, column) = match rest.split_once('C') {
        Some((d, c)) => (d, Some(c)),
        None => (rest, None),
    };
    if column.is_some_and(|c| c.is_empty() || !c.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let line: u32 = digits.parse().ok()?;
    (1..=MAX_LINE).contains(&line).then_some(line)
}

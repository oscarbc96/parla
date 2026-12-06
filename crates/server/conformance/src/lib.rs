//! Black-box conformance suite for the Parla protocol (`docs/providers/native/protocol.md`).
//!
//! It needs nothing from the server crate: only an address and two or three
//! bearer tokens of users in one workspace. Every check has a stable id that
//! names the protocol section (`P10.3-resume-after`), a level (`MUST` or
//! `SHOULD`) and, for optional features, the capability it needs; a check
//! whose capability the server does not advertise is skipped with a reason.

pub mod checks;
pub mod ctx;
pub mod report;

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

pub use ctx::Ctx;
pub use report::{Outcome, Report, Row};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Must,
    Should,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Must => "MUST",
            Level::Should => "SHOULD",
        }
    }
}

/// Why a check did not pass.
#[derive(Debug)]
pub enum Fail {
    Fail(String),
    Skip(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Self {
        Fail::Fail(s)
    }
}

impl From<&str> for Fail {
    fn from(s: &str) -> Self {
        Fail::Fail(s.to_owned())
    }
}

pub type Res = Result<(), Fail>;
pub type BoxFut<'a> = Pin<Box<dyn Future<Output = Res> + Send + 'a>>;

/// One conformance check.
pub struct Check {
    pub id: &'static str,
    pub level: Level,
    /// Capability the check needs (`None`: core behaviour).
    pub cap: Option<&'static str>,
    /// Users (tokens) the check needs.
    pub users: usize,
    pub title: &'static str,
    pub run: for<'a> fn(&'a Ctx) -> BoxFut<'a>,
}

impl Check {
    /// The section of the protocol document, for example `P10.3`.
    pub fn section(&self) -> &'static str {
        self.id.split('-').next().unwrap_or(self.id)
    }
}

/// Fails the check with a formatted message unless `cond` holds.
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $($arg:tt)+) => {
        if !$cond {
            return Err($crate::Fail::Fail(format!($($arg)+)));
        }
    };
}

/// Skips the check with a reason.
#[macro_export]
macro_rules! skip {
    ($($arg:tt)+) => {
        return Err($crate::Fail::Skip(format!($($arg)+)))
    };
}

/// Fails the check with a formatted message.
#[macro_export]
macro_rules! fail {
    ($($arg:tt)+) => {
        return Err($crate::Fail::Fail(format!($($arg)+)))
    };
}

/// Registers a check: `chk!(id, Must, Some("cap"), users, "title", function)`.
#[macro_export]
macro_rules! chk {
    ($v:ident, $id:expr, $lvl:ident, $cap:expr, $users:expr, $title:expr, $f:path) => {
        $v.push($crate::Check {
            id: $id,
            level: $crate::Level::$lvl,
            cap: $cap,
            users: $users,
            title: $title,
            run: |c| Box::pin($f(c)),
        })
    };
}

/// Every check, in document order.
pub fn registry() -> Vec<Check> {
    let mut v = Vec::new();
    checks::register(&mut v);
    v
}

/// Which checks to run: `only` and `skip` are id prefixes (a trailing `*` is optional).
#[derive(Default, Clone)]
pub struct Select {
    pub only: Vec<String>,
    pub skip: Vec<String>,
}

impl Select {
    fn hit(pats: &[String], id: &str) -> bool {
        pats.iter().any(|p| id.starts_with(p.trim_end_matches('*')))
    }
    pub fn wants(&self, id: &str) -> bool {
        (self.only.is_empty() || Self::hit(&self.only, id)) && !Self::hit(&self.skip, id)
    }
}

/// Settings of one run.
#[derive(Clone)]
pub struct Settings {
    /// Address the user would type (discovery is `{url}/.well-known/parla`).
    pub url: String,
    pub tokens: Vec<String>,
    pub select: Select,
    /// Also run the checks that deliberately exhaust a rate limit.
    pub exhaust_rate_limit: bool,
    /// Per-check time limit.
    pub timeout: Duration,
}

impl Settings {
    pub fn new(url: &str, tokens: Vec<String>) -> Self {
        Self {
            url: url.to_owned(),
            tokens,
            select: Select::default(),
            exhaust_rate_limit: false,
            timeout: Duration::from_secs(60),
        }
    }
}

/// Runs the selected checks against the server.
pub async fn run(settings: &Settings) -> Result<Report, String> {
    let ctx = Ctx::init(settings).await?;
    let mut rows = Vec::new();
    for c in registry() {
        if !settings.select.wants(c.id) {
            continue;
        }
        let started = Instant::now();
        let outcome = if let Some(cap) = c.cap
            && !ctx.has_cap(cap)
        {
            Outcome::Skip(format!("capability `{cap}` not advertised"))
        } else if ctx.users.len() < c.users {
            Outcome::Skip(format!(
                "needs {} users, {} given",
                c.users,
                ctx.users.len()
            ))
        } else {
            match tokio::time::timeout(settings.timeout, (c.run)(&ctx)).await {
                Ok(Ok(())) => Outcome::Pass,
                Ok(Err(Fail::Skip(r))) => Outcome::Skip(r),
                Ok(Err(Fail::Fail(r))) => Outcome::Fail(r),
                Err(_) => Outcome::Fail(format!("timed out after {:?}", settings.timeout)),
            }
        };
        rows.push(Row {
            id: c.id,
            section: c.section(),
            level: c.level,
            title: c.title,
            outcome,
            ms: started.elapsed().as_millis() as u64,
        });
    }
    Ok(Report {
        url: settings.url.clone(),
        rows,
    })
}

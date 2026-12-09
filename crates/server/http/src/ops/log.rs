//! A small structured logger: text or JSON lines to a replaceable sink
//! (standard error by default). Records carry a fixed message and
//! identifiers, never content: callers pass ids, route templates and numbers.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, RwLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Info = 2,
    Debug = 3,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Some(Level::Error),
            "warn" | "warning" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" => Some(Level::Debug),
            _ => None,
        }
    }
}

type Sink = Arc<dyn Fn(&str) + Send + Sync>;

pub struct Logger {
    json: bool,
    level: AtomicU8,
    sink: RwLock<Sink>,
}

/// Keeps a value to printable ASCII and a sane length.
fn tidy(v: &str) -> String {
    v.chars()
        .take(96)
        .map(|c| if c.is_ascii_graphic() { c } else { '_' })
        .collect()
}

impl Logger {
    pub fn new(json: bool, level: Level) -> Self {
        Self {
            json,
            level: AtomicU8::new(level as u8),
            sink: RwLock::new(Arc::new(|l| eprintln!("{l}"))),
        }
    }

    /// Replaces where lines go (tests capture them).
    pub fn set_sink(&self, f: impl Fn(&str) + Send + Sync + 'static) {
        *self.sink.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(f);
    }

    pub fn enabled(&self, l: Level) -> bool {
        (l as u8) <= self.level.load(Ordering::Relaxed)
    }

    /// One record: a fixed message, string fields (ids) and number fields.
    pub fn log(&self, level: Level, msg: &str, strs: &[(&str, &str)], nums: &[(&str, u64)]) {
        if !self.enabled(level) {
            return;
        }
        let ts = jiff::Timestamp::now()
            .strftime("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string();
        let line = if self.json {
            let mut m = serde_json::Map::new();
            m.insert("ts".into(), ts.into());
            m.insert("level".into(), level.as_str().into());
            m.insert("msg".into(), tidy(msg).into());
            for (k, v) in strs {
                m.insert((*k).to_owned(), tidy(v).into());
            }
            for (k, v) in nums {
                m.insert((*k).to_owned(), (*v).into());
            }
            serde_json::Value::Object(m).to_string()
        } else {
            let mut l = format!("{ts} {} {}", level.as_str().to_uppercase(), tidy(msg));
            for (k, v) in strs {
                let _ = write!(l, " {k}={}", tidy(v));
            }
            for (k, v) in nums {
                let _ = write!(l, " {k}={v}");
            }
            l
        };
        let sink = self.sink.read().unwrap_or_else(|p| p.into_inner()).clone();
        sink(&line);
    }

    pub fn info(&self, msg: &str, strs: &[(&str, &str)]) {
        self.log(Level::Info, msg, strs, &[]);
    }

    pub fn warn(&self, msg: &str, strs: &[(&str, &str)]) {
        self.log(Level::Warn, msg, strs, &[]);
    }

    pub fn error(&self, msg: &str, strs: &[(&str, &str)]) {
        self.log(Level::Error, msg, strs, &[]);
    }
}

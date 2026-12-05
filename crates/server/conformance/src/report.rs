//! The table and the machine-readable report.

use std::fmt::Write;

use serde_json::{Value, json};

use crate::Level;

#[derive(Debug, Clone)]
pub enum Outcome {
    Pass,
    Fail(String),
    Skip(String),
}

#[derive(Debug, Clone)]
pub struct Row {
    pub id: &'static str,
    pub section: &'static str,
    pub level: Level,
    pub title: &'static str,
    pub outcome: Outcome,
    pub ms: u64,
}

#[derive(Debug, Clone)]
pub struct Report {
    pub url: String,
    pub rows: Vec<Row>,
}

impl Report {
    fn count(&self, f: impl Fn(&Row) -> bool) -> usize {
        self.rows.iter().filter(|r| f(r)).count()
    }

    pub fn must_failures(&self) -> usize {
        self.count(|r| r.level == Level::Must && matches!(r.outcome, Outcome::Fail(_)))
    }

    pub fn should_failures(&self) -> usize {
        self.count(|r| r.level == Level::Should && matches!(r.outcome, Outcome::Fail(_)))
    }

    pub fn passed(&self) -> usize {
        self.count(|r| matches!(r.outcome, Outcome::Pass))
    }

    pub fn skipped(&self) -> usize {
        self.count(|r| matches!(r.outcome, Outcome::Skip(_)))
    }

    /// The failures, one line each, for assertion messages.
    pub fn failures(&self) -> String {
        let mut s = String::new();
        for r in &self.rows {
            if let Outcome::Fail(m) = &r.outcome {
                let _ = writeln!(s, "{} {} {}: {m}", r.level.as_str(), r.id, r.title);
            }
        }
        s
    }

    pub fn table(&self) -> String {
        let mut s = String::new();
        let w = self.rows.iter().map(|r| r.id.len()).max().unwrap_or(10);
        let _ = writeln!(
            s,
            "{:<w$}  {:<6}  {:<4}  {:>6}  detail",
            "check", "level", "res", "ms"
        );
        for r in &self.rows {
            let (res, detail) = match &r.outcome {
                Outcome::Pass => ("ok", String::new()),
                Outcome::Fail(m) => ("FAIL", m.clone()),
                Outcome::Skip(m) => ("skip", m.clone()),
            };
            let _ = writeln!(
                s,
                "{:<w$}  {:<6}  {:<4}  {:>6}  {}",
                r.id,
                r.level.as_str(),
                res,
                r.ms,
                detail.replace('\n', " ")
            );
        }
        let _ = writeln!(
            s,
            "\n{} checks: {} passed, {} skipped, {} MUST failed, {} SHOULD failed",
            self.rows.len(),
            self.passed(),
            self.skipped(),
            self.must_failures(),
            self.should_failures()
        );
        s
    }

    pub fn json(&self) -> Value {
        let checks: Vec<Value> = self
            .rows
            .iter()
            .map(|r| {
                let (status, reason) = match &r.outcome {
                    Outcome::Pass => ("pass", Value::Null),
                    Outcome::Fail(m) => ("fail", json!(m)),
                    Outcome::Skip(m) => ("skip", json!(m)),
                };
                json!({
                    "id": r.id, "section": r.section, "level": r.level.as_str(),
                    "title": r.title, "status": status, "reason": reason, "ms": r.ms,
                })
            })
            .collect();
        json!({
            "url": self.url,
            "summary": {
                "total": self.rows.len(), "passed": self.passed(), "skipped": self.skipped(),
                "must_failed": self.must_failures(), "should_failed": self.should_failures(),
            },
            "checks": checks,
        })
    }
}

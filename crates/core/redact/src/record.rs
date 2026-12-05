//! `PARLA_RECORD` recorder. Debug builds only.
//!
//! Every exchange and websocket frame goes through the [`Redactor`] before it
//! touches disk, in the same layout `recon redact` writes, so `recon extract`
//! and `recon:diff` read a recording like any other capture. A file whose
//! redacted text still trips the leak checker is dropped, never written.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::doc;
use crate::ids::create_private;
use crate::{IdMap, Redactor, RuleSet, check_text, create_private_dir, write_private};

/// Environment variable naming the output directory.
pub const ENV_VAR: &str = "PARLA_RECORD";

/// Which way a websocket frame travelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Send,
    Receive,
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Direction::Send => "send",
            Direction::Receive => "receive",
        }
    }
}

/// Recording exists only in debug builds.
pub const fn enabled() -> bool {
    cfg!(debug_assertions)
}

struct State {
    redactor: Redactor,
    http: usize,
    ws: usize,
    index: Index,
}

/// What closes the index array on disk; each new entry overwrites it and writes it again.
const INDEX_TAIL: &str = "\n]\n";

/// `index.json`, grown one entry per event.
///
/// The file is always the pretty-printed JSON array `recon redact` writes. An
/// event overwrites the closing bracket with its entry and a new bracket, so its
/// cost does not depend on how many entries came before, and no entry is kept in
/// memory.
#[derive(Default)]
enum Index {
    /// No entry yet: the file is created (or emptied) by the first one.
    #[default]
    Empty,
    /// `end` is the offset of [`INDEX_TAIL`].
    Open {
        file: std::fs::File,
        end: u64,
        /// Bytes written to the file so far.
        #[cfg(test)]
        written: u64,
    },
    /// A write failed, so the file may be cut short: nothing more is appended.
    Failed,
}

impl Index {
    /// Add `entry`, unless its text trips the leak checker.
    fn push(&mut self, path: &Path, entry: &Value, rules: &dyn RuleSet) {
        use std::io::{Seek, SeekFrom, Write};

        let pretty = serde_json::to_string_pretty(entry).expect("json serialises");
        // One array element, indented as `to_string_pretty` indents it inside the array.
        let mut chunk = String::with_capacity(pretty.len() + 16);
        chunk.push_str(match self {
            Index::Empty => "[",
            _ => ",",
        });
        for line in pretty.lines() {
            chunk.push_str("\n  ");
            chunk.push_str(line);
        }
        if !check_text(&chunk, rules).is_empty() {
            return;
        }
        let body = chunk.len() as u64;
        chunk.push_str(INDEX_TAIL);
        match std::mem::replace(self, Index::Failed) {
            Index::Empty => {
                let Ok(mut file) = create_private(path) else {
                    return;
                };
                if file.write_all(chunk.as_bytes()).is_ok() {
                    *self = Index::Open {
                        file,
                        end: body,
                        #[cfg(test)]
                        written: chunk.len() as u64,
                    };
                }
            }
            Index::Open {
                mut file,
                end,
                #[cfg(test)]
                written,
            } => {
                let wrote = file
                    .seek(SeekFrom::Start(end))
                    .and_then(|_| file.write_all(chunk.as_bytes()));
                if wrote.is_ok() {
                    *self = Index::Open {
                        file,
                        end: end + body,
                        #[cfg(test)]
                        written: written + chunk.len() as u64,
                    };
                }
            }
            Index::Failed => {}
        }
    }
}

pub struct Recorder {
    dir: PathBuf,
    state: Mutex<State>,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder").field("dir", &self.dir).finish()
    }
}

impl Recorder {
    /// Record into `dir` (created owner-only if missing). `None` in release builds.
    pub fn new(dir: &Path, rules: Arc<dyn RuleSet>) -> Option<Recorder> {
        if !enabled() {
            return None;
        }
        create_private_dir(dir).ok()?;
        Some(Recorder {
            dir: dir.to_path_buf(),
            state: Mutex::new(State {
                redactor: Redactor::new(IdMap::new(), rules),
                http: 0,
                ws: 0,
                index: Index::Empty,
            }),
        })
    }

    /// `PARLA_RECORD=<dir>` turns recording on. `None` when unset, empty or in release builds.
    pub fn from_env(rules: Arc<dyn RuleSet>) -> Option<Recorder> {
        Self::from_value(std::env::var(ENV_VAR).ok().as_deref(), rules)
    }

    /// [`Recorder::from_env`] with the variable's value passed in.
    pub fn from_value(value: Option<&str>, rules: Arc<dyn RuleSet>) -> Option<Recorder> {
        let dir = value.filter(|v| !v.is_empty())?;
        Self::new(Path::new(dir), rules)
    }

    /// Writes `doc` as `name` unless its redacted text still trips the leak
    /// checker; returns whether the file is on disk.
    fn write(&self, st: &mut State, name: &str, doc: &Value) -> bool {
        let text = serde_json::to_string_pretty(doc).expect("json serialises") + "\n";
        if !check_text(&text, st.redactor.rules()).is_empty() {
            return false;
        }
        write_private(&self.dir.join(name), text.as_bytes()).is_ok()
    }

    /// Add the entry of a file that is on disk to `index.json`.
    fn index(&self, st: &mut State, entry: &Value) {
        let State {
            redactor, index, ..
        } = st;
        index.push(&self.dir.join("index.json"), entry, redactor.rules());
    }

    /// Record one HTTP exchange. `form` is the decoded request form (the `token` field
    /// included; it is redacted here).
    pub fn record_http(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        form: &[(String, String)],
        status: u16,
        body: &str,
    ) {
        let Ok(mut st) = self.state.lock() else {
            return;
        };
        let st = &mut *st;
        let r = &mut st.redactor;
        let url = r.redact_url(url);
        let rules = Arc::clone(r.rules_arc());
        let label = url::Url::parse(&url)
            .ok()
            .and_then(|u| rules.method_name(&u))
            .map(|m| doc::sanitize(&m))
            .unwrap_or_else(|| doc::sanitize(&method.to_ascii_lowercase()));
        let kept: Vec<Value> = headers
            .iter()
            .filter_map(|(k, v)| {
                let k = k.to_ascii_lowercase();
                doc::keep_header(&k, &*rules).then(|| json!([k, r.redact_url(v)]))
            })
            .collect();
        let mut fields = form.to_vec();
        r.redact_form(&mut fields);
        let fields: Vec<Value> = fields.into_iter().map(|(k, v)| json!([k, v])).collect();
        let mut request = json!({ "headers": kept, "query": [] });
        if !fields.is_empty() {
            request["body"] = json!({ "form": fields });
        }
        let mut response = json!({ "status": status, "mime": "", "headers": [] });
        if !body.is_empty() {
            response["body"] = doc::body_value(r, "", body);
        }
        st.http += 1;
        let name = doc::http_file(st.http, &label);
        let doc = json!({
            "method": method.to_ascii_uppercase(),
            "url": url,
            "request": request,
            "response": response,
        });
        let entry = doc::http_index(&name, &label, status.into());
        if self.write(st, &name, &doc) {
            self.index(st, &entry);
        }
    }

    /// Record one websocket text frame.
    pub fn record_ws(&self, direction: Direction, frame: &str) {
        let Ok(mut st) = self.state.lock() else {
            return;
        };
        let st = &mut *st;
        let dir = direction.as_str();
        let (kind, data) = match serde_json::from_str::<Value>(frame) {
            Ok(mut v) => {
                st.redactor.redact_json(&mut v);
                let kind = v
                    .get("type")
                    .and_then(Value::as_str)
                    .map(doc::sanitize)
                    .unwrap_or_else(|| dir.to_string());
                (kind, json!({ "json": v }))
            }
            Err(_) => (
                dir.to_string(),
                json!({ "text": st.redactor.redact_prose(frame) }),
            ),
        };
        st.ws += 1;
        let name = doc::ws_file(st.ws, &kind);
        let doc = json!({
            "direction": dir,
            "opcode": 1,
            "url": "wss://ws.example.test/",
            "data": data,
        });
        let entry = doc::ws_index(&name, &kind);
        if self.write(st, &name, &doc) {
            self.index(st, &entry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FakeRules;

    fn index_bytes(rec: &Recorder) -> u64 {
        match rec.state.lock().unwrap().index {
            Index::Open { written, .. } => written,
            _ => 0,
        }
    }

    /// Each event adds its own entry to the index; it does not write the earlier ones again.
    #[test]
    fn index_write_per_event_does_not_grow_with_the_session() {
        if !enabled() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let rec = Recorder::new(dir.path(), Arc::new(FakeRules::default())).unwrap();
        let frame = r#"{"type":"item_added"}"#;
        let mut per_event = Vec::new();
        for _ in 0..200 {
            let before = index_bytes(&rec);
            rec.record_ws(Direction::Receive, frame);
            per_event.push(index_bytes(&rec) - before);
        }
        assert!(per_event[1] > 0);
        assert_eq!(
            per_event[199], per_event[1],
            "event 200 wrote {} index bytes, event 2 wrote {}",
            per_event[199], per_event[1]
        );
        let total: u64 = per_event.iter().sum();
        let on_disk = std::fs::metadata(dir.path().join("index.json"))
            .unwrap()
            .len();
        assert!(
            total < on_disk * 2,
            "wrote {total} bytes for a {on_disk} byte index"
        );
    }
}

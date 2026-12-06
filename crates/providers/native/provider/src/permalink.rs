//! Permalinks (protocol section 9.8): `{public_url}/m/{uuid}`. The domain
//! names a message by `(conversation, ts)` but the link needs the message's
//! `uuid`, so the provider remembers the uuids of messages it has seen.
//! The memory is bounded: the oldest entry goes first.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use parla_protocol as p;

/// Most uuids kept at once.
const CAPACITY: usize = 4096;

#[derive(Default)]
struct Seen {
    ids: HashMap<(String, u64), String>,
    order: VecDeque<(String, u64)>,
}

/// The link template of discovery and the uuids seen so far.
pub struct Permalinks {
    template: Option<String>,
    seen: Mutex<Seen>,
}

impl Permalinks {
    /// `template` is discovery's `permalink` (`.../m/{uuid}`); without one
    /// the server offers no permalinks.
    pub fn new(template: Option<String>) -> Permalinks {
        Permalinks {
            template: template.filter(|t| t.contains("{uuid}")),
            seen: Mutex::new(Seen::default()),
        }
    }

    /// Remembers the uuid of `m`.
    pub fn note(&self, m: &p::Message) {
        if self.template.is_none() || m.uuid.is_empty() {
            return;
        }
        let Ok(mut s) = self.seen.lock() else { return };
        let key = (m.conversation.clone(), m.ts);
        if s.ids.insert(key.clone(), m.uuid.clone()).is_none() {
            s.order.push_back(key);
            while s.order.len() > CAPACITY {
                if let Some(old) = s.order.pop_front() {
                    s.ids.remove(&old);
                }
            }
        }
    }

    /// The link of a message seen before.
    pub fn url(&self, conversation: &str, ts: u64) -> Option<String> {
        let template = self.template.as_ref()?;
        let s = self.seen.lock().ok()?;
        let uuid = s.ids.get(&(conversation.to_owned(), ts))?;
        Some(template.replace("{uuid}", &p::encode_component(uuid)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(c: &str, ts: u64, uuid: &str) -> p::Message {
        serde_json::from_value(serde_json::json!({
            "conversation": c, "ts": ts, "uuid": uuid
        }))
        .unwrap()
    }

    #[test]
    fn links_are_built_from_seen_messages_only() {
        let l = Permalinks::new(Some("http://h/m/{uuid}".into()));
        assert!(l.url("c1", 5).is_none());
        l.note(&msg("c1", 5, "u-1"));
        assert_eq!(l.url("c1", 5).as_deref(), Some("http://h/m/u-1"));
        assert!(l.url("c1", 6).is_none());
        l.note(&msg("c1", 7, ""));
        assert!(l.url("c1", 7).is_none());
    }

    #[test]
    fn no_template_means_no_links() {
        let l = Permalinks::new(None);
        l.note(&msg("c1", 5, "u-1"));
        assert!(l.url("c1", 5).is_none());
        assert!(
            Permalinks::new(Some("http://h/m/".into()))
                .url("c1", 5)
                .is_none()
        );
    }

    #[test]
    fn the_memory_is_bounded() {
        let l = Permalinks::new(Some("http://h/m/{uuid}".into()));
        for i in 0..(CAPACITY as u64 + 10) {
            l.note(&msg("c", i, &format!("u{i}")));
        }
        assert!(l.url("c", 0).is_none());
        assert!(l.url("c", CAPACITY as u64 + 9).is_some());
        assert_eq!(l.seen.lock().unwrap().ids.len(), CAPACITY);
    }
}

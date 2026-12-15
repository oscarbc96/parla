//! Drafts (`drafts.*`, 2026-12-15 capture; see
//! docs/providers/slack/web-client/drafts.md). Slack names a draft by an id
//! the neutral side does not know, so this module keeps a bounded map between
//! the neutral key (conversation and thread) and that id, filled by reads,
//! writes and frames, and translates between blocks and the wire text.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use domain::{ConversationId, DraftKey, MessageTs, ProviderError, ProviderEvent, RemoteDraft};
use futures::future::BoxFuture;
use serde_json::json;
use slack_api::{ApiError, DraftRaw};
use slack_realtime::event::SlackEvent;

use crate::provider::{OrFail, Shared, SlackProvider};

/// Drafts the id map holds at most; the oldest entry goes first.
pub(crate) const MAP_CAP: usize = 1000;

/// What a write needs to name an existing draft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Known {
    pub id: String,
    pub file_ids: Vec<String>,
}

/// The ids of the drafts seen, by key and by Slack id, bounded by [`MAP_CAP`].
#[derive(Debug, Default)]
pub(crate) struct DraftMap {
    by_key: HashMap<DraftKey, Known>,
    by_id: HashMap<String, DraftKey>,
    /// Insertion order, for eviction.
    order: VecDeque<DraftKey>,
    /// Whether a list filled the map this session: before that, a key the
    /// map lacks may still have a draft on the server.
    pub(crate) listed: bool,
}

impl DraftMap {
    pub(crate) fn get(&self, key: &DraftKey) -> Option<Known> {
        self.by_key.get(key).cloned()
    }

    #[cfg(test)]
    pub(crate) fn key_of(&self, id: &str) -> Option<DraftKey> {
        self.by_id.get(id).cloned()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.by_key.len()
    }

    pub(crate) fn insert(&mut self, key: DraftKey, id: &str, file_ids: Vec<String>) {
        if let Some(old) = self.by_key.get(&key)
            && old.id != id
        {
            self.by_id.remove(&old.id);
        }
        // An id that moved to another key leaves the old key.
        if let Some(other) = self.by_id.get(id).cloned()
            && other != key
        {
            self.remove_key(&other);
        }
        if self
            .by_key
            .insert(
                key.clone(),
                Known {
                    id: id.to_string(),
                    file_ids,
                },
            )
            .is_none()
        {
            self.order.push_back(key.clone());
        }
        self.by_id.insert(id.to_string(), key);
        while self.order.len() > MAP_CAP {
            if let Some(old) = self.order.pop_front()
                && let Some(k) = self.by_key.remove(&old)
            {
                self.by_id.remove(&k.id);
            }
        }
    }

    pub(crate) fn remove_key(&mut self, key: &DraftKey) {
        if let Some(k) = self.by_key.remove(key) {
            self.by_id.remove(&k.id);
            self.order.retain(|o| o != key);
        }
    }

    /// Forgets the draft `id`; its key when it was known.
    pub(crate) fn remove_id(&mut self, id: &str) -> Option<DraftKey> {
        let key = self.by_id.remove(id)?;
        self.by_key.remove(&key);
        self.order.retain(|o| *o != key);
        Some(key)
    }
}

/// Seconds of a Slack timestamp (`"1794526042.797451"`); 0 when unreadable.
fn secs_of(ts: &str) -> i64 {
    ts.split('.')
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// The key a draft belongs to: one destination, a channel and maybe a parent.
fn key_of(d: &DraftRaw) -> Option<DraftKey> {
    let [dest] = d.destinations.as_slice() else {
        return None;
    };
    if dest.channel_id.is_empty() {
        return None;
    }
    Some(DraftKey {
        conversation: ConversationId(Arc::from(dest.channel_id.as_str())),
        thread: dest
            .thread_ts
            .as_deref()
            .filter(|t| !t.is_empty())
            .map(|t| MessageTs(Arc::from(t))),
    })
}

/// Whether the draft is one Parla syncs: active, not scheduled.
fn is_live(d: &DraftRaw) -> bool {
    !d.id.is_empty() && !d.is_sent && !d.is_deleted && d.date_scheduled == 0.0
}

/// The neutral draft, with its key; `None` for one Parla does not sync (not
/// active, scheduled, several destinations, or blocks it cannot write back).
fn remote_of(d: &DraftRaw) -> Option<RemoteDraft> {
    if !is_live(d) {
        return None;
    }
    let key = key_of(d)?;
    let raw = serde_json::value::to_raw_value(&d.blocks).ok()?;
    let text = slack_markup::blocks_to_wire(&raw)?;
    Some(RemoteDraft {
        key,
        text: Arc::from(text.as_str()),
        updated: secs_of(&d.last_updated_ts),
    })
}

/// The `blocks` param for the wire text: its rich text, or one plain section
/// when the text has a part rich text cannot carry.
fn blocks_of(wire: &str) -> String {
    let out = slack_markup::outgoing(wire);
    out.blocks.unwrap_or_else(|| {
        json!([{
            "type": "rich_text",
            "elements": [{
                "type": "rich_text_section",
                "elements": [{ "type": "text", "text": out.text }]
            }]
        }])
        .to_string()
    })
}

fn is_not_found(e: &ApiError) -> bool {
    matches!(e, ApiError::Slack { error, .. } if error == "draft_not_found")
}

fn channel_of(key: &DraftKey) -> &str {
    &key.conversation.0
}

fn thread_of(key: &DraftKey) -> Option<&str> {
    key.thread.as_ref().map(|t| &*t.0)
}

impl Shared {
    /// The neutral event a draft frame stands for, updating the id map:
    /// `None` when the frame is not a draft frame, `Some(None)` when it is
    /// one that changes nothing (an unknown id, a draft not synced).
    pub(crate) fn draft_event(&self, e: &SlackEvent) -> Option<Option<ProviderEvent>> {
        Some(match e {
            SlackEvent::DraftUpserted { draft, .. } => {
                let mut map = self.drafts.lock().unwrap();
                match remote_of(draft) {
                    Some(r) => {
                        map.insert(r.key.clone(), &draft.id, draft.file_ids.clone());
                        Some(ProviderEvent::DraftChanged {
                            key: r.key,
                            text: Some(r.text),
                            updated: r.updated,
                        })
                    }
                    // Sent, deleted, scheduled or now several destinations:
                    // no longer a draft Parla syncs, so a known one goes.
                    None if !is_live(draft) || key_of(draft).is_none() => map
                        .remove_id(&draft.id)
                        .map(|key| ProviderEvent::DraftChanged {
                            key,
                            text: None,
                            updated: secs_of(&draft.last_updated_ts),
                        }),
                    None => None,
                }
            }
            SlackEvent::DraftDeleted { id, event_ts } | SlackEvent::DraftSent { id, event_ts } => {
                self.drafts
                    .lock()
                    .unwrap()
                    .remove_id(id)
                    .map(|key| ProviderEvent::DraftChanged {
                        key,
                        text: None,
                        updated: secs_of(event_ts),
                    })
            }
            _ => return None,
        })
    }
}

impl SlackProvider {
    pub(crate) fn do_drafts(&self) -> BoxFuture<'_, Result<Vec<RemoteDraft>, ProviderError>> {
        Box::pin(async move {
            let list = self.sh.client.list_drafts().await.or_fail(&self.sh)?;
            let mut out = Vec::with_capacity(list.len());
            let mut map = self.sh.drafts.lock().unwrap();
            map.listed = true;
            for d in &list {
                if let Some(r) = remote_of(d) {
                    map.insert(r.key.clone(), &d.id, d.file_ids.clone());
                    out.push(r);
                }
            }
            Ok(out)
        })
    }

    pub(crate) fn do_put_draft(
        &self,
        key: &DraftKey,
        text: Option<&str>,
        edited: i64,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let key = key.clone();
        let text = text.map(str::to_string);
        Box::pin(async move {
            let mut known = self.sh.drafts.lock().unwrap().get(&key);
            // Before a list this session an unknown key may have a draft on
            // the server: read first, so a delete is not a no-op and an edit
            // is not a duplicate. A failed list fails the push (retried).
            if known.is_none() && !self.sh.drafts.lock().unwrap().listed {
                self.do_drafts().await?;
                known = self.sh.drafts.lock().unwrap().get(&key);
            }
            let edited_ms = edited.saturating_mul(1000);
            match (text, known) {
                (Some(t), None) => self.create_draft(&key, &t).await,
                (Some(t), Some(k)) => {
                    let blocks = blocks_of(&t);
                    match self
                        .sh
                        .client
                        .update_draft(
                            &k.id,
                            &blocks,
                            channel_of(&key),
                            thread_of(&key),
                            edited_ms,
                            &k.file_ids,
                        )
                        .await
                    {
                        Ok(d) => {
                            self.sh
                                .drafts
                                .lock()
                                .unwrap()
                                .insert(key, &d.id, d.file_ids);
                            Ok(())
                        }
                        // Gone on the server (deleted or sent elsewhere): a new one.
                        Err(e) if is_not_found(&e) => {
                            self.sh.drafts.lock().unwrap().remove_key(&key);
                            self.create_draft(&key, &t).await
                        }
                        Err(e) => Err(self.sh.fail(&e)),
                    }
                }
                (None, Some(k)) => {
                    match self.sh.client.delete_draft(&k.id, edited_ms).await {
                        Ok(()) => {}
                        Err(e) if is_not_found(&e) => {}
                        Err(e) => return Err(self.sh.fail(&e)),
                    }
                    self.sh.drafts.lock().unwrap().remove_key(&key);
                    Ok(())
                }
                (None, None) => Ok(()),
            }
        })
    }

    async fn create_draft(&self, key: &DraftKey, wire: &str) -> Result<(), ProviderError> {
        let blocks = blocks_of(wire);
        let msg_id = uuid::Uuid::new_v4().to_string();
        let d = self
            .sh
            .client
            .create_draft(&blocks, channel_of(key), thread_of(key), &msg_id)
            .await
            .or_fail(&self.sh)?;
        if !d.id.is_empty() {
            self.sh
                .drafts
                .lock()
                .unwrap()
                .insert(key.clone(), &d.id, d.file_ids);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn k(c: &str) -> DraftKey {
        DraftKey {
            conversation: ConversationId(Arc::from(c)),
            thread: None,
        }
    }

    #[test]
    fn the_map_is_bounded_and_drops_the_oldest() {
        let mut m = DraftMap::default();
        for i in 0..MAP_CAP + 5 {
            m.insert(k(&format!("C{i}")), &format!("Dr{i}"), vec![]);
        }
        assert_eq!(m.len(), MAP_CAP);
        assert_eq!(m.by_id.len(), MAP_CAP);
        assert_eq!(m.order.len(), MAP_CAP);
        assert!(m.get(&k("C0")).is_none());
        assert!(m.key_of("Dr0").is_none());
        assert!(m.get(&k(&format!("C{}", MAP_CAP + 4))).is_some());
    }

    #[test]
    fn a_key_with_a_new_id_forgets_the_old_one() {
        let mut m = DraftMap::default();
        m.insert(k("C1"), "Dr1", vec![]);
        m.insert(k("C1"), "Dr2", vec![]);
        assert!(m.key_of("Dr1").is_none());
        assert_eq!(m.key_of("Dr2"), Some(k("C1")));
        assert_eq!(m.len(), 1);
        assert_eq!(m.order.len(), 1);
    }

    #[test]
    fn removing_by_id_clears_every_index() {
        let mut m = DraftMap::default();
        m.insert(k("C1"), "Dr1", vec![]);
        assert_eq!(m.remove_id("Dr1"), Some(k("C1")));
        assert_eq!(m.remove_id("Dr1"), None);
        assert!(m.get(&k("C1")).is_none());
        assert!(m.order.is_empty());
    }

    #[test]
    fn text_rich_text_cannot_carry_goes_in_one_plain_section() {
        let v: Value = serde_json::from_str(&blocks_of("see <!date^1^{date}|x>")).unwrap();
        assert_eq!(v[0]["type"], "rich_text");
        assert_eq!(
            v[0]["elements"][0]["elements"][0]["text"],
            "see <!date^1^{date}|x>"
        );
    }
}

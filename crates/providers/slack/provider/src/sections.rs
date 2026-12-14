//! Sidebar sections (`users.channelSections.*`, 2026-12-11 capture; see
//! docs/providers/slack/web-client/sections.md). Slack keeps one linked list
//! of every section, system ones (channels, direct messages, stars, ...)
//! included; the neutral side only knows the user's own (`standard`) ones, so
//! this module translates between "above the custom section X" and Slack's
//! "next section in the whole list".

use std::sync::Arc;

use domain::{ConversationId, ProviderError, RemoteSection, RemoteSectionId, SectionChange};
use futures::future::BoxFuture;
use slack_api::ChannelSection;
use slack_realtime::event::SlackEvent;

use crate::map::map_error;
use crate::provider::{OrFail, SlackProvider};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    id: String,
    standard: bool,
    kind: String,
    emoji: String,
}

/// The whole section list in order, from the last read and the frames since.
/// Each section's `next` is the entry after it, so a frame moving one keeps
/// every other link right.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Order {
    list: Vec<Entry>,
    /// A frame named a position the cache cannot place; the next write reads
    /// the list again before trusting it.
    stale: bool,
}

impl Order {
    pub(crate) fn from_list(list: &[ChannelSection]) -> Self {
        Self {
            list: list
                .iter()
                .map(|s| Entry {
                    id: s.id.clone(),
                    standard: s.is_standard(),
                    kind: s.kind.clone(),
                    emoji: s.emoji.clone(),
                })
                .collect(),
            stale: false,
        }
    }

    fn pos(&self, id: &str) -> Option<usize> {
        self.list.iter().position(|e| e.id == id)
    }

    /// Whether writes can be built from the cache alone: it is not stale and
    /// holds `id` (when one is needed).
    fn serves(&self, id: Option<&str>) -> bool {
        !self.stale && id.is_none_or(|i| self.pos(i).is_some())
    }

    /// The emoji and the section below `id`, as the rename modal sends them.
    fn place_of(&self, id: &str) -> Option<(String, Option<String>)> {
        let at = self.pos(id)?;
        Some((
            self.list[at].emoji.clone(),
            self.list.get(at + 1).map(|e| e.id.clone()),
        ))
    }

    /// The first custom section after position `at` (exclusive).
    fn standard_after(&self, at: usize) -> Option<String> {
        self.list[at + 1..]
            .iter()
            .find(|e| e.standard)
            .map(|e| e.id.clone())
    }

    /// Where the upserted section now sits: removes it, puts it above `next`
    /// (last when the frame names none) and answers the custom section below
    /// it. A `next` the cache does not know leaves the section where it was
    /// (last when new) and marks the cache stale, so no reorder is invented.
    pub(crate) fn upsert(
        &mut self,
        id: &str,
        standard: bool,
        kind: &str,
        emoji: &str,
        next: Option<&str>,
    ) -> Option<String> {
        let was = self.pos(id);
        self.list.retain(|e| e.id != id);
        let at = match next {
            None => self.list.len(),
            Some(n) => self.pos(n).unwrap_or_else(|| {
                self.stale = true;
                was.map_or(self.list.len(), |w| w.min(self.list.len()))
            }),
        };
        self.list.insert(
            at,
            Entry {
                id: id.to_string(),
                standard,
                kind: kind.to_string(),
                emoji: emoji.to_string(),
            },
        );
        self.standard_after(at)
    }

    /// Our own move: puts the known section above `next` (last for `None`),
    /// as the echo frame will. A frame that follows finds it already there.
    fn moved(&mut self, id: &str, next: Option<&str>) {
        if let Some(e) = self.pos(id).map(|at| self.list[at].clone()) {
            self.upsert(id, e.standard, &e.kind, &e.emoji, next);
        }
    }

    /// Our own create: a custom section above `next` (last for `None`).
    fn created(&mut self, id: &str, next: Option<&str>) {
        self.upsert(id, true, "standard", "", next);
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.list.retain(|e| e.id != id);
    }

    /// The Slack `next_channel_section_id` that puts a section above the
    /// custom section `before`; for `None` (last of the custom ones) the
    /// section that follows the last custom one, which is also where a section
    /// that already is the last custom one stays.
    pub(crate) fn next_for(&self, before: Option<&str>) -> Option<String> {
        if let Some(b) = before {
            return Some(b.to_string());
        }
        match self.list.iter().rposition(|e| e.standard) {
            Some(last) => self.list.get(last + 1).map(|e| e.id.clone()),
            // No custom section yet: just above the direct messages.
            None => self
                .list
                .iter()
                .find(|e| e.kind == "direct_messages")
                .map(|e| e.id.clone()),
        }
    }
}

/// The neutral change a frame stands for; `None` for any other frame. The
/// outer `Option` says whether it was a section frame at all.
pub(crate) fn change_of(
    order: &mut Option<Order>,
    e: &SlackEvent,
) -> Option<Option<SectionChange>> {
    Some(match e {
        SlackEvent::SectionUpserted {
            id,
            name,
            emoji,
            kind,
            next,
        } => {
            let standard = kind == "standard";
            let before = match order {
                Some(o) => o.upsert(id, standard, kind, emoji, next.as_deref()),
                // The list was never read: the next section is the best guess.
                None => next.clone(),
            };
            standard.then(|| SectionChange::Upserted {
                id: RemoteSectionId(id.clone()),
                name: name.clone(),
                before: before.map(RemoteSectionId),
            })
        }
        SlackEvent::SectionDeleted { id } => {
            if let Some(o) = order {
                o.remove(id);
            }
            Some(SectionChange::Deleted {
                id: RemoteSectionId(id.clone()),
            })
        }
        SlackEvent::SectionChannelsAdded { id, channels } => {
            Some(SectionChange::ConversationsAdded {
                id: RemoteSectionId(id.clone()),
                conversations: ids(channels),
            })
        }
        SlackEvent::SectionChannelsRemoved { id, channels } => {
            Some(SectionChange::ConversationsRemoved {
                id: RemoteSectionId(id.clone()),
                conversations: ids(channels),
            })
        }
        _ => return None,
    })
}

fn ids(channels: &[String]) -> Vec<ConversationId> {
    channels
        .iter()
        .map(|c| ConversationId(Arc::from(c.as_str())))
        .collect()
}

impl SlackProvider {
    /// The list as Slack answers it now; also refreshes the order the live
    /// frames are read against. A frame applied while the read was in flight is
    /// overwritten here, which is self-healing: the list is the newer truth.
    /// The list call is unverified, so even an auth error from it is a plain
    /// failure: it must not end the session (the core merges nothing after a
    /// failed read).
    async fn read_sections(&self) -> Result<Vec<ChannelSection>, ProviderError> {
        let list = self.sh.client.channel_sections().await.map_err(|e| {
            if e.is_auth() {
                ProviderError::Other(e.to_string())
            } else {
                map_error(&e)
            }
        })?;
        *self.sh.section_order.lock().unwrap() = Some(Order::from_list(&list));
        Ok(list)
    }

    /// Applies our own successful write to the cached order, so the next write
    /// builds on it before the echo frame arrives (the frame then finds the
    /// same place and changes nothing). Nothing to do before the first read.
    fn note(&self, f: impl FnOnce(&mut Order)) {
        if let Some(o) = self.sh.section_order.lock().unwrap().as_mut() {
            f(o);
        }
    }

    /// Runs `f` on the cached order, reading the list first only when the
    /// cache is empty, stale, or lacks the section `need`.
    async fn with_order<T>(
        &self,
        need: Option<&str>,
        f: impl Fn(&Order) -> Option<T>,
    ) -> Result<T, ProviderError> {
        for _ in 0..2 {
            let hit = self
                .sh
                .section_order
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|o| o.serves(need).then(|| f(o)).flatten());
            if let Some(v) = hit {
                return Ok(v);
            }
            self.read_sections().await?;
        }
        Err(ProviderError::Other("section not found".into()))
    }

    pub(crate) fn do_sidebar_sections(
        &self,
    ) -> BoxFuture<'_, Result<Vec<RemoteSection>, ProviderError>> {
        Box::pin(async move {
            Ok(self
                .read_sections()
                .await?
                .into_iter()
                .filter(ChannelSection::is_standard)
                .map(|s| RemoteSection {
                    id: RemoteSectionId(s.id),
                    name: s.name,
                    conversations: ids(&s.channel_ids),
                })
                .collect())
        })
    }

    /// The channels of the `stars` system section (the Starred section of the
    /// web client); empty when the list has none. Reads the same hand-built,
    /// unverified list call as the sections (see
    /// `docs/providers/slack/web-client/sections.md`), so it also refreshes
    /// the cached section order.
    pub(crate) fn do_starred_conversations(
        &self,
    ) -> BoxFuture<'_, Result<Vec<ConversationId>, ProviderError>> {
        Box::pin(async move {
            Ok(self
                .read_sections()
                .await?
                .into_iter()
                .filter(|s| s.kind == "stars")
                .flat_map(|s| ids(&s.channel_ids))
                .collect())
        })
    }

    pub(crate) fn do_create_section(
        &self,
        name: &str,
        before: Option<&RemoteSectionId>,
    ) -> BoxFuture<'_, Result<RemoteSectionId, ProviderError>> {
        let (name, before) = (name.to_string(), before.cloned());
        Box::pin(async move {
            let next = self.next_for(before.as_ref()).await?;
            let id = self
                .sh
                .client
                .create_channel_section(&name, next.as_deref())
                .await
                .or_fail(&self.sh)?;
            self.note(|o| o.created(&id, next.as_deref()));
            Ok(RemoteSectionId(id))
        })
    }

    pub(crate) fn do_rename_section(
        &self,
        id: &RemoteSectionId,
        name: &str,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, name) = (id.clone(), name.to_string());
        Box::pin(async move {
            // The web client sends the whole section, so keep its emoji and place.
            let (emoji, next) = self.with_order(Some(&id.0), |o| o.place_of(&id.0)).await?;
            self.sh
                .client
                .rename_channel_section(&id.0, &name, &emoji, next.as_deref())
                .await
                .or_fail(&self.sh)?;
            // The cache keeps no names and the rename sent the place it
            // already holds, so there is nothing to change.
            Ok(())
        })
    }

    pub(crate) fn do_move_section(
        &self,
        id: &RemoteSectionId,
        before: Option<&RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, before) = (id.clone(), before.cloned());
        Box::pin(async move {
            let next = self.next_for(before.as_ref()).await?;
            self.sh
                .client
                .move_channel_section(&id.0, next.as_deref())
                .await
                .or_fail(&self.sh)?;
            self.note(|o| o.moved(&id.0, next.as_deref()));
            Ok(())
        })
    }

    /// The Slack section a move or create goes above. Naming a custom section
    /// needs no list; "last" does.
    async fn next_for(
        &self,
        before: Option<&RemoteSectionId>,
    ) -> Result<Option<String>, ProviderError> {
        match before {
            Some(b) => Ok(Some(b.0.clone())),
            None => self.with_order(None, |o| Some(o.next_for(None))).await,
        }
    }

    pub(crate) fn do_delete_section(
        &self,
        id: &RemoteSectionId,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let id = id.clone();
        Box::pin(async move {
            self.sh
                .client
                .delete_channel_section(&id.0)
                .await
                .or_fail(&self.sh)?;
            self.note(|o| o.remove(&id.0));
            Ok(())
        })
    }

    pub(crate) fn do_move_section_conversation(
        &self,
        c: &ConversationId,
        from: Option<&RemoteSectionId>,
        to: Option<&RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (c, from, to) = (c.clone(), from.cloned(), to.cloned());
        Box::pin(async move {
            self.sh
                .client
                .update_section_channels(
                    &[&c.0],
                    from.as_ref().map(|f| f.0.as_str()),
                    to.as_ref().map(|t| t.0.as_str()),
                )
                .await
                .or_fail(&self.sh)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// stars, channels, Work (custom), DMs, Later (custom), connect.
    fn order() -> Order {
        let s = |id: &str, kind: &str| Entry {
            id: id.to_string(),
            standard: kind == "standard",
            kind: kind.to_string(),
            emoji: String::new(),
        };
        Order {
            stale: false,
            list: vec![
                s("stars", "stars"),
                s("chan", "channels"),
                s("work", "standard"),
                s("dm", "direct_messages"),
                s("later", "standard"),
                s("conn", "slack_connect"),
            ],
        }
    }

    #[test]
    fn a_move_above_a_system_section_reads_as_above_the_next_custom_one() {
        let mut o = order();
        // Later moved right above the DMs: no custom section sits below it.
        assert_eq!(o.upsert("later", true, "standard", "", Some("dm")), None);
        // Work moved above the channels: Later is the next custom section.
        assert_eq!(
            o.upsert("work", true, "standard", "", Some("chan"))
                .as_deref(),
            Some("later")
        );
    }

    #[test]
    fn a_new_section_without_a_next_is_last() {
        let mut o = order();
        assert_eq!(o.upsert("new", true, "standard", "", None), None);
        assert_eq!(o.list.last().unwrap().id, "new");
    }

    #[test]
    fn last_means_after_the_last_custom_section() {
        let o = order();
        // Whether the section is new, Later (already last) or Work moving there.
        assert_eq!(o.next_for(None).as_deref(), Some("conn"));
        assert_eq!(o.next_for(Some("later")).as_deref(), Some("later"));
    }

    #[test]
    fn with_no_custom_section_the_first_goes_above_the_direct_messages() {
        let mut o = order();
        o.remove("work");
        o.remove("later");
        assert_eq!(o.next_for(None).as_deref(), Some("dm"));
    }

    #[test]
    fn a_system_section_moving_is_not_announced() {
        let mut o = Some(order());
        let e = SlackEvent::SectionUpserted {
            id: "chan".into(),
            name: String::new(),
            emoji: String::new(),
            kind: "channels".into(),
            next: Some("later".into()),
        };
        assert_eq!(change_of(&mut o, &e), Some(None));
    }

    #[test]
    fn an_unread_list_passes_the_next_section_through() {
        let e = SlackEvent::SectionUpserted {
            id: "a".into(),
            name: "A".into(),
            emoji: String::new(),
            kind: "standard".into(),
            next: Some("b".into()),
        };
        assert!(matches!(
            change_of(&mut None, &e),
            Some(Some(SectionChange::Upserted { before: Some(b), .. })) if b.0 == "b"
        ));
    }

    #[test]
    fn an_unknown_next_keeps_the_place_and_marks_the_cache_stale() {
        let mut o = order();
        // Later renamed, its next is a section the cache never saw: no reorder.
        assert_eq!(o.upsert("later", true, "standard", "", Some("zzz")), None);
        let ids: Vec<_> = o.list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["stars", "chan", "work", "dm", "later", "conn"]);
        assert!(!o.serves(None));
        // Work keeps its place too, still above Later.
        let mut o = order();
        assert_eq!(
            o.upsert("work", true, "standard", "", Some("zzz"))
                .as_deref(),
            Some("later")
        );
    }

    #[test]
    fn the_place_of_a_section_is_its_emoji_and_the_section_below() {
        let mut o = order();
        o.upsert("work", true, "standard", "briefcase", Some("dm"));
        assert_eq!(
            o.place_of("work"),
            Some(("briefcase".to_string(), Some("dm".to_string())))
        );
        assert_eq!(o.place_of("conn").unwrap().1, None);
        assert_eq!(o.place_of("nope"), None);
    }
}

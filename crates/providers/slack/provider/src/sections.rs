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

use crate::provider::{OrFail, SlackProvider};

/// The whole section list in order: id and whether it is one of the user's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Order(Vec<(String, bool, String)>);

impl Order {
    pub(crate) fn from_list(list: &[ChannelSection]) -> Self {
        Self(
            list.iter()
                .map(|s| (s.id.clone(), s.is_standard(), s.kind.clone()))
                .collect(),
        )
    }

    fn pos(&self, id: &str) -> Option<usize> {
        self.0.iter().position(|(i, ..)| i == id)
    }

    /// The first custom section after position `at` (exclusive).
    fn standard_after(&self, at: usize) -> Option<String> {
        self.0[at + 1..]
            .iter()
            .find(|(_, std, _)| *std)
            .map(|(id, ..)| id.clone())
    }

    /// Where the upserted section now sits: removes it, puts it above `next`
    /// (last when `next` is unknown) and answers the custom section below it.
    pub(crate) fn upsert(
        &mut self,
        id: &str,
        standard: bool,
        kind: &str,
        next: Option<&str>,
    ) -> Option<String> {
        self.0.retain(|(i, ..)| i != id);
        let at = next.and_then(|n| self.pos(n)).unwrap_or(self.0.len());
        self.0
            .insert(at, (id.to_string(), standard, kind.to_string()));
        self.standard_after(at)
    }

    pub(crate) fn remove(&mut self, id: &str) {
        self.0.retain(|(i, ..)| i != id);
    }

    /// The Slack `next_channel_section_id` that puts a section above the
    /// custom section `before`; for `None` (last of the custom ones) the
    /// section that follows the last custom one, which is also where a section
    /// that already is the last custom one stays.
    pub(crate) fn next_for(&self, before: Option<&str>) -> Option<String> {
        if let Some(b) = before {
            return Some(b.to_string());
        }
        match self.0.iter().rposition(|(_, std, _)| *std) {
            Some(last) => self.0.get(last + 1).map(|(id, ..)| id.clone()),
            // No custom section yet: just above the direct messages.
            None => self
                .0
                .iter()
                .find(|(_, _, kind)| kind == "direct_messages")
                .map(|(id, ..)| id.clone()),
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
            kind,
            next,
        } => {
            let standard = kind == "standard";
            let before = match order {
                Some(o) => o.upsert(id, standard, kind, next.as_deref()),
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
    /// frames are read against.
    async fn read_sections(&self) -> Result<Vec<ChannelSection>, ProviderError> {
        let list = self.sh.client.channel_sections().await.or_fail(&self.sh)?;
        *self.sh.section_order.lock().unwrap() = Some(Order::from_list(&list));
        Ok(list)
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

    pub(crate) fn do_create_section(
        &self,
        name: &str,
        before: Option<&RemoteSectionId>,
    ) -> BoxFuture<'_, Result<RemoteSectionId, ProviderError>> {
        let (name, before) = (name.to_string(), before.cloned());
        Box::pin(async move {
            let order = Order::from_list(&self.read_sections().await?);
            let next = order.next_for(before.as_ref().map(|b| b.0.as_str()));
            let id = self
                .sh
                .client
                .create_channel_section(&name, next.as_deref())
                .await
                .or_fail(&self.sh)?;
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
            let list = self.read_sections().await?;
            let s = list
                .iter()
                .find(|s| s.id == id.0)
                .ok_or(ProviderError::Other("section not found".into()))?;
            self.sh
                .client
                .rename_channel_section(&id.0, &name, &s.emoji, s.next.as_deref())
                .await
                .or_fail(&self.sh)
        })
    }

    pub(crate) fn do_move_section(
        &self,
        id: &RemoteSectionId,
        before: Option<&RemoteSectionId>,
    ) -> BoxFuture<'_, Result<(), ProviderError>> {
        let (id, before) = (id.clone(), before.cloned());
        Box::pin(async move {
            let order = Order::from_list(&self.read_sections().await?);
            let next = order.next_for(before.as_ref().map(|b| b.0.as_str()));
            self.sh
                .client
                .move_channel_section(&id.0, next.as_deref())
                .await
                .or_fail(&self.sh)
        })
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
                .or_fail(&self.sh)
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
        let s = |id: &str, kind: &str| (id.to_string(), kind == "standard", kind.to_string());
        Order(vec![
            s("stars", "stars"),
            s("chan", "channels"),
            s("work", "standard"),
            s("dm", "direct_messages"),
            s("later", "standard"),
            s("conn", "slack_connect"),
        ])
    }

    #[test]
    fn a_move_above_a_system_section_reads_as_above_the_next_custom_one() {
        let mut o = order();
        // Later now sits right above the DMs: Work is its only custom neighbour below? none.
        assert_eq!(o.upsert("later", true, "standard", Some("dm")), None);
        // Work moved above the channels: Later is the next custom section.
        assert_eq!(
            o.upsert("work", true, "standard", Some("chan")).as_deref(),
            Some("later")
        );
    }

    #[test]
    fn a_new_section_without_a_next_is_last() {
        let mut o = order();
        assert_eq!(o.upsert("new", true, "standard", None), None);
        assert_eq!(o.0.last().unwrap().0, "new");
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
            kind: "standard".into(),
            next: Some("b".into()),
        };
        assert!(matches!(
            change_of(&mut None, &e),
            Some(Some(SectionChange::Upserted { before: Some(b), .. })) if b.0 == "b"
        ));
    }
}

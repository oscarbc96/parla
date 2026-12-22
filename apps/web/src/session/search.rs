//! Search over the provider's server: the shared panel reads and starts it
//! through [`SearchSource`]. There is no local index in the browser app, so
//! messages and files come from the server only; people are the workspace's
//! members (and the server's directory), conversations the ones listed.
//! An answer for an older query, or one that lands after the session ended,
//! is dropped.

use components::{
    SearchResults, SearchRow, SearchScope, SearchSource, SearchTarget, author_name,
    format_date_time, resolve_user_ids,
};
use domain::{SearchQuery, SearchSort};

use super::*;

/// Hits asked for at a time by the people and files tabs.
const LIMIT: u32 = 50;
/// Message hits asked for at a time.
const PAGE: u32 = 20;
/// Hits kept per search: no further page is offered past it.
pub const SEARCH_KEPT: usize = 200;

/// The search in progress.
#[derive(Default)]
pub(super) struct Search {
    results: SearchResults,
    /// Counts the searches, so an answer for an older one is dropped.
    seq: u64,
    /// The query and cursor of the next page of message hits.
    next: Option<(SearchQuery, Arc<str>)>,
    /// The messages of the hits shown, so a page does not repeat one.
    seen: HashSet<MessageId>,
}

impl WebSession {
    /// Forgets the search: the results, the next page and any answer on its way.
    pub(crate) fn drop_search(&mut self) {
        let seq = self.search.seq + 1;
        self.search = Search {
            seq,
            ..Search::default()
        };
    }

    /// `#name` for channels, the plain name otherwise.
    fn conversation_label(&self, c: &ConversationId) -> String {
        match self.state.conversations.get(c) {
            Some(conv)
                if matches!(
                    conv.kind,
                    domain::ConversationKind::Channel | domain::ConversationKind::PrivateChannel
                ) =>
            {
                format!("#{}", conv.name)
            }
            Some(conv) => conv.name.to_string(),
            None => c.0.to_string(),
        }
    }

    /// One row for a message: conversation name, author and time.
    fn hit_row(
        &self,
        id: &MessageId,
        author: Option<&UserId>,
        snippet: &str,
        cx: &App,
    ) -> SearchRow {
        let clock = settings::Settings::default().messages.clock;
        let l = i18n::gpui::localizer(cx);
        SearchRow::message(
            id.clone(),
            self.conversation_label(&id.conversation),
            author_name(author.and_then(|u| self.state.members.get(u)), &l),
            format_date_time(&id.ts, clock, &components::time_zone(cx), &l),
            // Mentions come as ids; show the names, like a message does.
            resolve_user_ids(snippet, |id| {
                self.state
                    .members
                    .get(&UserId(Arc::from(id)))
                    .and_then(components::sidebar::best_name)
                    .map(|n| n.to_string())
            }),
        )
    }

    fn person_row(m: &Member) -> SearchRow {
        let name = if m.display_name.is_empty() {
            &m.real_name
        } else {
            &m.display_name
        };
        SearchRow {
            target: SearchTarget::Person(m.id.clone()),
            conversation: "".into(),
            author: "".into(),
            time: "".into(),
            snippet: name.to_string().into(),
        }
    }

    /// Starts a search. A blank query clears the results and never reaches
    /// the server. A newer search makes the answers of this one stale.
    pub(super) fn search_sorted(
        &mut self,
        scope: SearchScope,
        input: String,
        sort: SearchSort,
        cx: &mut Context<Self>,
    ) {
        self.search.seq += 1;
        let seq = self.search.seq;
        self.search.next = None;
        self.search.seen.clear();
        let input = input.trim().to_string();
        if input.is_empty() || self.closed || !self.caps.search {
            self.search.results = SearchResults::default();
            cx.notify();
            return;
        }
        let parsed = domain::parse_query(&input);
        let (mut q, warnings) = domain::resolve_query(&parsed, &self.state);
        q.sort = sort;
        let text = if parsed.text.is_empty() {
            input.clone()
        } else {
            parsed.text
        };
        let offline = self.state.connection == domain::Connection::Offline;
        let mut base = SearchResults {
            query: Arc::from(input.as_str()),
            scope,
            warnings,
            offline,
            pending: !offline,
            ..Default::default()
        };
        match scope {
            SearchScope::Messages => {
                self.search.results = base;
                if !offline {
                    self.search_page(seq, q, None, cx);
                }
            }
            SearchScope::Files => {
                self.search.results = base;
                if !offline {
                    self.search_files(seq, q, cx);
                }
            }
            SearchScope::People => {
                let needle = text.to_lowercase();
                let mut local: Vec<&Member> = self
                    .state
                    .members
                    .values()
                    .filter(|m| {
                        !m.deleted
                            && (m.display_name.to_lowercase().contains(&needle)
                                || m.real_name.to_lowercase().contains(&needle))
                    })
                    .collect();
                local.sort_by(|a, b| a.display_name.cmp(&b.display_name));
                let known: HashSet<UserId> = local.iter().map(|m| m.id.clone()).collect();
                base.rows = local
                    .into_iter()
                    .take(LIMIT as usize)
                    .map(Self::person_row)
                    .collect();
                self.search.results = base;
                if !offline {
                    self.search_people(seq, text, known, cx);
                }
            }
            SearchScope::Conversations => {
                let needle = text.to_lowercase();
                let mut local: Vec<&Conversation> = self
                    .state
                    .conversations
                    .values()
                    .filter(|c| c.name.to_lowercase().contains(&needle))
                    .collect();
                local.sort_by(|a, b| a.name.cmp(&b.name));
                base.rows = local
                    .into_iter()
                    .take(LIMIT as usize)
                    .map(|c| SearchRow {
                        target: SearchTarget::Conversation(c.id.clone()),
                        conversation: "".into(),
                        author: "".into(),
                        time: "".into(),
                        snippet: self.conversation_label(&c.id).into(),
                    })
                    .collect();
                // The server's channels the user is not in have no place to
                // open in the browser app: the listed ones are all there is.
                base.pending = false;
                self.search.results = base;
            }
        }
        cx.notify();
    }

    /// Asks the server for a page of message hits (`cursor` is `None` for the
    /// first). The answer lands only while this is still the current search.
    fn search_page(
        &mut self,
        seq: u64,
        q: SearchQuery,
        cursor: Option<Arc<str>>,
        cx: &mut Context<Self>,
    ) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let ask = q.clone();
            let retry = cursor.clone();
            let r = p.search_messages(&ask, cursor, PAGE).await;
            this.update(cx, |s, cx| {
                if s.closed || s.search.seq != seq {
                    return;
                }
                s.search.results.pending = false;
                match r {
                    Ok(page) => {
                        let room = SEARCH_KEPT.saturating_sub(s.search.results.remote.len());
                        let mut rows = Vec::new();
                        for h in page.items {
                            if rows.len() == room {
                                break;
                            }
                            // A conversation the workspace does not list has no
                            // place to open in the browser app.
                            if s.knows(&h.message.id.conversation)
                                && s.search.seen.insert(h.message.id.clone())
                            {
                                rows.push(s.hit_row(
                                    &h.message.id,
                                    h.message.author.as_ref(),
                                    &h.snippet,
                                    cx,
                                ));
                            }
                        }
                        s.search.results.remote.extend(rows);
                        let full = s.search.results.remote.len() >= SEARCH_KEPT;
                        let next = page.next.filter(|_| !full);
                        s.search.results.more = next.is_some();
                        s.search.next = next.map(|c| (q, c));
                    }
                    Err(e) => {
                        log::debug!("search failed: {e}");
                        match retry {
                            // A later page keeps the loaded hits and offers
                            // the same page again.
                            Some(c) => {
                                s.search.results.more_error = true;
                                s.search.results.more = true;
                                s.search.next = Some((q, c));
                            }
                            None => s.search.results.remote_error = true,
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn search_files(&mut self, seq: u64, q: SearchQuery, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.search_files(&q, None, LIMIT).await;
            this.update(cx, |s, cx| {
                if s.closed || s.search.seq != seq {
                    return;
                }
                s.search.results.pending = false;
                match r {
                    Ok(page) => {
                        s.search.results.remote = page
                            .items
                            .into_iter()
                            .filter_map(|h| {
                                let id = MessageId {
                                    conversation: h.conversation.filter(|c| s.knows(c))?,
                                    ts: h.ts?,
                                };
                                let name = h.file.title.as_deref().unwrap_or(&h.file.name);
                                Some(s.hit_row(&id, h.author.as_ref(), name, cx))
                            })
                            .take(SEARCH_KEPT)
                            .collect();
                    }
                    Err(_) => s.search.results.remote_error = true,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn search_people(
        &mut self,
        seq: u64,
        text: String,
        known: HashSet<UserId>,
        cx: &mut Context<Self>,
    ) {
        let p = self.provider.clone();
        cx.spawn(async move |this, cx| {
            let r = p.search_people(&text, LIMIT).await;
            this.update(cx, |s, cx| {
                if s.closed || s.search.seq != seq {
                    return;
                }
                s.search.results.pending = false;
                match r {
                    Ok(found) => {
                        s.search.results.remote = found
                            .iter()
                            .filter(|m| !known.contains(&m.id))
                            .take(SEARCH_KEPT)
                            .map(Self::person_row)
                            .collect();
                    }
                    Err(_) => s.search.results.remote_error = true,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks the server for the next page of the current message search.
    fn search_more(&mut self, cx: &mut Context<Self>) {
        if let Some((q, cursor)) = self.search.next.take() {
            let r = &mut self.search.results;
            r.pending = true;
            r.more = false;
            r.more_error = false;
            let seq = self.search.seq;
            self.search_page(seq, q, Some(cursor), cx);
            cx.notify();
        }
    }
}

impl SearchSource for WebSession {
    fn filter_choices(&self, prefix: &str) -> Vec<components::FilterChoice> {
        components::workspace_choices(&self.state, prefix)
    }

    fn search(&mut self, scope: SearchScope, input: String, sort: SearchSort, cx: &mut App) {
        self.defer_to(cx, move |s, cx| s.search_sorted(scope, input, sort, cx));
    }

    fn server_sorts(&self) -> &[SearchSort] {
        self.caps.search_sorts
    }

    fn more(&mut self, cx: &mut App) {
        self.defer_to(cx, WebSession::search_more);
    }

    fn search_results(&self) -> &SearchResults {
        &self.search.results
    }

    fn remote_search(&self) -> bool {
        self.caps.search
    }

    fn recent_searches(&self) -> &[Arc<str>] {
        &self.recent_searches
    }

    fn remember_search(&mut self, query: &str, cx: &mut App) {
        let q = query.to_string();
        self.defer_to(cx, move |s, cx| s.search_used(&q, cx));
    }

    fn clear_recent_searches(&mut self, cx: &mut App) {
        self.defer_to(cx, WebSession::clear_recent_searches);
    }

    fn local_index(&self) -> bool {
        false
    }
}

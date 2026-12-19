//! Drafts that follow the user across devices (`Capabilities::drafts_sync`):
//! a saved draft is pushed to the provider, the provider's drafts are merged
//! at every connect, and a draft another device changes arrives as an event.
//! Nothing here runs on a timer; a push happens when `save_draft` changed a
//! draft (conversation switch, thread close, quit), never while typing.

use domain::{ComposedText, DraftKey, RemoteDraft};
use gpui::Context;

use crate::session::{LateDraft, SessionEvent, StoreWrite, WorkspaceSession};

/// The most keys remembered as not pushed.
const UNPUSHED_MAX: usize = 1000;

impl WorkspaceSession {
    /// Sends a changed draft (`None` is a delete) to the provider. One push
    /// per key runs at a time: a save while one is in flight keeps only the
    /// latest body, sent when the first finishes. A failure leaves the key in
    /// `drafts_unpushed` for the next connect.
    pub(crate) fn push_draft(
        &mut self,
        key: &DraftKey,
        body: Option<&ComposedText>,
        edited: i64,
        cx: &mut Context<Self>,
    ) {
        if !self.provider.capabilities().drafts_sync {
            return;
        }
        let wire = body.map(|b| self.encoder.encode(b));
        if self.drafts_unpushed.len() < UNPUSHED_MAX {
            self.drafts_unpushed.insert(key.clone());
        }
        match self.drafts_pushing.get_mut(key) {
            Some(queued) => *queued = Some((wire, edited)),
            None => {
                self.drafts_pushing.insert(key.clone(), None);
                self.start_push(key.clone(), wire, edited, cx);
            }
        }
    }

    fn start_push(
        &mut self,
        key: DraftKey,
        wire: Option<String>,
        edited: i64,
        cx: &mut Context<Self>,
    ) {
        let (p, handle, k) = (
            self.provider.clone(),
            crate::runtime::handle(cx),
            key.clone(),
        );
        let lost = key.clone();
        self.run_or(
            cx,
            async move {
                crate::runtime::on_io(handle, async move {
                    p.put_draft(&k, wire.as_deref(), edited).await
                })
                .await
            },
            move |s, r, cx| s.push_done(key, r, cx),
            move |s, _| {
                s.drafts_pushing.remove(&lost);
            },
        );
    }

    /// A push ended: the body saved meanwhile goes next; otherwise the key is
    /// settled (pushed) or stays unpushed (failed).
    fn push_done(
        &mut self,
        key: DraftKey,
        r: Result<(), domain::ProviderError>,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = &r {
            crate::log::warn(&format!("draft push failed: {e}"));
        }
        match self.drafts_pushing.get_mut(&key).and_then(Option::take) {
            Some((wire, edited)) => self.start_push(key, wire, edited, cx),
            None => {
                self.drafts_pushing.remove(&key);
                if r.is_ok() {
                    self.drafts_unpushed.remove(&key);
                }
            }
        }
    }

    /// At connect: reads the provider's drafts and merges them with the local
    /// ones (see [`Self::merge_remote_drafts`]). Runs once the stored drafts
    /// are loaded.
    pub(crate) fn sync_drafts(&mut self, cx: &mut Context<Self>) {
        if !self.provider.capabilities().drafts_sync {
            return;
        }
        // Taken before the read: what is edited from here on is newer.
        let started = components::now_secs(cx);
        let (p, handle) = (self.provider.clone(), crate::runtime::handle(cx));
        let (st, ws) = (self.store_handle(), self.state.workspace.clone());
        self.run(
            cx,
            async move {
                let synced = st.drafts_synced_at(&ws).await.ok().flatten();
                let remote = crate::runtime::on_io(handle, async move { p.drafts().await }).await;
                (synced, remote)
            },
            move |s, (synced, remote), cx| match remote {
                Ok(all) => {
                    s.merge_remote_drafts(all, synced, cx);
                    s.note_drafts_synced(started, cx);
                }
                Err(e) => crate::log::warn(&format!("drafts: cannot read: {e}")),
            },
        );
    }

    /// Remembers the sync time. Never later than the edit of a draft still
    /// waiting to be pushed, so one the provider never got is not mistaken for
    /// one it dropped.
    fn note_drafts_synced(&mut self, started: i64, cx: &mut Context<Self>) {
        let at = self
            .drafts_unpushed
            .iter()
            .filter_map(|k| self.drafts.get(k).map(|(_, at)| *at))
            .fold(started, i64::min);
        let (st, ws) = (self.store_handle(), self.state.workspace.clone());
        self.run(
            cx,
            async move { st.drafts_synced_at_put(&ws, at).await },
            |_, r, _| {
                if let Err(e) = r {
                    crate::log::warn(&format!("drafts: sync time not kept: {e}"));
                }
            },
        );
    }

    /// Merges the provider's drafts with the local ones. `synced` is when the
    /// last merge read the provider (`None`: never).
    /// - A key whose push failed or is running keeps the local side.
    /// - On the provider only: taken (not when deleted here this session).
    /// - On both: the newer wins; a newer local one is pushed.
    /// - Local only: pushed when it is newer than `synced` (or there was no
    ///   sync); otherwise the provider dropped it (sent or deleted
    ///   elsewhere) and it goes locally.
    fn merge_remote_drafts(
        &mut self,
        all: Vec<RemoteDraft>,
        synced: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        let now = components::now_secs(cx);
        let retry: Vec<DraftKey> = self
            .drafts_unpushed
            .iter()
            .filter(|k| !self.drafts_pushing.contains_key(*k))
            .cloned()
            .collect();
        for k in &retry {
            match self.drafts.get(k).cloned() {
                Some((b, at)) => self.push_draft(k, Some(&b), at, cx),
                None => self.push_draft(k, None, now, cx),
            }
        }
        let mut remote_keys = std::collections::HashSet::with_capacity(all.len());
        for r in all {
            remote_keys.insert(r.key.clone());
            if self.drafts_pushing.contains_key(&r.key) || self.drafts_unpushed.contains(&r.key) {
                continue;
            }
            let body = self.decode_remote_draft(&r.text);
            match self.drafts.get(&r.key).cloned() {
                Some((local, at)) if at > r.updated => {
                    if local != body {
                        self.push_draft(&r.key, Some(&local), at, cx);
                    }
                }
                // Deleted here this session: not brought back.
                None if self.drafts_deleted.contains(&r.key) => {}
                _ => self.take_remote_draft(r.key, Some(body), r.updated, cx),
            }
        }
        let local_only: Vec<(DraftKey, ComposedText, i64)> = self
            .drafts
            .iter()
            .filter(|(k, _)| {
                !remote_keys.contains(*k)
                    && !self.drafts_unpushed.contains(*k)
                    && !self.drafts_pushing.contains_key(*k)
            })
            .map(|(k, (b, at))| (k.clone(), b.clone(), *at))
            .collect();
        for (k, b, at) in local_only {
            if synced.is_none_or(|t| at > t) {
                self.push_draft(&k, Some(&b), at, cx);
            } else {
                self.take_remote_draft(k, None, at, cx);
            }
        }
    }

    /// A draft changed on the provider (`None`: deleted or sent elsewhere).
    pub(crate) fn apply_remote_draft(
        &mut self,
        key: &DraftKey,
        text: Option<&str>,
        updated: i64,
        cx: &mut Context<Self>,
    ) {
        if !self.provider.capabilities().drafts_sync {
            return;
        }
        let body = text.map(|t| self.decode_remote_draft(t));
        self.take_remote_draft(key.clone(), body, updated, cx);
    }

    fn decode_remote_draft(&self, wire: &str) -> ComposedText {
        components::completion::relabel_decoded(&self.state, &self.encoder.decode(wire))
    }

    /// Takes a remote draft (or its deletion) when it is newer than the local
    /// one, into memory and the store; never pushes it back. Composers
    /// showing the key hear of it through `SessionEvent::DraftChanged`.
    fn take_remote_draft(
        &mut self,
        key: DraftKey,
        body: Option<ComposedText>,
        updated: i64,
        cx: &mut Context<Self>,
    ) {
        // Our own push is in flight: its echo (possibly in lossy fallback
        // text) must not replace what was saved.
        if body.is_some() && self.drafts_pushing.contains_key(&key) {
            return;
        }
        let local = self.drafts.get(&key).cloned();
        let (baseline, text, stored) = match (body, local) {
            (Some(b), _) if b.text.trim().is_empty() => return,
            (Some(b), Some((old, at))) => {
                if at >= updated || old == b {
                    return;
                }
                (old, b.clone(), Some(b))
            }
            (Some(b), None) => (ComposedText::plain(""), b.clone(), Some(b)),
            (None, Some((old, at))) => {
                if at > updated {
                    return;
                }
                (old, ComposedText::plain(""), None)
            }
            // Deleted elsewhere before the stored drafts came in: they must
            // not bring it back.
            (None, None) => {
                self.drafts_deleted.insert(key);
                return;
            }
        };
        match &stored {
            Some(b) => {
                self.drafts.insert(key.clone(), (b.clone(), updated));
                self.drafts_deleted.remove(&key);
            }
            None => {
                self.drafts.remove(&key);
                self.drafts_deleted.insert(key.clone());
            }
        }
        // A remote change settles the key: nothing local is waiting for it.
        self.drafts_unpushed.remove(&key);
        let (done, _rx) = futures::channel::oneshot::channel();
        self.queue_write(
            StoreWrite::Draft {
                ws: self.state.workspace.clone(),
                key: key.clone(),
                body: stored,
                edited: updated,
                done,
            },
            cx,
        );
        self.invalidate_rows();
        cx.notify();
        cx.emit(SessionEvent::DraftChanged(LateDraft {
            key,
            baseline,
            text,
        }));
    }
}

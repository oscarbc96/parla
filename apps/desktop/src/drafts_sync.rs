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
    /// Sends a changed draft (`None` is a delete) to the provider. A failure
    /// leaves the key in `drafts_unpushed` for the next connect.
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
        let (p, handle, k) = (
            self.provider.clone(),
            crate::runtime::handle(cx),
            key.clone(),
        );
        let done = key.clone();
        self.run(
            cx,
            async move {
                crate::runtime::on_io(handle, async move {
                    p.put_draft(&k, wire.as_deref(), edited).await
                })
                .await
            },
            move |s, r, _| match r {
                Ok(()) => {
                    s.drafts_unpushed.remove(&done);
                }
                Err(e) => crate::log::warn(&format!("draft push failed: {e}")),
            },
        );
    }

    /// A composer send clears the draft it came from, on the provider too.
    pub(crate) fn sent_clears_draft(&mut self, key: DraftKey, cx: &mut Context<Self>) {
        if self.provider.capabilities().drafts_sync && self.drafts.contains_key(&key) {
            self.forget_draft(key, cx);
        }
    }

    /// At connect: sends what failed to go before, reads the provider's
    /// drafts and merges them. A local draft the provider lacks stays.
    pub(crate) fn sync_drafts(&mut self, cx: &mut Context<Self>) {
        if !self.provider.capabilities().drafts_sync {
            return;
        }
        let now = components::now_secs(cx);
        let pending: Vec<(DraftKey, Option<String>, i64)> = self
            .drafts_unpushed
            .iter()
            .map(|k| match self.drafts.get(k) {
                Some((b, at)) => (k.clone(), Some(self.encoder.encode(b)), *at),
                None => (k.clone(), None, now),
            })
            .collect();
        let (p, handle) = (self.provider.clone(), crate::runtime::handle(cx));
        self.run(
            cx,
            async move {
                let mut sent = Vec::new();
                for (k, text, edited) in pending {
                    let (p, kk) = (p.clone(), k.clone());
                    let r = crate::runtime::on_io(handle.clone(), async move {
                        p.put_draft(&kk, text.as_deref(), edited).await
                    })
                    .await;
                    if r.is_ok() {
                        sent.push(k);
                    }
                }
                let remote = crate::runtime::on_io(handle, async move { p.drafts().await }).await;
                (sent, remote)
            },
            |s, (sent, remote), cx| {
                for k in sent {
                    s.drafts_unpushed.remove(&k);
                }
                match remote {
                    Ok(all) => s.merge_remote_drafts(all, cx),
                    Err(e) => crate::log::warn(&format!("drafts: cannot read: {e}")),
                }
            },
        );
    }

    fn merge_remote_drafts(&mut self, all: Vec<RemoteDraft>, cx: &mut Context<Self>) {
        for r in all {
            if self.drafts_unpushed.contains(&r.key) || self.drafts_deleted.contains(&r.key) {
                continue;
            }
            let body = self.decode_remote_draft(&r.text);
            self.take_remote_draft(r.key, Some(body), r.updated, cx);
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
            (None, None) => return,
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

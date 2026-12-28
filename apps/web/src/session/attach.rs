//! Attaching files: what the user picks, drops or pastes is staged on a draft
//! as bytes in memory, shown as chips in the composer and uploaded with the
//! message through the provider.
//!
//! Only offered when the provider has the `files` capability. The size of a
//! file is checked before any byte is read; the number of files per draft and
//! the bytes held in all are capped. Bytes are dropped when the message is
//! sent, the chip is removed, the conversation is left (a thread's files when
//! it closes), or the session ends. A send already going out is not cut short
//! by leaving: it ends where it started. Nothing here polls or keeps a timer.

use std::rc::Rc;

use components::{FileNotice, StagedFile, StagedState};
use domain::Upload;
use futures::future::{AbortHandle, abortable};
use i18n::LocalizedText;

use super::*;
use crate::attach::{FileChooser, MAX_STAGED, MAX_STAGED_BYTES, PickedFile};
use crate::download::safe_attach_name;

type Key = (ConversationId, Option<MessageTs>);

/// One staged file: reading (no upload yet), ready, going out or failed.
struct Staged {
    key: Key,
    id: u64,
    /// Shown on the chip, and the name the provider gets.
    name: gpui::SharedString,
    mime: Arc<str>,
    /// Declared at first, the real length once read.
    size: u64,
    upload: Option<Upload>,
    state: StagedState,
    /// The send this file is part of.
    batch: Option<u64>,
    /// The read in flight; dropped with the file.
    reading: Option<gpui::Task<()>>,
}

struct Batch {
    text: Option<String>,
    /// The send's own id: a retry is the same send, not a second message.
    client_id: domain::ClientMsgId,
    abort: Option<AbortHandle>,
}

pub(super) struct Attach {
    chooser: Rc<dyn FileChooser>,
    staged: Vec<Staged>,
    batches: HashMap<u64, Batch>,
    next_id: u64,
    /// The last notice raised here, to tell it from a download's.
    notice: Option<FileNotice>,
}

impl Attach {
    pub(super) fn new() -> Self {
        Self {
            chooser: crate::attach::default_chooser(),
            staged: Vec::new(),
            batches: HashMap::new(),
            next_id: 0,
            notice: None,
        }
    }

    /// The batches whose upload is under way.
    fn going_out(&self) -> HashSet<u64> {
        self.batches
            .iter()
            .filter(|(_, b)| b.abort.is_some())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Bytes held by files whose send is going out.
    fn sending_bytes(&self) -> u64 {
        let live = self.going_out();
        self.staged
            .iter()
            .filter(|s| s.batch.is_some_and(|b| live.contains(&b)))
            .map(|s| s.size)
            .sum()
    }

    fn held(&self) -> u64 {
        self.staged.iter().map(|s| s.size).sum()
    }

    /// Drops the files `gone` picks, aborting the sends they were part of.
    fn drop_where(&mut self, gone: impl Fn(&Staged) -> bool) -> bool {
        let before = self.staged.len();
        let mut batches = Vec::new();
        self.staged.retain(|s| {
            let g = gone(s);
            if g {
                batches.extend(s.batch);
            }
            !g
        });
        for b in batches {
            if !self.staged.iter().any(|s| s.batch == Some(b))
                && let Some(batch) = self.batches.remove(&b)
                && let Some(h) = batch.abort
            {
                h.abort();
            }
        }
        self.staged.len() != before
    }
}

/// A type the page reported, or the opaque one.
fn clean_mime(mime: &str) -> Arc<str> {
    let m = mime.trim();
    if m.is_empty() || m.len() > 127 || !m.contains('/') || m.chars().any(|c| c.is_control()) {
        Arc::from("application/octet-stream")
    } else {
        Arc::from(m.to_ascii_lowercase())
    }
}

impl WebSession {
    /// Where files are chosen (the page's own, unless a test brings one).
    pub fn set_file_chooser(&mut self, chooser: Rc<dyn FileChooser>) {
        self.attach.chooser = chooser;
    }

    /// Whether any file is staged, on a conversation or a thread.
    pub(crate) fn has_staged_files(&self) -> bool {
        !self.attach.staged.is_empty()
    }

    /// Files can be attached: the provider takes them and the session is live.
    pub(crate) fn can_attach(&self) -> bool {
        self.caps.files && !self.closed && self.state.session != domain::Session::Expired
    }

    /// Files can go out now: online and signed in.
    pub(super) fn attach_can_upload(&self) -> bool {
        self.can_attach() && self.state.connection == domain::Connection::Online
    }

    /// Says why something was refused. Inside the viewer while it is open
    /// (it covers the timeline); the newest notice replaces the last.
    fn attach_notice(&mut self, text: LocalizedText, cx: &mut Context<Self>) {
        let n = FileNotice::Error(text);
        if let Some(old) = self.attach.notice.replace(n.clone()) {
            self.withdraw_notice(&old, cx);
        }
        self.fail_file(n, true, cx);
    }

    /// `n` is the refusal raised by an attach (not a download's failure).
    pub(super) fn attach_notice_is(&self, n: Option<&FileNotice>) -> bool {
        n.is_some() && self.attach.notice.as_ref() == n
    }

    /// The conversation (and thread) a draft belongs to is still on screen.
    fn key_is_live(&self, key: &Key) -> bool {
        self.selected.as_ref() == Some(&key.0)
            && key.1.as_ref().is_none_or(|ts| {
                self.state.threads.contains_key(&MessageId {
                    conversation: key.0.clone(),
                    ts: ts.clone(),
                })
            })
    }

    /// Opens the file chooser; what is picked is staged on the draft of `c`.
    pub(super) fn open_chooser(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        cx: &mut App,
    ) {
        if !self.can_attach() {
            return;
        }
        // Opened here, inside the click: a browser refuses a chooser later.
        // What it answers goes to the draft it was opened for, if still shown.
        let picked = self.attach.chooser.choose();
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let files = picked.await;
            if !files.is_empty() {
                this.update(cx, |s, cx| s.stage_files(c, thread, files, cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Stages `files` on the draft of `c` (or its thread). A file over the
    /// limit is refused from its declared size, before it is read; once the
    /// draft holds [`MAX_STAGED`] files or the session [`MAX_STAGED_BYTES`],
    /// the rest are refused.
    pub fn stage_files(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        files: Vec<PickedFile>,
        cx: &mut Context<Self>,
    ) {
        let key: Key = (c, thread);
        if !self.can_attach() || !self.key_is_live(&key) {
            return;
        }
        // Only a refusal of ours is cleared: a download's notice stays.
        if let Some(n) = self.attach.notice.take() {
            self.withdraw_notice(&n, cx);
        }
        let fallback = i18n::gpui::localizer(cx)
            .text(&LocalizedText::new("web", "file-fallback-name"))
            .into_owned();
        let limit = self.files.limit;
        for f in files {
            let name = safe_attach_name(&f.name, &fallback);
            let in_draft = self.attach.staged.iter().filter(|s| s.key == key).count();
            if in_draft >= MAX_STAGED {
                self.attach_notice(
                    LocalizedText::new("web", "attach-too-many").with("count", MAX_STAGED as i64),
                    cx,
                );
                break;
            }
            if f.size > limit {
                self.attach_notice(
                    LocalizedText::new("web", "attach-too-large")
                        .with("name", name)
                        .with("limit", (limit / (1024 * 1024)).to_string()),
                    cx,
                );
                continue;
            }
            if self.attach.held() + f.size > MAX_STAGED_BYTES {
                // Bytes a send still going out holds are not the user's to
                // send first: say that they free themselves.
                let text = if self.attach.sending_bytes() > 0 {
                    LocalizedText::new("web", "attach-sending")
                } else {
                    LocalizedText::new("web", "attach-too-much")
                };
                self.attach_notice(
                    text.with("limit", (MAX_STAGED_BYTES / (1024 * 1024)).to_string()),
                    cx,
                );
                break;
            }
            self.attach.next_id += 1;
            let id = self.attach.next_id;
            let (size, mime) = (f.size, clean_mime(&f.mime));
            let shown = gpui::SharedString::from(name);
            let read = f.read();
            let task = cx.spawn(async move |this, cx| {
                let r = read.await;
                this.update(cx, |s, cx| s.read_done(id, r, cx)).ok();
            });
            self.attach.staged.push(Staged {
                key: key.clone(),
                id,
                name: shown,
                mime,
                size,
                upload: None,
                state: StagedState::Uploading(None),
                batch: None,
                reading: Some(task),
            });
        }
        cx.notify();
    }

    /// The bytes of staged file `id` were read (or not).
    fn read_done(&mut self, id: u64, r: Result<Vec<u8>, String>, cx: &mut Context<Self>) {
        let Some(i) = self.attach.staged.iter().position(|s| s.id == id) else {
            return;
        };
        let limit = self.files.limit;
        // What the other staged files hold, with this one at its real size.
        let others = self.attach.held() - self.attach.staged[i].size;
        let s = &mut self.attach.staged[i];
        // The task is the one running: let it end rather than cancel it here.
        if let Some(t) = s.reading.take() {
            t.detach();
        }
        let refused = match r {
            // What the file said about its size is not trusted.
            Ok(bytes) if bytes.len() as u64 > limit => Some(
                LocalizedText::new("web", "attach-too-large")
                    .with("name", s.name.to_string())
                    .with("limit", (limit / (1024 * 1024)).to_string()),
            ),
            // The declared size passed the cap; the real one must too.
            Ok(bytes) if others + bytes.len() as u64 > MAX_STAGED_BYTES => Some(
                LocalizedText::new("web", "attach-too-much")
                    .with("limit", (MAX_STAGED_BYTES / (1024 * 1024)).to_string()),
            ),
            Ok(bytes) => {
                s.size = bytes.len() as u64;
                s.upload = Some(Upload::from_bytes(
                    bytes,
                    Arc::<str>::from(s.name.as_ref()),
                    s.mime.clone(),
                ));
                s.state = StagedState::Ready;
                None
            }
            Err(e) => {
                log::debug!("could not read a file to attach: {e}");
                Some(
                    LocalizedText::new("web", "attach-read-failed")
                        .with("name", s.name.to_string()),
                )
            }
        };
        if let Some(text) = refused {
            self.attach.staged.remove(i);
            self.attach_notice(text, cx);
        }
        cx.notify();
    }

    pub(super) fn staged_chips(
        &self,
        c: &ConversationId,
        thread: Option<&MessageTs>,
    ) -> Vec<StagedFile> {
        self.attach
            .staged
            .iter()
            .filter(|s| &s.key.0 == c && s.key.1.as_ref() == thread)
            .map(|s| StagedFile {
                id: s.id,
                name: s.name.clone(),
                size: s.size,
                thumb: None,
                snippet: None,
                state: s.state.clone(),
            })
            .collect()
    }

    pub(super) fn unstage_file(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(batch) = self
            .attach
            .staged
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.batch)
        else {
            return;
        };
        self.attach.drop_where(|s| s.id == id);
        // Dropping the last file of a send aborted it. When others are left in
        // it, that send is cancelled too: they wait to be sent again.
        if let Some(b) = batch
            && self.attach.staged.iter().any(|s| s.batch == Some(b))
        {
            self.cancel_batch(b);
        }
        cx.notify();
    }

    pub(super) fn cancel_staged_file(&mut self, id: u64, cx: &mut Context<Self>) {
        match self.attach.staged.iter().find(|s| s.id == id) {
            Some(s) if s.batch.is_none() => self.unstage_file(id, cx),
            Some(s) => {
                if let Some(b) = s.batch {
                    self.cancel_batch(b);
                }
                cx.notify();
            }
            None => {}
        }
    }

    fn cancel_batch(&mut self, b: u64) {
        if let Some(h) = self.attach.batches.get_mut(&b).and_then(|x| x.abort.take()) {
            h.abort();
        }
        for s in self.attach.staged.iter_mut().filter(|s| s.batch == Some(b)) {
            if matches!(s.state, StagedState::Uploading(_)) {
                s.state = StagedState::Cancelled;
            }
        }
    }

    /// Uploads the ready files of a draft as one message, `text` as its comment.
    pub(super) fn send_staged_files(
        &mut self,
        c: ConversationId,
        thread: Option<MessageTs>,
        text: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_attach() {
            return;
        }
        if self.state.connection != domain::Connection::Online {
            return self.attach_notice(LocalizedText::new("web", "attach-offline"), cx);
        }
        self.attach.next_id += 1;
        let batch = self.attach.next_id;
        let key: Key = (c, thread);
        let mut any = false;
        for s in self.attach.staged.iter_mut() {
            if s.key == key && s.state == StagedState::Ready && s.upload.is_some() {
                s.batch = Some(batch);
                any = true;
            }
        }
        if !any {
            return;
        }
        self.attach.batches.insert(
            batch,
            Batch {
                text,
                client_id: client_id(),
                abort: None,
            },
        );
        self.start_batch(batch, cx);
    }

    pub(super) fn retry_staged_file(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(batch) = self
            .attach
            .staged
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.batch)
        else {
            return;
        };
        if !self.attach_can_upload() {
            if self.can_attach() {
                self.attach_notice(LocalizedText::new("web", "attach-offline"), cx);
            }
            return;
        }
        self.start_batch(batch, cx);
    }

    fn start_batch(&mut self, batch: u64, cx: &mut Context<Self>) {
        let mut key = None;
        let mut uploads = Vec::new();
        for s in self
            .attach
            .staged
            .iter_mut()
            .filter(|s| s.batch == Some(batch))
        {
            if matches!(s.state, StagedState::Uploading(_)) {
                // A send of it is going out already.
                return;
            }
            s.state = StagedState::Uploading(None);
            key = Some(s.key.clone());
            uploads.extend(s.upload.clone());
        }
        let Some((conv, thread)) = key else {
            self.attach.batches.remove(&batch);
            return;
        };
        let Some(b) = self.attach.batches.get_mut(&batch) else {
            return;
        };
        let (text, id) = (b.text.clone(), b.client_id.clone());
        let p = self.provider.clone();
        let (fut, abort) =
            abortable(async move { p.upload(&conv, thread, uploads, text.as_deref(), id).await });
        b.abort = Some(abort);
        cx.spawn(async move |this, cx| {
            // Aborted: the abort already settled the chips.
            if let Ok(r) = fut.await {
                this.update(cx, |s, cx| s.upload_finished(batch, r, cx))
                    .ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn upload_finished(
        &mut self,
        batch: u64,
        r: Result<domain::Message, domain::ProviderError>,
        cx: &mut Context<Self>,
    ) {
        if self.closed || !self.attach.batches.contains_key(&batch) {
            return;
        }
        match r {
            Ok(m) => {
                self.attach.batches.remove(&batch);
                // The bytes go with the chips.
                self.attach.drop_where(|s| s.batch == Some(batch));
                self.apply(Input::Provider(ProviderEvent::MessagePosted(m)), cx);
            }
            Err(e) => {
                log::warn!("upload failed: {e}");
                // Nobody is looking at the draft any more: its chips went with
                // the conversation, so the notice says what did not go out.
                let shown = self
                    .attach
                    .staged
                    .iter()
                    .find(|s| s.batch == Some(batch))
                    .is_none_or(|s| self.key_is_live(&s.key));
                if !shown {
                    self.attach.batches.remove(&batch);
                    self.attach.drop_where(|s| s.batch == Some(batch));
                    self.attach_notice(LocalizedText::new("web", "attach-lost"), cx);
                    return;
                }
                if let Some(b) = self.attach.batches.get_mut(&batch) {
                    b.abort = None;
                }
                let why: gpui::SharedString = i18n::gpui::localizer(cx)
                    .text(&LocalizedText::new("web", "attach-failed"))
                    .into_owned()
                    .into();
                for s in self
                    .attach
                    .staged
                    .iter_mut()
                    .filter(|s| s.batch == Some(batch))
                {
                    s.state = StagedState::Failed(why.clone());
                }
            }
        }
        cx.notify();
    }

    /// Drops what is staged for every conversation but `keep`: leaving a
    /// conversation does not carry its files along. A send already going out
    /// is left to end.
    pub(super) fn drop_staged_except(&mut self, keep: Option<&ConversationId>) {
        let live = self.attach.going_out();
        self.attach
            .drop_where(|s| Some(&s.key.0) != keep && !s.batch.is_some_and(|b| live.contains(&b)));
    }

    /// The thread `root` closed: the files staged on its reply go with it
    /// (its unsent text is kept in memory for the next time it opens; bytes
    /// are not kept). A send going out is left to end.
    pub(super) fn drop_staged_thread(&mut self, root: &MessageId) {
        let live = self.attach.going_out();
        let key: Key = (root.conversation.clone(), Some(root.ts.clone()));
        self.attach
            .drop_where(|s| s.key == key && !s.batch.is_some_and(|b| live.contains(&b)));
    }

    /// Sign-out or an ended session: nothing stays, and the page's file input
    /// goes with it.
    pub(super) fn drop_all_staged(&mut self) {
        self.attach.drop_where(|_| true);
        self.attach.batches.clear();
        self.attach.notice = None;
        self.attach.chooser.release();
    }
}

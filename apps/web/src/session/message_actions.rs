//! Editing, deleting and reacting: the reducer asks, the provider answers.
//! The same arms the desktop session has: a failed edit or delete tells the
//! person and changes nothing (the message was never touched locally); a
//! failed reaction is put back by the reducer.

use super::*;

impl WebSession {
    /// Asks the reducer to edit `id`; nothing happens where the provider
    /// cannot edit.
    pub(super) fn edit_message(&mut self, id: MessageId, text: String, cx: &mut Context<Self>) {
        if self.caps.edit {
            self.apply(
                Input::Edit {
                    id,
                    text: Arc::from(text),
                },
                cx,
            );
        }
    }

    /// Asks the reducer to delete `id` (the confirmation is the window's).
    pub(super) fn delete_message(&mut self, id: MessageId, cx: &mut Context<Self>) {
        if self.caps.delete {
            self.apply(Input::Delete(id), cx);
        }
    }

    /// Asks the reducer to delete the uploaded file `file` (the confirmation
    /// is the window's).
    pub(super) fn delete_file(&mut self, file: domain::FileId, cx: &mut Context<Self>) {
        if self.caps.delete_files {
            self.apply(Input::DeleteFile(file), cx);
        }
    }

    /// Adds or removes the user's reaction (optimistic).
    pub(super) fn react_message(
        &mut self,
        id: MessageId,
        emoji: EmojiRef,
        add: bool,
        cx: &mut Context<Self>,
    ) {
        if add {
            self.use_emoji(emoji.clone(), cx);
        }
        self.apply(Input::React { id, emoji, add }, cx);
    }

    /// Runs the provider round trip of an edit, delete or reaction.
    pub(super) fn run_message_effect(&mut self, e: domain::Effect, cx: &mut Context<Self>) {
        use domain::Effect;
        let p = self.provider.clone();
        match e {
            Effect::CallEdit { id, text } => {
                cx.spawn(async move |this, cx| {
                    if let Err(e) = p.edit(&id, &text).await {
                        log::warn!("message edit failed: {e}");
                        this.update(cx, |s, cx| {
                            s.notice(i18n::LocalizedText::new("web", "message-edit-failed"), cx)
                        })
                        .ok();
                    }
                })
                .detach();
            }
            Effect::CallDelete { id } => {
                cx.spawn(async move |this, cx| {
                    if let Err(e) = p.delete(&id).await {
                        log::warn!("message delete failed: {e}");
                        this.update(cx, |s, cx| {
                            s.notice(i18n::LocalizedText::new("web", "message-delete-failed"), cx)
                        })
                        .ok();
                    }
                })
                .detach();
            }
            Effect::CallDeleteFile { file } => {
                cx.spawn(async move |this, cx| {
                    let r = p.delete_file(&file).await;
                    this.update(cx, |s, cx| match r {
                        // The file shows as deleted the way a live deletion does.
                        Ok(()) => s.apply(
                            Input::Provider(domain::ProviderEvent::FileDeleted(file)),
                            cx,
                        ),
                        Err(e) => {
                            log::warn!("file delete failed: {e}");
                            s.notice(i18n::LocalizedText::new("web", "file-delete-failed"), cx)
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Effect::CallReact { id, emoji, add } => {
                cx.spawn(async move |this, cx| {
                    let r = p.react(&id, &emoji, add).await;
                    this.update(cx, |s, cx| {
                        s.apply(
                            Input::ReactFinished {
                                id,
                                emoji,
                                add,
                                result: r,
                            },
                            cx,
                        )
                    })
                    .ok();
                })
                .detach();
            }
            _ => {}
        }
    }

    /// Tells the person something went wrong, in a toast.
    pub(super) fn notice(&self, id: i18n::LocalizedText, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let text = l.text(&id).into_owned();
        components::Toasts::push(
            cx,
            components::Toast::new(components::ToastKind::Error, text),
        );
    }
}

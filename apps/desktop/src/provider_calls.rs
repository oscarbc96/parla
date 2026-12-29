//! Executes the generic `Effect::Call` and `Effect::Load` on the provider and
//! feeds the answer back as `Input::CallFinished` / `Input::Loaded`.

use domain::{
    AdminCall, CallOutput, Input, Load, Loaded, ProviderCall, ProviderError, SavedChange,
};
use gpui::Context;

use crate::call_manager::CallManagerHandle;
use crate::session::WorkspaceSession;

impl WorkspaceSession {
    pub(crate) fn run_call(&mut self, call: ProviderCall, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        let c = call.clone();
        self.run(
            cx,
            async move { effects::call(&*p, c).await },
            move |s, result, cx| {
                s.feed_back(Input::CallFinished { call, result }, cx);
            },
        );
    }

    pub(crate) fn run_load(&mut self, load: Load, cx: &mut Context<Self>) {
        let p = self.provider.clone();
        let l = load.clone();
        self.run(
            cx,
            async move { effects::load(&*p, l).await },
            move |s, result: Result<Loaded, ProviderError>, cx| {
                s.feed_back(Input::Loaded(result.map_err(|e| (load, e))), cx);
            },
        );
    }

    /// "Bob: not allowed; Cleo: ..." for the people an invite could not add.
    fn invite_failures(&self, r: &domain::InviteReport, cx: &Context<Self>) -> String {
        let l = i18n::gpui::localizer(cx);
        r.failed
            .iter()
            .map(|(u, e)| {
                let who = components::user_name(self.state.members.get(u), &l);
                let why = l.text(&crate::error_text::provider_error(e));
                t!(
                    l,
                    "shell-invite-person-failed",
                    person = who,
                    reason = why.into_owned()
                )
                .into_owned()
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn feed_back(&mut self, input: Input, cx: &mut Context<Self>) {
        #[cfg(feature = "fixture")]
        {
            self.last_feedback = Some(input.clone());
        }
        // A save, reminder or schedule the provider refused: its success mark
        // was early, so it goes.
        if let Input::CallFinished {
            call,
            result: Err(e),
        } = &input
        {
            use components::copy_feedback::{clear, remind_key, save_key, schedule_key};
            let mark = match call {
                ProviderCall::SetSaved { id, saved: true } => Some(save_key(id)),
                ProviderCall::RemindMessage { message, .. } => Some(remind_key(message)),
                // Unsupported is no failure: the message is scheduled here.
                ProviderCall::Schedule { conversation, .. } if *e != ProviderError::Unsupported => {
                    Some(schedule_key(conversation))
                }
                _ => None,
            };
            if let Some(mark) = mark {
                clear(&mark, cx);
            }
        }
        // A refused save or reminder write is rolled back, so say why. A
        // local reminder never gets here, and neither does a migration.
        if let Input::CallFinished {
            call,
            result: Err(e),
        } = &input
            && let Some(key) = match call {
                ProviderCall::SetSaved { saved: true, .. } => Some("shell-save-failed"),
                ProviderCall::SetSaved { saved: false, .. } => Some("shell-unsave-failed"),
                ProviderCall::UpdateSaved { change, .. } => Some(saved_change_failed(change)),
                ProviderCall::RemindMessage { .. } => Some("shell-remind-message-failed"),
                ProviderCall::AddReminder { .. } => Some("shell-reminder-add-failed"),
                ProviderCall::CompleteReminder(_) => Some("shell-reminder-complete-failed"),
                ProviderCall::DeleteReminder(_) => Some("shell-reminder-delete-failed"),
                ProviderCall::SnoozeReminder { .. } => Some("shell-reminder-snooze-failed"),
                _ => None,
            }
        {
            let l = i18n::gpui::localizer(cx);
            let why = l.text(&crate::error_text::provider_error(e)).into_owned();
            let said = match key {
                "shell-save-failed" => t!(l, "shell-save-failed", reason = why),
                "shell-unsave-failed" => t!(l, "shell-unsave-failed", reason = why),
                "shell-saved-done-failed" => t!(l, "shell-saved-done-failed", reason = why),
                "shell-saved-reopen-failed" => t!(l, "shell-saved-reopen-failed", reason = why),
                "shell-saved-archive-failed" => t!(l, "shell-saved-archive-failed", reason = why),
                "shell-saved-unarchive-failed" => {
                    t!(l, "shell-saved-unarchive-failed", reason = why)
                }
                "shell-saved-due-failed" => t!(l, "shell-saved-due-failed", reason = why),
                "shell-saved-due-clear-failed" => {
                    t!(l, "shell-saved-due-clear-failed", reason = why)
                }
                "shell-remind-message-failed" => {
                    t!(l, "shell-remind-message-failed", reason = why)
                }
                "shell-reminder-add-failed" => t!(l, "shell-reminder-add-failed", reason = why),
                "shell-reminder-complete-failed" => {
                    t!(l, "shell-reminder-complete-failed", reason = why)
                }
                "shell-reminder-delete-failed" => {
                    t!(l, "shell-reminder-delete-failed", reason = why)
                }
                _ => t!(l, "shell-reminder-snooze-failed", reason = why),
            }
            .into_owned();
            components::Toasts::push(
                cx,
                components::Toast::new(components::ToastKind::Error, said),
            );
        }
        // The direct message the person asked for exists now: go to it.
        let opened = match &input {
            Input::CallFinished {
                call: ProviderCall::OpenDirect(u),
                result,
            } => Some((
                u.clone(),
                match result {
                    Ok(CallOutput::Conversation(c)) => Ok(c.id.clone()),
                    Ok(_) => Err(crate::error_text::provider_error(
                        &ProviderError::Unsupported,
                    )),
                    Err(e) => Err(crate::error_text::provider_error(e)),
                },
            )),
            _ => None,
        };
        // The group conversation the person asked for exists now: go to it.
        let group = match &input {
            Input::CallFinished {
                call: ProviderCall::OpenGroup(_),
                result,
            } => Some(match result {
                Ok(CallOutput::Conversation(c)) => Ok(c.id.clone()),
                Ok(_) => Err(crate::error_text::provider_error(
                    &ProviderError::Unsupported,
                )),
                Err(e) => Err(crate::error_text::provider_error(e)),
            }),
            _ => None,
        };
        // A channel admin answer: the host closes or updates its dialog.
        // A me-message or forward the provider refused: nothing comes, so say why.
        if let Input::CallFinished {
            call: ProviderCall::SendMe { .. } | ProviderCall::Forward { .. },
            result: Err(e),
        } = &input
        {
            let l = i18n::gpui::localizer(cx);
            let why = l.text(&crate::error_text::provider_error(e)).into_owned();
            components::Toasts::push(
                cx,
                components::Toast::new(
                    components::ToastKind::Error,
                    t!(l, "shell-admin-failed", reason = why).into_owned(),
                ),
            );
        }
        // People the live call could not ring: say who and why. A failed call
        // as a whole says why too.
        if let Input::CallFinished {
            call: ProviderCall::InviteToLiveCall { conversation, .. },
            result,
        } = &input
        {
            // Who this client rang: only they are listed as pending and only their
            // declines are announced.
            if let Ok(CallOutput::Invite(r)) = result
                && let Some(m) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone())
            {
                let key = calls::CallKey {
                    workspace: self.provider.workspace().clone(),
                    conversation: conversation.clone(),
                };
                m.update(cx, |m, cx| m.note_rung(key, &r.added, cx));
            }
            let why = match result {
                Ok(CallOutput::Invite(r)) if !r.failed.is_empty() => {
                    Some(self.invite_failures(r, cx))
                }
                Ok(_) => None,
                Err(e) => Some(
                    i18n::gpui::localizer(cx)
                        .text(&crate::error_text::provider_error(e))
                        .into_owned(),
                ),
            };
            if let Some(why) = why {
                let l = i18n::gpui::localizer(cx);
                components::Toasts::push(
                    cx,
                    components::Toast::new(
                        components::ToastKind::Error,
                        t!(l, "shell-admin-failed", reason = why).into_owned(),
                    ),
                );
            }
        }
        let admin = match &input {
            Input::CallFinished {
                call: ProviderCall::Admin(a),
                result,
            } => Some((
                a.clone(),
                match result {
                    Ok(CallOutput::Conversation(c)) => Ok(Some(c.id.clone())),
                    // Some people could not be added: say who and why.
                    Ok(CallOutput::Invite(r)) if !r.failed.is_empty() => {
                        Err(self.invite_failures(r, cx))
                    }
                    Ok(_) => Ok(None),
                    Err(e) => Err(i18n::gpui::localizer(cx)
                        .text(&crate::error_text::provider_error(e))
                        .into_owned()),
                },
            )),
            _ => None,
        };
        if let Some((AdminCall::Join(c), _)) = &admin {
            self.join_finished(c);
        }
        self.apply(input, cx);
        if let Some((call, result)) = admin {
            match (&call, &result) {
                // The new or joined channel is where the person goes next.
                (_, Ok(Some(id))) => self.open(id.clone(), cx),
                // Left or archived: nothing staged for it can be sent any more.
                (AdminCall::Leave(c) | AdminCall::Archive(c), Ok(None)) => {
                    self.prune_conversation(c, cx);
                }
                _ => {}
            }
            cx.emit(crate::session::SessionEvent::AdminFinished {
                call,
                result: result.map(|_| ()),
            });
        }
        match group {
            Some(Ok(id)) => {
                self.open(id.clone(), cx);
                cx.emit(crate::session::SessionEvent::GroupOpened(id));
            }
            Some(Err(why)) => {
                let why = i18n::gpui::localizer(cx).text(&why).into_owned();
                cx.emit(crate::session::SessionEvent::GroupFailed(why));
            }
            None => {}
        }
        match opened {
            Some((u, Ok(id))) => {
                self.open(id.clone(), cx);
                // A `/msg` that waited for this direct message goes out now.
                if let Some(text) = self.pending_msg.remove(&u) {
                    self.send(id, text, cx);
                }
                cx.emit(crate::session::SessionEvent::DirectOpened(u));
            }
            Some((u, Err(why))) => {
                let why = i18n::gpui::localizer(cx).text(&why).into_owned();
                // A `/msg` text is dropped with the error, not kept.
                if self.pending_msg.remove(&u).is_some() {
                    let l = i18n::gpui::localizer(cx);
                    let person = components::user_name(self.state.members.get(&u), &l);
                    components::Toasts::push(
                        cx,
                        components::Toast::new(
                            components::ToastKind::Error,
                            t!(l, "shell-dm-failed", person = person, reason = why.clone())
                                .into_owned(),
                        ),
                    );
                }
                cx.emit(crate::session::SessionEvent::DirectFailed(u, why));
            }
            None => {}
        }
    }
}

/// The notice for a refused edit of a saved item: the view sends one field at
/// a time.
fn saved_change_failed(change: &SavedChange) -> &'static str {
    match (change.done, change.archived, change.due) {
        (Some(true), ..) => "shell-saved-done-failed",
        (Some(false), ..) => "shell-saved-reopen-failed",
        (None, Some(true), _) => "shell-saved-archive-failed",
        (None, Some(false), _) => "shell-saved-unarchive-failed",
        (None, None, Some(None)) => "shell-saved-due-clear-failed",
        (None, None, _) => "shell-saved-due-failed",
    }
}

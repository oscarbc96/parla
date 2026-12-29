//! Runs the round-trip effects of a session and says how each settled.

use std::sync::Arc;

use domain::{ChatProvider, Effect, Input, ProviderError, ProviderEvent};
use futures::future::{BoxFuture, FutureExt};
use settings::WorkspaceKey;
use store::Store;

use crate::{calls, messages, window};

/// How a round-trip effect ended.
#[derive(Debug)]
pub enum Settled {
    /// Feed this to the reducer.
    Input(Input),
    /// Feed these to the reducer, in order (a hole fill, then the release of
    /// the load-more that waited on it).
    Inputs(Vec<Input>),
    /// The round trip failed and the reducer wants to hear it: feed `input`
    /// (`Input::HistoryFailed`, `Input::NewerFailed`, `Input::UserGroupsFailed`).
    /// `error` is the
    /// provider's, for the host to log; `None` means out of reach (the
    /// provider answered, but with nothing that serves), which for
    /// `FetchNewer` also lets the host jump to the latest messages when the
    /// window is stuck behind it.
    InputFailed {
        input: Input,
        error: Option<ProviderError>,
    },
    /// A write with no answer that went through.
    Done,
    /// The round trip failed and the reducer needs no answer; the host logs
    /// or tells the person. `error` is `None` when the target was out of
    /// reach (the provider answered, but with nothing that serves).
    Failed {
        effect: Effect,
        error: Option<ProviderError>,
    },
}

/// What a host needs to run the provider round trips of one workspace.
pub struct Runner {
    pub provider: Arc<dyn ChatProvider>,
    pub store: Arc<dyn Store>,
    pub workspace: WorkspaceKey,
    /// Messages per history page.
    pub history_page: u32,
}

impl Runner {
    /// Starts `e` when it is a pure provider round trip (history, older
    /// pages, hole fills, sends, reactions and the like). `FetchOlder` reads the
    /// store first; across a recorded hole it settles as `Settled::Inputs`
    /// (the filled page, then `OlderFailed` to let load more ask again), the
    /// order the web host uses. `Err(e)` hands any
    /// other effect back, unchanged: the host runs it. That is `Persist`,
    /// `Outbox`, `ConfirmGone` (it reads the store and the host's drafts),
    /// `MarkRead` (the host coalesces it), `Reload`, `SendLocal` (the host
    /// stages the files and settles the schedule), `AskLate`, `RetryOutbox`,
    /// `WakeAt`, `TypingWakeAt` and `SendTyping` (timers and fire-and-forget),
    /// `MaybeNotify`, `NotifyHeld`, `ReminderDue`, `StartRing`, `StopRing`, `OpenLiveCall`,
    /// `StartLiveCall` and `Changed` (the shell's own state).
    // The effect comes back as it went in, unboxed: hosts match on it.
    #[allow(clippy::result_large_err)]
    pub fn start(&self, e: Effect) -> Result<BoxFuture<'static, Settled>, Effect> {
        let p = self.provider.clone();
        let page = self.history_page;
        Ok(match e {
            Effect::Call(c) => async move {
                let result = calls::call(&*p, c.clone()).await;
                Settled::Input(Input::CallFinished { call: c, result })
            }
            .boxed(),
            Effect::Load(l) => async move {
                let result = calls::load(&*p, l.clone()).await;
                Settled::Input(Input::Loaded(result.map_err(|e| (l, e))))
            }
            .boxed(),
            Effect::FetchHistory {
                conversation,
                before,
            } => async move {
                let first = before.is_none();
                match messages::history(&*p, &conversation, before.clone(), page).await {
                    // A page below a row is an older one, never the newest.
                    Ok(page) => Settled::Input(match before {
                        Some(before) => Input::OlderLoaded {
                            conversation,
                            before,
                            page,
                        },
                        None => Input::HistoryLoaded { conversation, page },
                    }),
                    // A failed first page shows the timeline's retry state.
                    Err(e) if first => Settled::InputFailed {
                        input: Input::HistoryFailed(conversation),
                        error: Some(e),
                    },
                    Err(e) => failed(
                        Effect::FetchHistory {
                            conversation,
                            before,
                        },
                        e,
                    ),
                }
            }
            .boxed(),
            Effect::FetchBetween {
                conversation,
                after,
                before,
            } => async move {
                match messages::between(&*p, &conversation, after.clone(), before.clone()).await {
                    Ok(page) => Settled::Input(Input::GapPageLoaded {
                        conversation,
                        after,
                        before,
                        page,
                    }),
                    Err(e) => failed(
                        Effect::FetchBetween {
                            conversation,
                            after,
                            before,
                        },
                        e,
                    ),
                }
            }
            .boxed(),
            Effect::FetchOlder {
                conversation,
                before,
            } => {
                let (st, ws) = (self.store.clone(), self.workspace.clone());
                async move {
                    let older_failed = |c: &domain::ConversationId| Input::OlderFailed {
                        conversation: c.clone(),
                    };
                    match window::older(&*st, &ws, &conversation, &before, page as usize).await {
                        window::Older::Store(messages) => Settled::Input(Input::OlderLoaded {
                            conversation,
                            before,
                            page: domain::HistoryPage {
                                messages,
                                has_more: true,
                                thread_read: None,
                            },
                        }),
                        window::Older::Remote {
                            after: None,
                            before,
                        } => {
                            match messages::history(&*p, &conversation, Some(before.clone()), page)
                                .await
                            {
                                Ok(hp) => Settled::Input(Input::OlderLoaded {
                                    conversation,
                                    before,
                                    page: hp,
                                }),
                                Err(e) => Settled::InputFailed {
                                    input: older_failed(&conversation),
                                    error: Some(e),
                                },
                            }
                        }
                        window::Older::Remote { after, before } => {
                            match messages::between(
                                &*p,
                                &conversation,
                                after.clone(),
                                before.clone(),
                            )
                            .await
                            {
                                // Load more waits on the fill, then goes again.
                                Ok(hp) => Settled::Inputs(vec![
                                    Input::GapPageLoaded {
                                        conversation: conversation.clone(),
                                        after,
                                        before,
                                        page: hp,
                                    },
                                    older_failed(&conversation),
                                ]),
                                Err(e) => Settled::InputFailed {
                                    input: older_failed(&conversation),
                                    error: Some(e),
                                },
                            }
                        }
                    }
                }
                .boxed()
            }
            Effect::CallSend {
                conversation,
                text,
                id,
            } => async move {
                let result = messages::send(&*p, &conversation, &text, id.clone()).await;
                Settled::Input(Input::SendFinished {
                    conversation,
                    id,
                    result,
                })
            }
            .boxed(),
            Effect::CallReply {
                root,
                text,
                broadcast,
                id,
            } => async move {
                let result = messages::reply(&*p, &root, &text, broadcast, id.clone()).await;
                Settled::Input(Input::SendFinished {
                    conversation: root.conversation,
                    id,
                    result,
                })
            }
            .boxed(),
            Effect::FetchReplies { root, after } => async move {
                match messages::replies(&*p, &root, after.clone(), page).await {
                    Ok(page) => Settled::Input(Input::RepliesLoaded { root, page }),
                    Err(e) => failed(Effect::FetchReplies { root, after }, e),
                }
            }
            .boxed(),
            Effect::CallReact { id, emoji, add } => async move {
                let result = messages::react(&*p, &id, &emoji, add).await;
                Settled::Input(Input::ReactFinished {
                    id,
                    emoji,
                    add,
                    result,
                })
            }
            .boxed(),
            Effect::CallEdit { id, text } => async move {
                match messages::edit(&*p, &id, &text).await {
                    Ok(()) => Settled::Done,
                    Err(e) => failed(Effect::CallEdit { id, text }, e),
                }
            }
            .boxed(),
            Effect::CallDelete { id } => async move {
                match messages::delete(&*p, &id).await {
                    Ok(()) => Settled::Done,
                    Err(e) => failed(Effect::CallDelete { id }, e),
                }
            }
            .boxed(),
            Effect::CallDeleteFile { file } => async move {
                match messages::delete_file(&*p, &file).await {
                    // The file shows as deleted as for a live deletion.
                    Ok(()) => Settled::Input(Input::Provider(ProviderEvent::FileDeleted(file))),
                    Err(e) => failed(Effect::CallDeleteFile { file }, e),
                }
            }
            .boxed(),
            Effect::MarkThreadRead { root, ts } => async move {
                match messages::mark_thread_read(&*p, &root, &ts).await {
                    Ok(()) => Settled::Done,
                    Err(e) => failed(Effect::MarkThreadRead { root, ts }, e),
                }
            }
            .boxed(),
            Effect::FetchCustomEmoji => async move {
                match messages::custom_emoji(&*p).await {
                    Ok(all) => Settled::Input(Input::CustomEmojiLoaded(all)),
                    Err(e) => failed(Effect::FetchCustomEmoji, e),
                }
            }
            .boxed(),
            Effect::FetchAppCommands => async move {
                match messages::app_commands(&*p).await {
                    Ok(all) => Settled::Input(Input::AppCommandsLoaded(all)),
                    Err(e) => failed(Effect::FetchAppCommands, e),
                }
            }
            .boxed(),
            Effect::FetchUserGroups => async move {
                match messages::user_groups(&*p).await {
                    Ok(all) => Settled::Input(Input::UserGroupsLoaded(all)),
                    Err(e) => Settled::InputFailed {
                        input: Input::UserGroupsFailed,
                        error: Some(e),
                    },
                }
            }
            .boxed(),
            Effect::FetchUserGroupMembers(id) => async move {
                match messages::user_group_members(&*p, &id).await {
                    Ok(members) => Settled::Input(Input::UserGroupMembersLoaded { id, members }),
                    // The slot says it could not load; nothing to retry.
                    Err(_) => Settled::Input(Input::UserGroupMembersFailed(id)),
                }
            }
            .boxed(),
            Effect::FetchAround { target } => {
                let (st, ws) = (self.store.clone(), self.workspace.clone());
                async move {
                    match window::around(&*p, &*st, &ws, &target, page).await {
                        Ok(page) => Settled::Input(Input::AroundLoaded { target, page }),
                        Err(e) => failed(Effect::FetchAround { target }, e),
                    }
                }
                .boxed()
            }
            Effect::FetchNewer {
                conversation,
                after,
            } => {
                let (st, ws) = (self.store.clone(), self.workspace.clone());
                async move {
                    match window::newer(&*p, &*st, &ws, &conversation, &after, page).await {
                        Ok(Some(page)) => Settled::Input(Input::NewerLoaded {
                            conversation,
                            after,
                            page,
                        }),
                        // Out of reach: the reducer clears its in-flight mark
                        // and the host may jump to the latest messages.
                        Ok(None) => Settled::InputFailed {
                            input: Input::NewerFailed {
                                conversation,
                                after,
                            },
                            error: None,
                        },
                        Err(e) => Settled::InputFailed {
                            input: Input::NewerFailed {
                                conversation,
                                after,
                            },
                            error: Some(e),
                        },
                    }
                }
                .boxed()
            }
            other => return Err(other),
        })
    }
}

fn failed(effect: Effect, error: ProviderError) -> Settled {
    Settled::Failed {
        effect,
        error: Some(error),
    }
}

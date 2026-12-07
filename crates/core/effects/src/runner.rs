//! Runs the round-trip effects of a session and says how each settled.

use std::sync::Arc;

use domain::{ChatProvider, Effect, Input, ProviderError};
use futures::future::{BoxFuture, FutureExt};
use settings::WorkspaceKey;
use store::Store;

use crate::{calls, messages, window};

/// How a round-trip effect ended.
#[derive(Debug)]
pub enum Settled {
    /// Feed this to the reducer.
    Input(Input),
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
    /// Starts `e` when it is a pure provider round trip. `Err(e)` hands any
    /// other effect back: the host runs it (timers, persistence, notices, and
    /// the read marker, whose coalescing is the host's).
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
                    Ok(page) => Settled::Input(Input::HistoryLoaded { conversation, page }),
                    // A failed first page shows the timeline's retry state.
                    Err(_) if first => Settled::Input(Input::HistoryFailed(conversation)),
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
            Effect::FetchUserGroups => async move {
                match messages::user_groups(&*p).await {
                    Ok(all) => Settled::Input(Input::UserGroupsLoaded(all)),
                    Err(e) => failed(Effect::FetchUserGroups, e),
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
                        Ok(None) => Settled::Failed {
                            effect: Effect::FetchNewer {
                                conversation,
                                after,
                            },
                            error: None,
                        },
                        Err(e) => failed(
                            Effect::FetchNewer {
                                conversation,
                                after,
                            },
                            e,
                        ),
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

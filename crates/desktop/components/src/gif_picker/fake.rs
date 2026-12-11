//! A scripted [`GifSource`] for tests and visual scenarios: answers load and
//! set-up calls from queues and records what it was asked. Enabled by the
//! `test-support` feature.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use gpui::{App, SharedString, Task};

use super::{GifError, GifItem, GifPage, GifSource, GifTab, GifTabState};

/// One call the fake served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FakeRequest {
    pub tab: SharedString,
    pub query: Option<String>,
    pub cursor: Option<SharedString>,
}

/// What the fake has been asked and will answer. Tests may edit it through
/// [`FakeGifSource::state`].
#[derive(Default)]
pub struct FakeState {
    pub tabs: Vec<GifTab>,
    pub requests: Vec<FakeRequest>,
    /// Answers to `load`, in order; an empty queue answers an empty page.
    pub answers: VecDeque<Result<GifPage, GifError>>,
    /// How long each queued answer waits on the executor clock before it
    /// arrives, in step with `answers`; `None` (or an empty queue) answers at
    /// once.
    pub delays: VecDeque<Option<Duration>>,
    /// Calls to `set_up`: `(tab, key)`.
    pub setups: Vec<(String, String)>,
    /// The answer to the next `set_up`; `Ok` when unset.
    pub setup_result: Option<Result<(), GifError>>,
    /// Calls to `install`: the tab of each.
    pub installs: Vec<String>,
    /// The answer to the next `install`; `Ok` when unset.
    pub install_result: Option<Result<(), GifError>>,
    /// Calls to `choose_folder`.
    pub folder_choices: usize,
    /// The answer to the next `choose_folder`; `Ok(false)` when unset.
    pub folder_result: Option<Result<bool, GifError>>,
    /// Calls to `closed`.
    pub closed: usize,
}

/// A [`GifSource`] the test drives. Cheap to clone: clones share the state.
#[derive(Clone, Default)]
pub struct FakeGifSource(Arc<Mutex<FakeState>>);

impl FakeGifSource {
    pub fn new(tabs: Vec<GifTab>) -> Self {
        Self(Arc::new(Mutex::new(FakeState {
            tabs,
            ..Default::default()
        })))
    }

    /// Queues the answer to the next `load`.
    pub fn with_answer(self, answer: Result<GifPage, GifError>) -> Self {
        let mut state = self.state();
        state.answers.push_back(answer);
        state.delays.push_back(None);
        drop(state);
        self
    }

    /// Queues the answer to the next `load`, arriving `delay` later on the
    /// executor clock: the load stays in flight until a test advances it (a
    /// loading frame for a scenario).
    pub fn with_delayed_answer(self, answer: Result<GifPage, GifError>, delay: Duration) -> Self {
        let mut state = self.state();
        state.answers.push_back(answer);
        state.delays.push_back(Some(delay));
        drop(state);
        self
    }

    /// Queues the answer to the next `set_up`.
    pub fn with_setup_result(self, result: Result<(), GifError>) -> Self {
        self.state().setup_result = Some(result);
        self
    }

    /// Queues the answer to the next `install`.
    pub fn with_install_result(self, result: Result<(), GifError>) -> Self {
        self.state().install_result = Some(result);
        self
    }

    /// Queues the answer to the next `choose_folder`.
    pub fn with_folder_result(self, result: Result<bool, GifError>) -> Self {
        self.state().folder_result = Some(result);
        self
    }

    /// The recorded state.
    pub fn state(&self) -> MutexGuard<'_, FakeState> {
        self.0.lock().expect("fake gif source state")
    }
}

impl GifSource for FakeGifSource {
    fn tabs(&self, _: &App) -> Vec<GifTab> {
        self.state().tabs.clone()
    }

    fn load(
        &self,
        tab: &str,
        query: Option<String>,
        cursor: Option<SharedString>,
        cx: &mut App,
    ) -> Task<Result<GifPage, GifError>> {
        let mut state = self.state();
        state.requests.push(FakeRequest {
            tab: tab.into(),
            query,
            cursor,
        });
        let answer = state.answers.pop_front().unwrap_or(Ok(GifPage::default()));
        match state.delays.pop_front().flatten() {
            None => Task::ready(answer),
            Some(delay) => {
                let executor = cx.background_executor().clone();
                cx.background_executor().spawn(async move {
                    executor.timer(delay).await;
                    answer
                })
            }
        }
    }

    fn set_up(&self, tab: &str, api_key: String, _: &mut App) -> Task<Result<(), GifError>> {
        let mut state = self.state();
        state.setups.push((tab.to_string(), api_key));
        let answer = state.setup_result.take().unwrap_or(Ok(()));
        if answer.is_ok()
            && let Some(t) = state.tabs.iter_mut().find(|t| t.id.as_ref() == tab)
        {
            t.state = GifTabState::Ready;
        }
        Task::ready(answer)
    }

    fn install(&self, tab: &str, _: &mut App) -> Task<Result<(), GifError>> {
        let mut state = self.state();
        state.installs.push(tab.to_string());
        let answer = state.install_result.take().unwrap_or(Ok(()));
        if answer.is_ok()
            && let Some(t) = state.tabs.iter_mut().find(|t| t.id.as_ref() == tab)
        {
            t.state = GifTabState::NeedsSetup;
        }
        Task::ready(answer)
    }

    fn choose_folder(&self, tab: &str, _: &mut App) -> Task<Result<bool, GifError>> {
        let mut state = self.state();
        state.folder_choices += 1;
        let answer = state.folder_result.take().unwrap_or(Ok(false));
        if answer == Ok(true)
            && let Some(t) = state.tabs.iter_mut().find(|t| t.id.as_ref() == tab)
        {
            t.state = GifTabState::Ready;
        }
        Task::ready(answer)
    }

    fn closed(&self, _: &mut App) {
        self.state().closed += 1;
    }
}

/// A tab that can search, with a host and a key page.
pub fn ready_tab(id: &str, title: &str) -> GifTab {
    GifTab {
        id: id.into(),
        title: title.into(),
        description: format!("Search and share GIFs from {title}.").into(),
        state: GifTabState::Ready,
        hosts: vec![format!("{id}.example.test").into()],
        key_url: Some(format!("https://{id}.example.test/keys").into()),
    }
}

/// A tab whose provider is not set up yet.
pub fn setup_tab(id: &str, title: &str) -> GifTab {
    GifTab {
        state: GifTabState::NeedsSetup,
        ..ready_tab(id, title)
    }
}

/// A tab whose plugin is not installed yet.
pub fn not_installed_tab(id: &str, title: &str) -> GifTab {
    GifTab {
        state: GifTabState::NotInstalled,
        ..ready_tab(id, title)
    }
}

/// A tab whose plugin this build carries no package for.
pub fn unavailable_tab(id: &str, title: &str) -> GifTab {
    GifTab {
        state: GifTabState::Unavailable,
        ..ready_tab(id, title)
    }
}

/// A result item; its pictures live on the example host the stage serves.
pub fn item(id: &str, title: &str, width: u32, height: u32) -> GifItem {
    GifItem {
        id: id.into(),
        preview_url: format!("https://gifs.example.test/{id}.png").into(),
        full_url: format!("https://gifs.example.test/{id}.gif").into(),
        width,
        height,
        bytes: 0,
        title: title.into(),
        attribution: None,
        local: None,
    }
}

/// My GIFs with a folder: it lists the folder's files.
pub fn my_gifs_tab(title: &str) -> GifTab {
    GifTab {
        id: super::folder::MY_GIFS.into(),
        title: title.into(),
        description: SharedString::default(),
        state: GifTabState::Ready,
        hosts: Vec::new(),
        key_url: None,
    }
}

/// My GIFs before a folder is chosen.
pub fn folder_tab(title: &str) -> GifTab {
    GifTab {
        state: GifTabState::NeedsFolder,
        ..my_gifs_tab(title)
    }
}

/// The item of the GIF file at `path` (not read).
pub fn local_item(path: &std::path::Path) -> GifItem {
    super::folder::local_item_at(path)
}

/// `items` in a page whose next cursor is `next`.
pub fn page(items: Vec<GifItem>, next: Option<&str>) -> GifPage {
    GifPage {
        items,
        next: next.map(SharedString::from),
    }
}

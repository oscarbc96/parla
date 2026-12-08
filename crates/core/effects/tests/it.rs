//! One integration binary: every test file is a `mod` here.

mod cache;
mod catch_up;
mod runner;
mod window;
mod writer;

mod support {
    use std::sync::Arc;

    use domain::test_support::{FakeProvider, uid};
    use domain::{Capabilities, Effect, Message};
    use effects::{Runner, Settled};
    use futures::executor::block_on;
    use settings::WorkspaceKey;
    use store::MemoryStore;

    pub struct Rig {
        pub fake: Arc<FakeProvider>,
        pub store: Arc<MemoryStore>,
        pub runner: Runner,
    }

    pub fn rig(history_page: u32) -> Rig {
        rig_with(history_page, Capabilities::default())
    }

    pub fn rig_with(history_page: u32, caps: Capabilities) -> Rig {
        let fake = Arc::new(FakeProvider::new("w", uid("u1")).with_capabilities(caps));
        let store = Arc::new(MemoryStore::default());
        let runner = Runner {
            provider: fake.clone(),
            store: store.clone(),
            workspace: WorkspaceKey::new("fake", "w"),
            history_page,
        };
        Rig {
            fake,
            store,
            runner,
        }
    }

    impl Rig {
        /// Runs `e` to the end; panics when it is not a round trip.
        pub fn run(&self, e: Effect) -> Settled {
            match self.runner.start(e) {
                Ok(fut) => block_on(fut),
                Err(e) => panic!("not a round trip: {e:?}"),
            }
        }
    }

    pub fn texts(ms: &[Message]) -> Vec<&str> {
        ms.iter().map(|m| &*m.text).collect()
    }
}

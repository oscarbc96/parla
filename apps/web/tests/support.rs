//! Shared test helpers: a sign-in flow over memory, and a provider starter.

use std::sync::Arc;
use std::time::Duration;

use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{ChatProvider, ProviderError, ProviderEvent};
use futures::future::BoxFuture;
use native_web::sign_in::Navigator;
use native_web::{MemoryKeyValue, WebAccount, WebAccounts};
use parla_web::Starter;
use settings::WorkspaceKey;

pub struct NoNav;
impl Navigator for NoNav {
    fn go(&self, _: &str) {}
}

/// Nothing runs: the tests that use it never reach the network.
pub struct NoRuntime;
impl native::Runtime for NoRuntime {
    fn spawn(&self, _: BoxFuture<'static, ()>) {}
    fn sleep(&self, _: Duration) -> BoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

pub fn flow(kv: Arc<MemoryKeyValue>) -> native_web::WebSignIn {
    native_web::WebSignIn::new(
        "https://chat.example.com/app/callback/",
        kv,
        Arc::new(NoNav),
        Arc::new(NoRuntime),
    )
}

pub fn keep_account(kv: &Arc<MemoryKeyValue>) {
    WebAccounts::new(kv.clone())
        .upsert(WebAccount {
            workspace: "w1".into(),
            name: "Acme".into(),
            address: "https://chat.example.com".into(),
            user_id: "u1".into(),
            revocation_endpoint: None,
            client_id: None,
        })
        .unwrap();
}

pub fn fake() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    p.push_event(ProviderEvent::Connected { reconnect: false });
    Arc::new(p)
}

pub fn starter(result: Result<Arc<FakeProvider>, ProviderError>) -> Starter {
    let result = std::cell::RefCell::new(Some(result));
    std::rc::Rc::new(move |_: WorkspaceKey, _: &mut gpui::App| {
        let r = result.borrow_mut().take().expect("started twice");
        gpui::Task::ready(r.map(|p| p as Arc<dyn ChatProvider>))
    })
}

//! The sign-in the web shell offers to the shared sign-in screen. The provider
//! wiring (the redirect sign-in of `native_web`) arrives with the next change;
//! until then signing in says so instead of pretending.

use std::rc::Rc;

use components::sign_in::{
    SignIn, SignInError, SignInField, SignInOption, SignInResult, SignInText,
};
use components::workspace_picker::RefreshStep;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, Task, Window};
use i18n::LocalizedText;
use settings::WorkspaceKey;

use crate::address::{AddressError, normalise_server_address};
use crate::config::{BootConfig, Mode};

pub const OPTION_REDIRECT: &str = "redirect";
pub const OPTION_SERVER: &str = "server";
pub const FIELD_SERVER: &str = "server";

/// The text for a rejected server address.
pub fn address_error(e: AddressError) -> LocalizedText {
    match e {
        AddressError::Empty => LocalizedText::new("web", "address-empty"),
        AddressError::Insecure => LocalizedText::new("web", "address-insecure"),
        AddressError::Scheme | AddressError::Credentials | AddressError::Invalid => {
            LocalizedText::new("web", "address-invalid")
        }
    }
}

pub struct WebSignIn {
    /// The server origin, when known (embedded) or typed.
    server: Option<String>,
    asks_for_server: bool,
}

impl WebSignIn {
    pub fn new(config: &BootConfig) -> Rc<Self> {
        Rc::new(Self {
            server: config.server.clone(),
            asks_for_server: config.mode == Mode::Site,
        })
    }

    pub fn asks_for_server(&self) -> bool {
        self.asks_for_server
    }

    /// The server's host (what the user recognises), or empty.
    fn host(&self) -> String {
        self.server
            .as_deref()
            .and_then(|s| s.split_once("://").map(|(_, h)| h.to_owned()))
            .unwrap_or_default()
    }

    /// Checks what the server field holds.
    pub fn check_server(values: &[(String, String)]) -> Result<String, AddressError> {
        let typed = values
            .iter()
            .find(|(k, _)| k == FIELD_SERVER)
            .map_or("", |(_, v)| v.as_str());
        normalise_server_address(typed)
    }
}

impl SignIn for WebSignIn {
    fn provider_name(&self) -> String {
        if self.server.is_some() {
            self.host()
        } else {
            "Parla Server".to_owned()
        }
    }

    fn provider_description(&self) -> Option<SignInText> {
        Some(LocalizedText::new("web", "provider-description").into())
    }

    fn notice(&self) -> Vec<SignInText> {
        Vec::new()
    }

    fn options(&self) -> Vec<SignInOption> {
        if self.asks_for_server {
            vec![SignInOption {
                id: OPTION_SERVER.into(),
                label: LocalizedText::new("web", "sign-in").into(),
                fields: vec![SignInField {
                    id: FIELD_SERVER.into(),
                    label: LocalizedText::new("web", "server-address").into(),
                    secret: false,
                }],
                help: Some(LocalizedText::new("web", "server-address-help").into()),
                copy: None,
            }]
        } else {
            vec![SignInOption {
                id: OPTION_REDIRECT.into(),
                label: LocalizedText::new("web", "sign-in-to")
                    .with("server", self.host())
                    .into(),
                fields: Vec::new(),
                help: None,
                copy: None,
            }]
        }
    }

    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        _progress: UnboundedSender<RefreshStep>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Task<Result<SignInResult, SignInError>> {
        let outcome = if option == OPTION_SERVER {
            match Self::check_server(&values) {
                Ok(_) => LocalizedText::new("web", "sign-in-soon"),
                Err(e) => address_error(e),
            }
        } else {
            LocalizedText::new("web", "sign-in-soon")
        };
        Task::ready(Err(SignInError::Failed(outcome.into())))
    }

    fn sign_out(&self, _: &WorkspaceKey, _: &mut App) -> Task<Result<(), String>> {
        Task::ready(Ok(()))
    }
}

//! The sign-in screen of the native provider (protocol section 5).
//!
//! The person types the server address; Parla opens the server's own sign-in
//! pages in the system browser (password, emailed code, passkey, second
//! factor, whatever the server asks) and waits for the loopback redirect that
//! carries the authorisation code. None of the credentials typed there reach
//! this process. The tokens go to the app's [`SecretStore`] and the account to
//! the index file. Nothing here logs or shows a token.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use domain::ProviderError;
use futures::FutureExt as _;
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedSender;
use protocol as p;
use settings::WorkspaceKey;
use sign_in::RefreshStep;
use sign_in::{Candidate, Capability, SignInError, SignInField, SignInOption, SignInText};
use sign_in::{HostTask, SignIn, SignInHost, SignInResult};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use crate::accounts::{self, Account};
use crate::api::{self, Api};
use crate::auth::{self, Begin, Callback, Credentials};
use crate::factory::http_client;
use crate::secrets::{self, SecretStore};

/// The one option: sign in on the server's pages in the browser.
pub const OPTION_BROWSER: &str = "browser";
/// The field of that option.
pub const FIELD_ADDRESS: &str = "address";
/// What the server's device list calls this app.
pub const DEVICE_NAME: &str = "Parla Desktop";
/// How long the browser has to bring the code back.
pub const WAIT: Duration = Duration::from_secs(300);

fn text(id: &str) -> SignInText {
    i18n::LocalizedText::new("native", id).into()
}

/// Why a sign-in did not finish. Never holds a token.
#[derive(Debug, PartialEq, Eq)]
pub enum FlowError {
    /// No address typed.
    Address,
    /// The browser did not answer in time.
    Timeout,
    /// The server turned the sign-in down.
    Denied(String),
    /// The person is a member of no workspace here.
    NoWorkspace,
    /// The account could not be kept.
    Save,
    /// Anything else (the server's own words, or a network error).
    Other(String),
}

impl From<ProviderError> for FlowError {
    fn from(e: ProviderError) -> Self {
        match e {
            ProviderError::NotAllowed(t) => FlowError::Denied(t),
            other => FlowError::Other(other.to_string()),
        }
    }
}

impl FlowError {
    fn text(&self) -> SignInText {
        match self {
            FlowError::Address => text("signin-error-address"),
            FlowError::Timeout => text("signin-error-timeout"),
            FlowError::NoWorkspace => text("signin-error-no-workspace"),
            FlowError::Save => text("signin-error-save"),
            FlowError::Denied(d) => i18n::LocalizedText::new("native", "signin-error-denied")
                .with("detail", d.clone())
                .into(),
            FlowError::Other(d) => i18n::LocalizedText::new("native", "signin-error-failed")
                .with("detail", d.clone())
                .into(),
        }
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let msg = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nreferrer-policy: no-referrer\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(msg.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The request target of the first line, when it is a `GET`.
fn request_target(head: &str) -> Option<&str> {
    let mut parts = head.lines().next()?.split(' ');
    (parts.next()? == "GET").then_some(())?;
    parts.next()
}

/// Reads one request off `stream` (head only, bounded).
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let n = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        if buf.len() > 8192 {
            return None;
        }
    }
    String::from_utf8(buf).ok()
}

/// Accepts connections on `listener` until one is the answer (section 15: any
/// other request is answered and ignored, and the wait goes on).
async fn wait_for_code(
    listener: &TcpListener,
    begin: &Begin,
    done_page: &str,
) -> Result<String, ProviderError> {
    let page = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Parla</title><p>{}</p>",
        escape(done_page)
    );
    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            continue;
        };
        let Some(head) = read_head(&mut stream).await else {
            respond(&mut stream, "400 Bad Request", "").await;
            continue;
        };
        let Some(target) = request_target(&head) else {
            respond(&mut stream, "405 Method Not Allowed", "").await;
            continue;
        };
        match auth::parse_callback(begin, target) {
            Ok(Callback::Ignored) => respond(&mut stream, "404 Not Found", "").await,
            Ok(Callback::Code(code)) => {
                respond(&mut stream, "200 OK", &page).await;
                return Ok(code);
            }
            Err(e) => {
                respond(&mut stream, "400 Bad Request", "").await;
                return Err(e);
            }
        }
    }
}

/// The whole sign-in. `open` is handed the authorisation URL to show in the
/// browser (the screen opens it; a test plays the browser). On success the
/// tokens are in `secrets` and the account in `accounts_path`.
pub async fn browser_flow(
    address: &str,
    accounts_path: &Path,
    secrets: &dyn SecretStore,
    done_page: &str,
    wait: Duration,
    open: impl FnOnce(String),
) -> Result<Candidate, FlowError> {
    let address = address.trim();
    if address.is_empty() {
        return Err(FlowError::Address);
    }
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| FlowError::Other(e.to_string()))?;
    let port = listener
        .local_addr()
        .map_err(|e| FlowError::Other(e.to_string()))?
        .port();
    let begin = auth::start_sign_in(address, port).await?;
    open(begin.url.clone());
    let code = tokio::time::timeout(wait, wait_for_code(&listener, &begin, done_page))
        .await
        .map_err(|_| FlowError::Timeout)??;
    drop(listener);
    let tokens = auth::complete(&begin, &code, DEVICE_NAME).await?;

    // Who and where: the session of the new tokens.
    let http = http_client()?;
    let d = api::discover(&http, address).await?;
    let creds = Arc::new(Credentials::new(tokens.clone(), None, None));
    let session: p::Session = Api::new(http, &d.api_url, creds, String::new())
        .get(p::paths::SESSION)
        .await?;
    let ws = session.workspaces.first().ok_or(FlowError::NoWorkspace)?;
    let key = WorkspaceKey::new("native", &ws.id);
    let row = Account {
        workspace: key.clone(),
        name: ws.name.clone(),
        address: address.to_owned(),
        user_id: session.user.id.clone(),
    };

    secrets
        .save(&key, &secrets::encode(&tokens))
        .await
        .map_err(|_| FlowError::Save)?;
    let index = accounts_path.to_path_buf();
    let kept = row.clone();
    let saved = tokio::task::spawn_blocking(move || {
        accounts::update(&index, |l| accounts::upsert(l, kept))
    })
    .await;
    if !matches!(saved, Ok(Ok(()))) {
        let _ = secrets.delete(&key).await;
        return Err(FlowError::Save);
    }
    Ok(Candidate {
        key,
        name: row.name,
        ready: true,
    })
}

/// Aborts a task when dropped: a cancelled sign-in frees its port.
struct AbortOnDrop<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub struct NativeSignIn {
    rt: tokio::runtime::Handle,
    accounts_path: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl NativeSignIn {
    pub fn new(
        rt: tokio::runtime::Handle,
        accounts_path: PathBuf,
        secrets: Arc<dyn SecretStore>,
    ) -> NativeSignIn {
        NativeSignIn {
            rt,
            accounts_path,
            secrets,
        }
    }
}

impl SignIn for NativeSignIn {
    fn provider_name(&self) -> String {
        "Parla Server".to_string()
    }

    fn provider_description(&self) -> Option<SignInText> {
        Some(text("signin-provider-description"))
    }

    fn provider_capabilities(&self) -> &'static [Capability] {
        &[
            Capability::Messages,
            Capability::Threads,
            Capability::Calls,
            Capability::Files,
        ]
    }

    fn notice(&self) -> Vec<SignInText> {
        Vec::new()
    }

    fn options(&self) -> Vec<SignInOption> {
        vec![SignInOption {
            id: OPTION_BROWSER.to_string(),
            label: text("signin-option-browser"),
            fields: vec![SignInField {
                id: FIELD_ADDRESS.to_string(),
                label: text("signin-field-address"),
                secret: false,
            }],
            help: Some(text("signin-help-browser")),
            copy: None,
        }]
    }

    fn run(
        &self,
        option: &str,
        values: Vec<(String, String)>,
        _progress: UnboundedSender<RefreshStep>,
        host: &dyn SignInHost,
    ) -> HostTask<Result<SignInResult, SignInError>> {
        if option != OPTION_BROWSER {
            return sign_in::host::ready(Err(SignInError::Failed(FlowError::Address.text())));
        }
        let address = values
            .into_iter()
            .find(|(k, _)| k == FIELD_ADDRESS)
            .map(|(_, v)| v)
            .unwrap_or_default();
        let done_page = host
            .localizer()
            .text(&i18n::LocalizedText::new("native", "signin-done-page"))
            .into_owned();
        let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<String>();
        let (path, secrets) = (self.accounts_path.clone(), self.secrets.clone());
        let mut task = AbortOnDrop(self.rt.spawn(async move {
            browser_flow(&address, &path, &*secrets, &done_page, WAIT, move |u| {
                let _ = url_tx.unbounded_send(u);
            })
            .await
        }));
        let open_url = host.url_opener();
        Box::pin(async move {
            let mut watching = true;
            let joined = loop {
                if !watching {
                    break (&mut task.0).await;
                }
                futures::select_biased! {
                    url = url_rx.next() => match url {
                        Some(u) => {
                            open_url(&u);
                        }
                        None => watching = false,
                    },
                    r = (&mut task.0).fuse() => break r,
                }
            };
            match joined {
                Ok(Ok(c)) => Ok(SignInResult::Workspaces(vec![c])),
                Ok(Err(e)) => Err(SignInError::Failed(e.text())),
                Err(_) => Err(SignInError::Failed(FlowError::Timeout.text())),
            }
        })
    }

    fn sign_out(&self, ws: &WorkspaceKey) -> HostTask<Result<(), String>> {
        let (path, secrets, ws) = (self.accounts_path.clone(), self.secrets.clone(), ws.clone());
        let work = self.rt.spawn(async move {
            // Row first, tokens last (see `NativeFactory::remove`).
            let key = ws.clone();
            tokio::task::spawn_blocking(move || {
                accounts::update(&path, |l| l.retain(|a| a.workspace != key))
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            secrets.delete(&ws).await
        });
        Box::pin(async move {
            match work.await {
                Ok(r) => r,
                Err(e) => Err(e.to_string()),
            }
        })
    }
}

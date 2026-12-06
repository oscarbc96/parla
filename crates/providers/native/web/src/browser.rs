//! The calls into `web_sys`. Everything decided without a browser is in the
//! other modules; this file only moves bytes.

use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use futures::future::BoxFuture;
use native::{EventSocket, Runtime, SocketError, SocketMessage, SocketStream, Transport};
use send_wrapper::SendWrapper;
use wasm_bindgen::prelude::*;

use crate::frame::{Opening, auth_frame, handshake};
use crate::request::{HttpRequest, HttpResponse, REDIRECT_MODE, RequestError};
use crate::storage::KeyValue;
use crate::time::timer_ms;

/// `spawn_local` and `setTimeout`.
pub struct WebRuntime;

impl Runtime for WebRuntime {
    fn spawn(&self, fut: BoxFuture<'static, ()>) {
        wasm_bindgen_futures::spawn_local(fut);
    }

    fn sleep(&self, after: Duration) -> BoxFuture<'static, ()> {
        Box::pin(SendWrapper::new(async move {
            gloo_timers::future::TimeoutFuture::new(timer_ms(after)).await;
        }))
    }
}

/// `sessionStorage` of this tab.
pub struct SessionStorage;

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok()?
}

impl KeyValue for SessionStorage {
    fn get(&self, key: &str) -> Option<String> {
        storage()?.get_item(key).ok()?
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        storage()
            .ok_or_else(|| "storage unavailable".to_string())?
            .set_item(key, value)
            .map_err(|_| "storage is full or blocked".to_string())
    }

    fn remove(&self, key: &str) {
        if let Some(s) = storage() {
            let _ = s.remove_item(key);
        }
    }
}

/// The browser `WebSocket`. The token is sent as the first frame, never in the
/// URL (server capability `events_auth_frame`).
pub struct WebEventSocket;

struct Live {
    ws: web_sys::WebSocket,
    rx: mpsc::UnboundedReceiver<SocketMessage>,
    _handlers: Vec<Closure<dyn FnMut(JsValue)>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.ws.set_onmessage(None);
        self.ws.set_onclose(None);
        self.ws.set_onerror(None);
        let _ = self.ws.close();
    }
}

struct Open(SendWrapper<Live>);

impl SocketStream for Open {
    fn next(&mut self) -> BoxFuture<'_, Option<Result<SocketMessage, SocketError>>> {
        Box::pin(async move { self.0.rx.next().await.map(Ok) })
    }

    fn send_text(&mut self, text: String) -> BoxFuture<'_, Result<(), SocketError>> {
        let r = self
            .0
            .ws
            .send_with_str(&text)
            .map_err(|_| SocketError::Other("send failed".into()));
        Box::pin(std::future::ready(r))
    }

    /// The browser has no ping frame: the server's own traffic is the proof of
    /// life, and a silent socket is dropped after the dead deadline.
    fn send_ping(&mut self) -> BoxFuture<'_, Result<(), SocketError>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

fn open_socket(url: &str, token: &str) -> Result<(Live, oneshot::Receiver<Opening>), SocketError> {
    let ws = web_sys::WebSocket::new(url).map_err(|_| SocketError::Other("bad address".into()))?;
    let (tx, rx) = mpsc::unbounded::<SocketMessage>();
    let (open_tx, open_rx) = oneshot::channel::<Opening>();
    let open_tx = std::rc::Rc::new(std::cell::RefCell::new(Some(open_tx)));
    let mut handlers: Vec<Closure<dyn FnMut(JsValue)>> = Vec::new();

    let first = auth_frame(token);
    let sock = ws.clone();
    let o = open_tx.clone();
    let onopen = Closure::<dyn FnMut(JsValue)>::new(move |_| {
        let sent = sock.send_with_str(&first).is_ok();
        if let Some(t) = o.borrow_mut().take() {
            let _ = t.send(if sent { Opening::Open } else { Opening::Error });
        }
    });
    ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));
    handlers.push(onopen);

    let t = tx.clone();
    let onmessage = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
        let data = e
            .dyn_ref::<web_sys::MessageEvent>()
            .map(web_sys::MessageEvent::data);
        let m = match data.and_then(|d| d.as_string()) {
            Some(text) => SocketMessage::Text(text),
            None => SocketMessage::Other,
        };
        let _ = t.unbounded_send(m);
    });
    ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
    handlers.push(onmessage);

    let o = open_tx.clone();
    let onclose = Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
        let code = e
            .dyn_ref::<web_sys::CloseEvent>()
            .map_or(1006, web_sys::CloseEvent::code);
        if let Some(t) = o.borrow_mut().take() {
            let _ = t.send(Opening::Close(code));
        }
        let _ = tx.unbounded_send(SocketMessage::Close(Some(code)));
        tx.close_channel();
    });
    ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));
    handlers.push(onclose);

    let o = open_tx;
    let onerror = Closure::<dyn FnMut(JsValue)>::new(move |_| {
        if let Some(t) = o.borrow_mut().take() {
            let _ = t.send(Opening::Error);
        }
    });
    ws.set_onerror(Some(onerror.as_ref().unchecked_ref()));
    handlers.push(onerror);

    Ok((
        Live {
            ws,
            rx,
            _handlers: handlers,
        },
        open_rx,
    ))
}

impl EventSocket for WebEventSocket {
    fn connect(
        &self,
        url: &str,
        token: &str,
    ) -> BoxFuture<'static, Result<Box<dyn SocketStream>, SocketError>> {
        let (url, token) = (url.to_owned(), token.to_owned());
        Box::pin(SendWrapper::new(async move {
            let (live, opened) = open_socket(&url, &token)?;
            let first = opened.await.unwrap_or(Opening::Error);
            handshake(&first)?;
            Ok(Box::new(Open(SendWrapper::new(live))) as Box<dyn SocketStream>)
        }))
    }
}

/// The browser's runtime and socket.
pub fn transport() -> Transport {
    Transport::new(Arc::new(WebRuntime), Arc::new(WebEventSocket))
}

/// One call over `fetch` with `redirect: "error"`.
pub async fn fetch(req: HttpRequest) -> Result<HttpResponse, RequestError> {
    req.check()?;
    SendWrapper::new(fetch_inner(req)).await
}

async fn fetch_inner(req: HttpRequest) -> Result<HttpResponse, RequestError> {
    let net = |_| RequestError::Network("the request failed".into());
    let init = web_sys::RequestInit::new();
    init.set_method(&req.method);
    init.set_redirect(web_sys::RequestRedirect::Error);
    debug_assert_eq!(REDIRECT_MODE, "error");
    let headers = web_sys::Headers::new().map_err(net)?;
    for (n, v) in &req.headers {
        headers.set(n, v).map_err(net)?;
    }
    init.set_headers(&headers);
    if let Some(body) = &req.body {
        let a = js_sys::Uint8Array::from(body.as_slice());
        init.set_body(&a);
    }
    let request = web_sys::Request::new_with_str_and_init(&req.url, &init).map_err(net)?;
    let window = web_sys::window().ok_or_else(|| RequestError::Network("no window".into()))?;
    let resp = wasm_bindgen_futures::JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(net)?;
    let resp: web_sys::Response = resp.dyn_into().map_err(net)?;
    let buf = wasm_bindgen_futures::JsFuture::from(resp.array_buffer().map_err(net)?)
        .await
        .map_err(net)?;
    let body = js_sys::Uint8Array::new(&buf).to_vec();
    let mut headers_out = Vec::new();
    let it = js_sys::try_iter(&resp.headers())
        .map_err(net)?
        .ok_or_else(|| RequestError::Network("no headers".into()))?;
    for pair in it {
        let pair = js_sys::Array::from(&pair.map_err(net)?);
        if let (Some(n), Some(v)) = (pair.get(0).as_string(), pair.get(1).as_string()) {
            headers_out.push((n, v));
        }
    }
    Ok(HttpResponse {
        status: resp.status(),
        headers: headers_out,
        body,
    })
}

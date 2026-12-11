//! `parla:client-plugin/http`: outbound HTTPS to granted hosts.
//!
//! Every rule is enforced here, before the backend is called: https only, the
//! grant's host, URL and header sizes, no host-set headers, a 1 MB request
//! body, a clamped timeout, at most 4 in flight and 120 a minute per
//! instance, redirects only to granted hosts (at most 5), credentials not
//! carried to another host, no `Set-Cookie`. `fetch-all` runs at most 8 of
//! them, 4 at a time and in order.

use std::sync::Arc;

use domain::Capabilities;
use url::Url;

use super::parla::client_plugin::http::{Host, Method, Request, Response};
use super::parla::client_plugin::types;
use crate::backend::{ApiError, HostBackend, HttpMethod, HttpRequest};
use crate::caps::{self, CallContext, Denied, Grant, HostCall, Origin};
use crate::context::Limiter;
use crate::linker::PluginState;
use crate::manifest::PluginId;

/// Longest request URL.
pub const MAX_URL_BYTES: usize = 8 * 1024;
/// Most request headers.
pub const MAX_HEADERS: usize = 32;
/// Longest one header, name and value together.
pub const MAX_HEADER_BYTES: usize = 8 * 1024;
/// Largest request body.
pub const MAX_REQUEST_BODY: usize = 1 << 20;
/// Longest timeout a plugin may ask for.
pub const MAX_TIMEOUT_MS: u32 = 30_000;
/// Largest response body, whatever the memory cap.
pub const MAX_RESPONSE_BODY: usize = 4 << 20;
/// Most requests one `fetch-all` takes.
pub const MAX_BATCH: usize = 8;
/// Redirects the host follows.
pub const MAX_REDIRECTS: usize = 5;

/// The fixed part of one `fetch`, owned so no store borrow spans an await.
pub(crate) struct FetchContext {
    pub plugin: PluginId,
    pub grant: Arc<Grant>,
    pub backend: Arc<dyn HostBackend>,
    /// `min(4 MB, a quarter of the guest's memory cap)`.
    pub max_body: usize,
}

impl FetchContext {
    fn share(&self) -> FetchContext {
        FetchContext {
            plugin: self.plugin.clone(),
            grant: self.grant.clone(),
            backend: self.backend.clone(),
            max_body: self.max_body,
        }
    }
}

impl Host for PluginState {
    async fn fetch(&mut self, request: Request) -> Result<Response, types::Error> {
        let ctx = FetchContext {
            plugin: self.plugin_id().clone(),
            grant: self.grant().clone(),
            backend: self.context().backend.clone(),
            max_body: (self.cap_bytes() / 4).min(MAX_RESPONSE_BODY),
        };
        let limiter = self.http().clone();
        fetch(ctx, limiter, request).await.map_err(Into::into)
    }

    async fn fetch_all(
        &mut self,
        requests: Vec<Request>,
    ) -> Result<Vec<Result<Response, types::Error>>, types::Error> {
        let ctx = FetchContext {
            plugin: self.plugin_id().clone(),
            grant: self.grant().clone(),
            backend: self.context().backend.clone(),
            max_body: (self.cap_bytes() / 4).min(MAX_RESPONSE_BODY),
        };
        let limiter = self.http().clone();
        let out = fetch_all(ctx, limiter, requests).await?;
        Ok(out
            .into_iter()
            .map(|r| r.map_err(types::Error::from))
            .collect())
    }
}

/// Runs a batch like as many `fetch` calls: each is checked, counted and
/// redirected on its own, at most 4 at a time (the rest queue behind the
/// in-flight cap), answered in request order. One failure stays its entry's.
pub(crate) async fn fetch_all(
    ctx: FetchContext,
    limiter: Arc<Limiter>,
    requests: Vec<Request>,
) -> Result<Vec<Result<Response, ApiError>>, ApiError> {
    use futures::StreamExt;

    if requests.len() > MAX_BATCH {
        return Err(ApiError::Invalid(format!(
            "at most {MAX_BATCH} requests at once"
        )));
    }
    let ctx = &ctx;
    // A request still queued behind the in-flight cap when the user cancels
    // must not start: it answers `cancelled` at once.
    let epoch = ctx.backend.cancel_epoch();
    Ok(futures::stream::iter(requests)
        .map(|request| {
            let (ctx, limiter) = (ctx.share(), limiter.clone());
            async move {
                if ctx.backend.cancel_epoch() != epoch {
                    return Err(ApiError::Cancelled);
                }
                fetch(ctx, limiter, request).await
            }
        })
        .buffered(crate::context::HTTP_CONCURRENT)
        .collect()
        .await)
}

/// [`fetch_checked`], reporting a refusal to the backend so the app can tell
/// the user which host the plugin tried.
pub(crate) async fn fetch(
    ctx: FetchContext,
    limiter: Arc<Limiter>,
    request: Request,
) -> Result<Response, ApiError> {
    let (backend, plugin) = (ctx.backend.clone(), ctx.plugin.clone());
    let result = fetch_checked(ctx, limiter, request).await;
    if let Err(ApiError::Denied(what)) = &result {
        backend.denied(&plugin, what);
    }
    result
}

async fn fetch_checked(
    ctx: FetchContext,
    limiter: Arc<Limiter>,
    request: Request,
) -> Result<Response, ApiError> {
    // One in-flight slot for the whole chain.
    let _permit = limiter.permit()?;
    let mut method = method(request.method);
    let mut url = check_url(&ctx.grant, &request.url)?;
    let mut headers = check_headers(request.headers)?;
    let mut body = request.body;
    if body.as_ref().is_some_and(|b| b.len() > MAX_REQUEST_BODY) {
        return Err(ApiError::Limit("request body".to_owned()));
    }
    let timeout_ms = clamp_timeout(request.timeout_ms);
    let mut redirects = 0;

    loop {
        limiter.count()?;
        let response = ctx
            .backend
            .http_fetch(
                &ctx.plugin,
                HttpRequest {
                    method,
                    url: url.to_string(),
                    headers: headers.clone(),
                    body: body.clone(),
                    timeout_ms,
                },
                ctx.max_body,
            )
            .await?;
        if response.body.len() > ctx.max_body {
            return Err(ApiError::Limit("response body".to_owned()));
        }
        // Cookies are never kept or handed on.
        let received: Vec<(String, String)> = response
            .headers
            .into_iter()
            .filter(|(name, _)| !name.eq_ignore_ascii_case("set-cookie"))
            .collect();
        let Some(next) = redirect_target(response.status, &received, &url) else {
            return Ok(Response {
                status: response.status,
                headers: received,
                body: response.body,
            });
        };
        if redirects == MAX_REDIRECTS {
            return Err(ApiError::Limit("http redirects".to_owned()));
        }
        redirects += 1;
        let next = check_url(&ctx.grant, &next)?;
        // A granted host is not trusted with another host's credentials.
        // They stay dropped for the rest of the chain.
        if next.host_str() != url.host_str() {
            headers.retain(|(name, _)| !is_credential(name));
        }
        url = next;
        if response.status == 303 {
            method = HttpMethod::Get;
            body = None;
        }
    }
}

/// `raw` as an https URL on a granted host.
fn check_url(grant: &Grant, raw: &str) -> Result<Url, ApiError> {
    if raw.len() > MAX_URL_BYTES {
        return Err(ApiError::Invalid("url is too long".to_owned()));
    }
    let url = Url::parse(raw).map_err(|_| ApiError::Invalid("url".to_owned()))?;
    if url.scheme() != "https" {
        return Err(ApiError::Invalid("only https URLs are allowed".to_owned()));
    }
    let provider = Capabilities::default();
    let cx = CallContext {
        provider: &provider,
        conversation: None,
        message: None,
        origin: Origin::Other,
        views: &[],
        workspaces: None,
    };
    caps::check(grant, &HostCall::Http { url: url.clone() }, &cx).map_err(denied)?;
    Ok(url)
}

fn denied(e: Denied) -> ApiError {
    match e {
        Denied::Missing(need) => ApiError::Denied(need.to_string()),
        Denied::NotHttps => ApiError::Invalid("only https URLs are allowed".to_owned()),
        Denied::InvalidUrl => {
            ApiError::Invalid("the URL may not carry a port, user info or an IP address".to_owned())
        }
        other => ApiError::Denied(other.to_string()),
    }
}

/// Refuses `Host`, `Cookie`, `User-Agent` and `Proxy-*`, which the host sets.
fn check_headers(headers: Vec<(String, String)>) -> Result<Vec<(String, String)>, ApiError> {
    if headers.len() > MAX_HEADERS {
        return Err(ApiError::Invalid("too many headers".to_owned()));
    }
    for (name, value) in &headers {
        if name.len() + value.len() > MAX_HEADER_BYTES {
            return Err(ApiError::Invalid("a header is too long".to_owned()));
        }
        if is_host_set(name) {
            return Err(ApiError::Invalid(format!(
                "the host sets the `{name}` header"
            )));
        }
    }
    Ok(headers)
}

fn is_host_set(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "host" | "cookie" | "user-agent") || name.starts_with("proxy-")
}

/// Headers that authenticate to one host and so never follow a redirect to
/// another. `Cookie` and `Proxy-*` are refused up front; they are listed so
/// this stays right if that ever changes.
fn is_credential(name: &str) -> bool {
    ["authorization", "proxy-authorization", "cookie"]
        .iter()
        .any(|credential| name.eq_ignore_ascii_case(credential))
}

/// `0` means the maximum; anything above it is clamped.
fn clamp_timeout(ms: u32) -> u32 {
    match ms {
        0 => MAX_TIMEOUT_MS,
        ms => ms.min(MAX_TIMEOUT_MS),
    }
}

fn method(method: Method) -> HttpMethod {
    match method {
        Method::Get => HttpMethod::Get,
        Method::Head => HttpMethod::Head,
        Method::Post => HttpMethod::Post,
        Method::Put => HttpMethod::Put,
        Method::Patch => HttpMethod::Patch,
        Method::Delete => HttpMethod::Delete,
    }
}

/// The absolute URL a redirect points at, if this response is one.
fn redirect_target(status: u16, headers: &[(String, String)], base: &Url) -> Option<String> {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("location"))
        .map(|(_, value)| value)?;
    let next = match Url::parse(location) {
        Ok(url) => url,
        Err(_) => base.join(location).ok()?,
    };
    Some(next.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::MemoryBackend;
    use crate::manifest::NetworkHost;
    use std::sync::Arc;

    fn ctx(backend: Arc<MemoryBackend>) -> FetchContext {
        let mut grant = Grant::default();
        grant
            .network
            .insert(NetworkHost::parse("api.example.test").unwrap());
        FetchContext {
            plugin: PluginId::parse("test-plugin").unwrap(),
            grant: Arc::new(grant),
            backend,
            max_body: MAX_RESPONSE_BODY,
        }
    }

    fn request(url: &str) -> Request {
        Request {
            method: Method::Get,
            url: url.to_owned(),
            headers: Vec::new(),
            body: None,
            timeout_ms: 1_000,
        }
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
    }

    fn run(ctx: &FetchContext, request: Request) -> Result<Response, ApiError> {
        let limiter = Arc::new(Limiter::http());
        rt().block_on(fetch(ctx.clone_for_test(), limiter, request))
    }

    impl FetchContext {
        fn clone_for_test(&self) -> FetchContext {
            FetchContext {
                plugin: self.plugin.clone(),
                grant: self.grant.clone(),
                backend: self.backend.clone(),
                max_body: self.max_body,
            }
        }
    }

    #[test]
    fn only_https_is_refused() {
        let backend = Arc::new(MemoryBackend::new());
        let err = run(&ctx(backend.clone()), request("http://api.example.test/x")).unwrap_err();
        assert!(
            matches!(&err, ApiError::Invalid(why) if why.contains("https")),
            "{err:?}"
        );
        assert!(backend.requests().is_empty());
    }

    #[test]
    fn ungranted_host_is_denied() {
        let backend = Arc::new(MemoryBackend::new());
        let err = run(
            &ctx(backend.clone()),
            request("https://evil.example.test/x"),
        )
        .unwrap_err();
        assert_eq!(
            err,
            ApiError::Denied("network: evil.example.test".to_owned())
        );
        assert!(backend.requests().is_empty());
        // The app hears of the refusal, so it can tell the user.
        assert_eq!(
            backend.denials(),
            vec![(
                "test-plugin".to_owned(),
                "network: evil.example.test".to_owned()
            )]
        );
    }

    #[test]
    fn an_allowed_request_reports_no_denial() {
        let backend = Arc::new(MemoryBackend::new());
        run(&ctx(backend.clone()), request("https://api.example.test/x")).unwrap();
        assert!(backend.denials().is_empty());
    }

    #[test]
    fn long_url_is_invalid() {
        let backend = Arc::new(MemoryBackend::new());
        let url = format!("https://api.example.test/{}", "x".repeat(MAX_URL_BYTES));
        let err = run(&ctx(backend.clone()), request(&url)).unwrap_err();
        assert!(matches!(err, ApiError::Invalid(_)), "{err:?}");
        assert!(backend.requests().is_empty());
    }

    #[test]
    fn header_limits_are_enforced() {
        let backend = Arc::new(MemoryBackend::new());
        let mut many = request("https://api.example.test/x");
        many.headers = (0..=MAX_HEADERS)
            .map(|i| (format!("x-{i}"), "1".to_owned()))
            .collect();
        let err = run(&ctx(backend.clone()), many).unwrap_err();
        assert!(matches!(err, ApiError::Invalid(_)), "{err:?}");

        let mut long = request("https://api.example.test/x");
        long.headers = vec![("x-long".to_owned(), "v".repeat(MAX_HEADER_BYTES))];
        let err = run(&ctx(backend.clone()), long).unwrap_err();
        assert!(matches!(err, ApiError::Invalid(_)), "{err:?}");
        assert!(backend.requests().is_empty());
    }

    #[test]
    fn host_set_headers_are_refused() {
        for name in ["Host", "cookie", "User-Agent", "Proxy-Authorization"] {
            let backend = Arc::new(MemoryBackend::new());
            let mut req = request("https://api.example.test/x");
            req.headers = vec![(name.to_owned(), "x".to_owned())];
            let err = run(&ctx(backend.clone()), req).unwrap_err();
            assert!(
                matches!(&err, ApiError::Invalid(why) if why.contains(name)),
                "{name}: {err:?}"
            );
            assert!(backend.requests().is_empty(), "{name} reached the backend");
        }
    }

    #[test]
    fn request_body_is_capped() {
        let backend = Arc::new(MemoryBackend::new());
        let mut req = request("https://api.example.test/x");
        req.body = Some(vec![b'x'; MAX_REQUEST_BODY + 1]);
        let err = run(&ctx(backend.clone()), req).unwrap_err();
        assert_eq!(err, ApiError::Limit("request body".to_owned()));
        assert!(backend.requests().is_empty());
    }

    #[test]
    fn timeout_is_clamped() {
        let backend = Arc::new(MemoryBackend::new());
        for (asked, sent) in [(0, MAX_TIMEOUT_MS), (99_999, MAX_TIMEOUT_MS), (500, 500)] {
            let mut req = request("https://api.example.test/x");
            req.timeout_ms = asked;
            run(&ctx(backend.clone()), req).unwrap();
            let seen = backend.requests().pop().unwrap();
            assert_eq!(seen.timeout_ms, sent, "asked {asked}");
        }
    }

    #[test]
    fn response_body_is_capped() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(200, Vec::new(), vec![b'x'; 11]);
        let mut c = ctx(backend);
        c.max_body = 10;
        let err = run(&c, request("https://api.example.test/x")).unwrap_err();
        assert_eq!(err, ApiError::Limit("response body".to_owned()));
    }

    #[test]
    fn redirects_are_followed_inside_the_grant() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(
            302,
            vec![("Location".to_owned(), "/next".to_owned())],
            Vec::new(),
        );
        backend.script(200, Vec::new(), b"ok".to_vec());
        let out = run(&ctx(backend.clone()), request("https://api.example.test/x")).unwrap();
        assert_eq!(out.status, 200);
        assert_eq!(out.body, b"ok");
        let requests = backend.requests();
        let urls: Vec<&str> = requests.iter().map(|r| r.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://api.example.test/x",
                "https://api.example.test/next"
            ]
        );
    }

    #[test]
    fn too_many_redirects_is_limit() {
        let backend = Arc::new(MemoryBackend::new());
        for _ in 0..=MAX_REDIRECTS {
            backend.script(
                302,
                vec![("Location".to_owned(), "/again".to_owned())],
                Vec::new(),
            );
        }
        let err = run(&ctx(backend.clone()), request("https://api.example.test/x")).unwrap_err();
        assert_eq!(err, ApiError::Limit("http redirects".to_owned()));
        assert_eq!(backend.requests().len(), MAX_REDIRECTS + 1);
    }

    #[test]
    fn redirect_to_an_ungranted_host_is_denied() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(
            301,
            vec![(
                "Location".to_owned(),
                "https://evil.example.test/x".to_owned(),
            )],
            Vec::new(),
        );
        let err = run(&ctx(backend.clone()), request("https://api.example.test/x")).unwrap_err();
        assert_eq!(
            err,
            ApiError::Denied("network: evil.example.test".to_owned())
        );
        assert_eq!(backend.requests().len(), 1, "the redirect was not fetched");
    }

    #[test]
    fn credentials_are_not_sent_to_another_host_on_redirect() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(
            302,
            vec![(
                "Location".to_owned(),
                "https://other.example.test/next".to_owned(),
            )],
            Vec::new(),
        );
        backend.script(
            302,
            vec![(
                "Location".to_owned(),
                "https://api.example.test/back".to_owned(),
            )],
            Vec::new(),
        );
        backend.script(200, Vec::new(), b"ok".to_vec());
        let mut c = ctx(backend.clone());
        let mut grant = (*c.grant).clone();
        grant
            .network
            .insert(NetworkHost::parse("other.example.test").unwrap());
        c.grant = Arc::new(grant);
        let mut req = request("https://api.example.test/x");
        req.headers = vec![
            ("Authorization".to_owned(), "Bearer a-token".to_owned()),
            ("Accept".to_owned(), "application/json".to_owned()),
        ];
        let out = run(&c, req).unwrap();
        assert_eq!(out.status, 200);
        let requests = backend.requests();
        let names = |i: usize| -> Vec<&str> {
            requests[i]
                .headers
                .iter()
                .map(|(n, _)| n.as_str())
                .collect()
        };
        assert_eq!(names(0), ["Authorization", "Accept"]);
        assert_eq!(requests[1].url, "https://other.example.test/next");
        assert_eq!(names(1), ["Accept"], "the other host got the credentials");
        // Once dropped they stay dropped, even back on the first host.
        assert_eq!(names(2), ["Accept"]);
    }

    #[test]
    fn credentials_are_kept_on_a_same_host_redirect() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(
            307,
            vec![("Location".to_owned(), "/next".to_owned())],
            Vec::new(),
        );
        backend.script(200, Vec::new(), Vec::new());
        let mut req = request("https://api.example.test/x");
        req.headers = vec![("Authorization".to_owned(), "Bearer a-token".to_owned())];
        run(&ctx(backend.clone()), req).unwrap();
        let requests = backend.requests();
        assert_eq!(requests[1].headers, requests[0].headers);
        assert_eq!(requests[1].headers.len(), 1);
    }

    #[test]
    fn set_cookie_is_dropped() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(
            200,
            vec![
                ("Set-Cookie".to_owned(), "a=1".to_owned()),
                ("X-Kept".to_owned(), "yes".to_owned()),
            ],
            Vec::new(),
        );
        let out = run(&ctx(backend), request("https://api.example.test/x")).unwrap();
        assert_eq!(out.headers, vec![("X-Kept".to_owned(), "yes".to_owned())]);
    }

    #[test]
    fn a_hundred_and_twenty_requests_a_minute() {
        let backend = Arc::new(MemoryBackend::new());
        let c = ctx(backend);
        let limiter = Arc::new(Limiter::http());
        rt().block_on(async {
            for _ in 0..crate::context::HTTP_PER_MINUTE {
                fetch(
                    c.clone_for_test(),
                    limiter.clone(),
                    request("https://api.example.test/x"),
                )
                .await
                .unwrap();
            }
            let err = fetch(
                c.clone_for_test(),
                limiter.clone(),
                request("https://api.example.test/x"),
            )
            .await
            .unwrap_err();
            assert_eq!(err, ApiError::Limit("http rate".to_owned()));
        });
    }

    fn batch(
        c: &FetchContext,
        limiter: &Arc<Limiter>,
        urls: &[&str],
    ) -> Result<Vec<Result<Response, ApiError>>, ApiError> {
        let requests = urls.iter().map(|u| request(u)).collect();
        rt().block_on(fetch_all(c.clone_for_test(), limiter.clone(), requests))
    }

    #[test]
    fn fetch_all_keeps_request_order() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script_http_yields(3);
        for i in 0..6u8 {
            backend.script(200 + u16::from(i), Vec::new(), vec![i]);
        }
        let urls: Vec<String> = (0..6)
            .map(|i| format!("https://api.example.test/{i}"))
            .collect();
        let refs: Vec<&str> = urls.iter().map(String::as_str).collect();
        let out = batch(&ctx(backend), &Arc::new(Limiter::http()), &refs).unwrap();
        let statuses: Vec<u16> = out.iter().map(|r| r.as_ref().unwrap().status).collect();
        assert_eq!(statuses, [200, 201, 202, 203, 204, 205]);
    }

    #[test]
    fn fetch_all_isolates_one_failure() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script(200, Vec::new(), b"a".to_vec());
        backend.script_error(ApiError::Offline);
        backend.script(200, Vec::new(), b"c".to_vec());
        let out = batch(
            &ctx(backend),
            &Arc::new(Limiter::http()),
            &[
                "https://api.example.test/a",
                "https://api.example.test/b",
                "https://api.example.test/c",
            ],
        )
        .unwrap();
        assert_eq!(out[0].as_ref().unwrap().body, b"a");
        assert_eq!(out[1].as_ref().unwrap_err(), &ApiError::Offline);
        assert_eq!(out[2].as_ref().unwrap().body, b"c");
    }

    #[test]
    fn fetch_all_refuses_more_than_eight() {
        let backend = Arc::new(MemoryBackend::new());
        let urls = ["https://api.example.test/x"; MAX_BATCH + 1];
        let err = batch(&ctx(backend.clone()), &Arc::new(Limiter::http()), &urls).unwrap_err();
        assert!(matches!(err, ApiError::Invalid(_)), "{err:?}");
        assert!(backend.requests().is_empty());
        let urls = ["https://api.example.test/x"; MAX_BATCH];
        let out = batch(&ctx(backend.clone()), &Arc::new(Limiter::http()), &urls).unwrap();
        assert_eq!(out.len(), MAX_BATCH);
    }

    #[test]
    fn fetch_all_denied_host_fails_only_its_entry() {
        let backend = Arc::new(MemoryBackend::new());
        let out = batch(
            &ctx(backend.clone()),
            &Arc::new(Limiter::http()),
            &[
                "https://api.example.test/a",
                "https://evil.example.test/b",
                "https://api.example.test/c",
            ],
        )
        .unwrap();
        assert!(out[0].is_ok());
        assert_eq!(
            out[1].as_ref().unwrap_err(),
            &ApiError::Denied("network: evil.example.test".to_owned())
        );
        assert!(out[2].is_ok());
        assert_eq!(backend.requests().len(), 2);
        assert_eq!(backend.denials().len(), 1, "the app hears of the refusal");
    }

    #[test]
    fn fetch_all_runs_at_most_four_at_once_and_queues_the_rest() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script_http_yields(5);
        let urls = ["https://api.example.test/x"; MAX_BATCH];
        let out = batch(&ctx(backend.clone()), &Arc::new(Limiter::http()), &urls).unwrap();
        assert!(out.iter().all(Result::is_ok), "{out:?}");
        assert_eq!(backend.requests().len(), MAX_BATCH);
        assert_eq!(
            backend.http_peak_in_flight(),
            crate::context::HTTP_CONCURRENT
        );
    }

    #[test]
    fn fetch_all_does_not_start_requests_still_queued_when_cancel_ran() {
        let backend = Arc::new(MemoryBackend::new());
        backend.script_http_yields(5);
        let requests = (0..MAX_BATCH)
            .map(|_| request("https://api.example.test/x"))
            .collect();
        let c = ctx(backend.clone());
        let limiter = Arc::new(Limiter::http());
        let out = rt().block_on(async {
            let canceller = async {
                tokio::task::yield_now().await;
                backend.cancel_requests();
            };
            let (out, ()) =
                futures::join!(fetch_all(c.clone_for_test(), limiter, requests), canceller);
            out.unwrap()
        });
        let started = backend.requests().len();
        assert_eq!(
            started,
            crate::context::HTTP_CONCURRENT,
            "the queue never started"
        );
        assert!(
            out[started..]
                .iter()
                .all(|r| matches!(r, Err(ApiError::Cancelled))),
            "{out:?}"
        );
    }

    #[test]
    fn fetch_all_counts_every_request_against_the_rate_limit() {
        let backend = Arc::new(MemoryBackend::new());
        let c = ctx(backend);
        let limiter = Arc::new(Limiter::http());
        let urls = ["https://api.example.test/x"; MAX_BATCH];
        // 15 batches of 8 use the whole minute.
        for _ in 0..(crate::context::HTTP_PER_MINUTE as usize / MAX_BATCH) {
            batch(&c, &limiter, &urls).unwrap();
        }
        let out = batch(&c, &limiter, &urls[..1]).unwrap();
        assert_eq!(
            out[0].as_ref().unwrap_err(),
            &ApiError::Limit("http rate".to_owned())
        );
    }
}

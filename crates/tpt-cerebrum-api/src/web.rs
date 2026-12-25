//! Minimal HTTP layer for the API, built directly on hyper 1.x.
//!
//! This replaces the axum framework so the workspace only depends on crates that
//! are not Apache-2.0-only. It implements exactly what the API uses:
//!
//! - method-specific routes with `:name` path parameters,
//! - the `State`, `Path`, `Query`, `Json`, `Extension` and `HeaderMap` extractors,
//! - `IntoResponse` for status codes, text, JSON, `Result` and `(StatusCode, body)`,
//! - one guard that runs before matched routes (the capability check),
//! - CORS for a configured set of origins, and per-request tracing.
//!
//! Request bodies are buffered up to the configured limit, so every extractor works
//! on an owned [`Request`].

use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use bytes::Bytes;
use http::header::{self, HeaderValue};
pub use http::{HeaderMap, Method, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::net::TcpListener;
use tracing::{debug, info, warn};

/// Response type produced by every handler.
pub type Response = http::Response<Full<Bytes>>;

type BoxFuture = Pin<Box<dyn Future<Output = Response> + Send>>;
type ErasedHandler<S> = Arc<dyn Fn(Request, S) -> BoxFuture + Send + Sync>;
/// Guard run before a matched route. It may read the request and add extensions.
pub type Guard<S> = Arc<dyn Fn(&mut Request, &S) -> std::result::Result<(), Response> + Send + Sync>;

/// A request whose body has been buffered, plus the path parameters of the matched route.
pub struct Request {
    pub parts: http::request::Parts,
    pub body: Bytes,
    params: Vec<(String, String)>,
}

impl Request {
    pub fn path(&self) -> &str {
        self.parts.uri.path()
    }

    pub fn method(&self) -> &Method {
        &self.parts.method
    }

    pub fn headers(&self) -> &HeaderMap {
        &self.parts.headers
    }
}

// ---------------------------------------------------------------------------
// Responses
// ---------------------------------------------------------------------------

/// Build a response with a body and content type.
pub fn respond(status: StatusCode, content_type: &'static str, body: impl Into<Bytes>) -> Response {
    let mut response = http::Response::new(Full::new(body.into()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    response
}

/// Build a plain-text error body for a status code.
fn error_text(status: StatusCode, message: impl Into<String>) -> Response {
    respond(status, "text/plain; charset=utf-8", message.into())
}

/// Anything that can be turned into a [`Response`].
pub trait IntoResponse {
    fn into_response(self) -> Response;
}

impl IntoResponse for Response {
    fn into_response(self) -> Response {
        self
    }
}

impl IntoResponse for StatusCode {
    fn into_response(self) -> Response {
        let mut response = http::Response::new(Full::new(Bytes::new()));
        *response.status_mut() = self;
        response
    }
}

impl IntoResponse for &'static str {
    fn into_response(self) -> Response {
        respond(StatusCode::OK, "text/plain; charset=utf-8", self)
    }
}

impl IntoResponse for String {
    fn into_response(self) -> Response {
        respond(StatusCode::OK, "text/plain; charset=utf-8", self)
    }
}

impl<T: IntoResponse, E: IntoResponse> IntoResponse for std::result::Result<T, E> {
    fn into_response(self) -> Response {
        match self {
            Ok(value) => value.into_response(),
            Err(error) => error.into_response(),
        }
    }
}

impl<R: IntoResponse> IntoResponse for (StatusCode, R) {
    fn into_response(self) -> Response {
        let mut response = self.1.into_response();
        *response.status_mut() = self.0;
        response
    }
}

/// JSON body, used both as an extractor (request) and a response.
pub struct Json<T>(pub T);

impl<T: Serialize> IntoResponse for Json<T> {
    fn into_response(self) -> Response {
        match serde_json::to_vec(&self.0) {
            Ok(bytes) => respond(StatusCode::OK, "application/json", bytes),
            Err(e) => error_text(StatusCode::INTERNAL_SERVER_ERROR, format!("serialization failed: {e}")),
        }
    }
}

// ---------------------------------------------------------------------------
// Extractors
// ---------------------------------------------------------------------------

/// Pulls a value out of a request. A failed extraction returns the response to send.
pub trait FromRequest<S>: Sized {
    fn from_request(req: &mut Request, state: &S) -> std::result::Result<Self, Response>;
}

/// Shared application state.
pub struct State<S>(pub S);

impl<S: Clone> FromRequest<S> for State<S> {
    fn from_request(_req: &mut Request, state: &S) -> std::result::Result<Self, Response> {
        Ok(State(state.clone()))
    }
}

/// Path parameters for a route, in the order they appear in the route pattern.
pub struct Path<T>(pub T);

/// Types that can be built from a route's path parameters.
pub trait PathParams: Sized {
    fn from_params(params: &[(String, String)]) -> Option<Self>;
}

impl PathParams for String {
    fn from_params(params: &[(String, String)]) -> Option<Self> {
        params.first().map(|(_, v)| v.clone())
    }
}

impl PathParams for (String, String) {
    fn from_params(params: &[(String, String)]) -> Option<Self> {
        match params {
            [a, b, ..] => Some((a.1.clone(), b.1.clone())),
            _ => None,
        }
    }
}

impl PathParams for (String, String, String) {
    fn from_params(params: &[(String, String)]) -> Option<Self> {
        match params {
            [a, b, c, ..] => Some((a.1.clone(), b.1.clone(), c.1.clone())),
            _ => None,
        }
    }
}

impl<S, T: PathParams> FromRequest<S> for Path<T> {
    fn from_request(req: &mut Request, _state: &S) -> std::result::Result<Self, Response> {
        T::from_params(&req.params)
            .map(Path)
            .ok_or_else(|| error_text(StatusCode::BAD_REQUEST, "missing or malformed path parameters"))
    }
}

/// Query-string parameters, deserialized with `serde_urlencoded`.
pub struct Query<T>(pub T);

impl<S, T: DeserializeOwned> FromRequest<S> for Query<T> {
    fn from_request(req: &mut Request, _state: &S) -> std::result::Result<Self, Response> {
        let query = req.parts.uri.query().unwrap_or("");
        serde_urlencoded::from_str(query)
            .map(Query)
            .map_err(|e| error_text(StatusCode::BAD_REQUEST, format!("invalid query: {e}")))
    }
}

impl<S, T: DeserializeOwned> FromRequest<S> for Json<T> {
    fn from_request(req: &mut Request, _state: &S) -> std::result::Result<Self, Response> {
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.starts_with("application/json"))
            .unwrap_or(false);
        if !is_json {
            return Err(error_text(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "expected a request with Content-Type: application/json",
            ));
        }
        let body = std::mem::take(&mut req.body);
        serde_json::from_slice(&body)
            .map(Json)
            .map_err(|e| error_text(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))
    }
}

/// A value the router inserted into the request (for example the verified capability token).
pub struct Extension<T>(pub T);

impl<S, T: Clone + Send + Sync + 'static> FromRequest<S> for Extension<T> {
    fn from_request(req: &mut Request, _state: &S) -> std::result::Result<Self, Response> {
        req.parts
            .extensions
            .get::<T>()
            .cloned()
            .map(Extension)
            .ok_or_else(|| error_text(StatusCode::INTERNAL_SERVER_ERROR, "missing request extension"))
    }
}

impl<S> FromRequest<S> for HeaderMap {
    fn from_request(req: &mut Request, _state: &S) -> std::result::Result<Self, Response> {
        Ok(req.headers().clone())
    }
}

// ---------------------------------------------------------------------------
// Handlers and method routing
// ---------------------------------------------------------------------------

/// An async function whose arguments are extractors and whose result is a response.
pub trait Handler<S, T>: Clone + Send + Sync + 'static {
    fn call(self, req: Request, state: S) -> BoxFuture;
}

macro_rules! impl_handler {
    ($($ty:ident $var:ident),*) => {
        #[allow(non_snake_case, unused_mut, unused_variables)]
        impl<S, F, Fut, Res, $($ty),*> Handler<S, ($($ty,)*)> for F
        where
            S: Clone + Send + Sync + 'static,
            F: Fn($($ty),*) -> Fut + Clone + Send + Sync + 'static,
            Fut: Future<Output = Res> + Send + 'static,
            Res: IntoResponse,
            $($ty: FromRequest<S> + Send + 'static,)*
        {
            fn call(self, mut req: Request, state: S) -> BoxFuture {
                Box::pin(async move {
                    $(
                        let $var = match <$ty as FromRequest<S>>::from_request(&mut req, &state) {
                            Ok(value) => value,
                            Err(rejection) => return rejection,
                        };
                    )*
                    self($($var),*).await.into_response()
                })
            }
        }
    };
}

impl_handler!();
impl_handler!(T1 v1);
impl_handler!(T1 v1, T2 v2);
impl_handler!(T1 v1, T2 v2, T3 v3);
impl_handler!(T1 v1, T2 v2, T3 v3, T4 v4);

/// The handlers registered for one path, keyed by method.
pub struct MethodRouter<S> {
    handlers: Vec<(Method, ErasedHandler<S>)>,
}

impl<S> Default for MethodRouter<S> {
    fn default() -> Self {
        Self { handlers: Vec::new() }
    }
}

impl<S: Clone + Send + Sync + 'static> MethodRouter<S> {
    fn on<H, T>(mut self, method: Method, handler: H) -> Self
    where
        H: Handler<S, T>,
    {
        let erased: ErasedHandler<S> = Arc::new(move |req, state| handler.clone().call(req, state));
        self.handlers.push((method, erased));
        self
    }

    pub fn get<H, T>(self, handler: H) -> Self
    where
        H: Handler<S, T>,
    {
        self.on(Method::GET, handler)
    }

    pub fn post<H, T>(self, handler: H) -> Self
    where
        H: Handler<S, T>,
    {
        self.on(Method::POST, handler)
    }

    pub fn put<H, T>(self, handler: H) -> Self
    where
        H: Handler<S, T>,
    {
        self.on(Method::PUT, handler)
    }

    pub fn delete<H, T>(self, handler: H) -> Self
    where
        H: Handler<S, T>,
    {
        self.on(Method::DELETE, handler)
    }
}

/// Start a route with a `GET` handler.
pub fn get<S, H, T>(handler: H) -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
    H: Handler<S, T>,
{
    MethodRouter::default().get(handler)
}

/// Start a route with a `POST` handler.
pub fn post<S, H, T>(handler: H) -> MethodRouter<S>
where
    S: Clone + Send + Sync + 'static,
    H: Handler<S, T>,
{
    MethodRouter::default().post(handler)
}

// ---------------------------------------------------------------------------
// Routing
// ---------------------------------------------------------------------------

enum Segment {
    Literal(String),
    Param,
}

struct Route<S> {
    segments: Vec<Segment>,
    methods: MethodRouter<S>,
}

/// Match `path` against a route pattern, returning the captured parameters.
fn match_path(segments: &[Segment], path: &str) -> Option<Vec<(String, String)>> {
    let parts: Vec<&str> = if path == "/" {
        Vec::new()
    } else {
        path.trim_start_matches('/').split('/').collect()
    };
    if parts.len() != segments.len() {
        return None;
    }
    let mut params = Vec::new();
    for (segment, part) in segments.iter().zip(parts) {
        match segment {
            Segment::Literal(literal) if literal == part => {}
            Segment::Literal(_) => return None,
            Segment::Param => params.push((String::new(), part.to_string())),
        }
    }
    Some(params)
}

/// Parse a route pattern such as `/subjects/:id`.
fn parse_pattern(pattern: &str) -> Vec<Segment> {
    pattern
        .trim_start_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| match s.strip_prefix(':') {
            Some(_) => Segment::Param,
            None => Segment::Literal(s.to_string()),
        })
        .collect()
}

/// Route table under construction. Call [`Router::into_app`] once the state is known.
pub struct Router<S> {
    routes: Vec<Route<S>>,
    guard: Option<Guard<S>>,
}

impl<S> Default for Router<S> {
    fn default() -> Self {
        Self { routes: Vec::new(), guard: None }
    }
}

/// Settings applied when a router becomes an app.
#[derive(Debug, Clone)]
pub struct AppOptions {
    pub cors_origins: Vec<String>,
    pub max_body_size: usize,
}

impl<S: Clone + Send + Sync + 'static> Router<S> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register the methods served at `pattern`.
    pub fn route(mut self, pattern: &str, methods: MethodRouter<S>) -> Self {
        self.routes.push(Route {
            segments: parse_pattern(pattern),
            methods,
        });
        self
    }

    /// Run `guard` before every matched route. An `Err` response is returned instead of
    /// calling the handler. Unmatched paths never reach the guard.
    pub fn guard(
        mut self,
        guard: impl Fn(&mut Request, &S) -> std::result::Result<(), Response> + Send + Sync + 'static,
    ) -> Self {
        self.guard = Some(Arc::new(guard));
        self
    }

    /// Attach the state and options, producing a servable [`App`].
    pub fn into_app(self, state: S, options: AppOptions) -> App<S> {
        App {
            routes: self.routes,
            guard: self.guard,
            state,
            options,
        }
    }
}

/// A router with state attached, ready to serve.
pub struct App<S> {
    routes: Vec<Route<S>>,
    guard: Option<Guard<S>>,
    state: S,
    options: AppOptions,
}

impl<S: Clone + Send + Sync + 'static> App<S> {
    /// Route a request whose body has already been read. Returns the response to send.
    pub async fn dispatch(&self, parts: http::request::Parts, body: Bytes) -> Response {
        let started = Instant::now();
        let method = parts.method.clone();
        let path = parts.uri.path().to_string();
        let origin = parts.headers.get(header::ORIGIN).cloned();

        if method == Method::OPTIONS && parts.headers.contains_key(header::ACCESS_CONTROL_REQUEST_METHOD) {
            let mut response = StatusCode::OK.into_response();
            self.apply_cors(&mut response, origin.as_ref(), Some(&parts.headers));
            return response;
        }

        let mut response = self.route(parts, body).await;
        self.apply_cors(&mut response, origin.as_ref(), None);
        debug!(
            method = %method,
            path = %path,
            status = response.status().as_u16(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "request handled"
        );
        response
    }

    async fn route(&self, parts: http::request::Parts, body: Bytes) -> Response {
        let path = parts.uri.path().to_string();
        let mut path_matched = false;

        for route in &self.routes {
            let Some(params) = match_path(&route.segments, &path) else {
                continue;
            };
            path_matched = true;
            let Some((_, handler)) = route.methods.handlers.iter().find(|(m, _)| *m == parts.method) else {
                continue;
            };

            let mut request = Request { parts, body, params };
            if let Some(guard) = &self.guard {
                if let Err(rejection) = guard(&mut request, &self.state) {
                    return rejection;
                }
            }
            return handler(request, self.state.clone()).await;
        }

        if path_matched {
            error_text(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
        } else {
            error_text(StatusCode::NOT_FOUND, "not found")
        }
    }

    fn apply_cors(&self, response: &mut Response, origin: Option<&HeaderValue>, request_headers: Option<&HeaderMap>) {
        let Some(origin) = origin else {
            return;
        };
        let allowed = self
            .options
            .cors_origins
            .iter()
            .any(|allowed| allowed.as_bytes() == origin.as_bytes());
        if !allowed {
            return;
        }
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            HeaderValue::from_static("true"),
        );
        headers.append(header::VARY, HeaderValue::from_static("origin"));
        if let Some(request_headers) = request_headers {
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET,POST,PUT,DELETE,OPTIONS"),
            );
            if let Some(requested) = request_headers.get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
                headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested.clone());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Serving
// ---------------------------------------------------------------------------

/// Read the whole request body, failing if it exceeds `limit` bytes.
async fn read_body(body: Incoming, limit: usize) -> std::result::Result<Bytes, Response> {
    match Limited::new(body, limit).collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(_) => Err(error_text(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!("request body is unreadable or larger than {limit} bytes"),
        )),
    }
}

/// Accept connections on `addr` and serve `app` over HTTP/1.1 until the process exits.
pub async fn serve_app<S>(addr: &str, app: App<S>) -> Result<()>
where
    S: Clone + Send + Sync + 'static,
{
    let app = Arc::new(app);
    let listener = TcpListener::bind(addr).await?;
    info!("API server listening on {}", listener.local_addr()?);

    loop {
        let (stream, peer): (tokio::net::TcpStream, SocketAddr) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                warn!("accept failed: {e}");
                continue;
            }
        };
        let app = Arc::clone(&app);
        tokio::spawn(async move {
            let service = service_fn(move |request: http::Request<Incoming>| {
                let app = Arc::clone(&app);
                async move {
                    let max = app.options.max_body_size;
                    let (parts, body) = request.into_parts();
                    let response = match read_body(body, max).await {
                        Ok(bytes) => app.dispatch(parts, bytes).await,
                        Err(rejection) => rejection,
                    };
                    Ok::<_, Infallible>(response)
                }
            });
            if let Err(e) = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .await
            {
                debug!("connection from {peer} closed with error: {e}");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ok_text() -> &'static str {
        "ok"
    }

    async fn echo_id(Path(id): Path<String>) -> String {
        id
    }

    async fn pair(Path((a, b)): Path<(String, String)>) -> String {
        format!("{a}/{b}")
    }

    async fn post_json(Json(value): Json<serde_json::Value>) -> Json<serde_json::Value> {
        Json(value)
    }

    async fn query_echo(Query(q): Query<std::collections::HashMap<String, String>>) -> Json<serde_json::Value> {
        Json(serde_json::json!(q))
    }

    fn options() -> AppOptions {
        AppOptions {
            cors_origins: vec!["http://localhost:3000".to_string()],
            max_body_size: 1024,
        }
    }

    fn app() -> App<()> {
        Router::new()
            .route("/health", get(ok_text))
            .route("/items/:id", get(echo_id))
            .route("/pairs/:a/:b", get(pair))
            .route("/json", post(post_json))
            .route("/query", get(query_echo))
            .into_app((), options())
    }

    fn parts(method: Method, uri: &str) -> http::request::Parts {
        http::Request::builder().method(method).uri(uri).body(()).unwrap().into_parts().0
    }

    fn json_parts(uri: &str) -> http::request::Parts {
        let mut p = parts(Method::POST, uri);
        p.headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        p
    }

    async fn body_string(response: Response) -> String {
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn static_route_responds() {
        let response = app().dispatch(parts(Method::GET, "/health"), Bytes::new()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_string(response).await, "ok");
    }

    #[tokio::test]
    async fn single_path_parameter_is_extracted() {
        let response = app().dispatch(parts(Method::GET, "/items/abc"), Bytes::new()).await;
        assert_eq!(body_string(response).await, "abc");
    }

    #[tokio::test]
    async fn two_path_parameters_are_extracted_in_order() {
        let response = app().dispatch(parts(Method::GET, "/pairs/x/y"), Bytes::new()).await;
        assert_eq!(body_string(response).await, "x/y");
    }

    #[tokio::test]
    async fn unknown_path_is_404_and_wrong_method_is_405() {
        let missing = app().dispatch(parts(Method::GET, "/nope"), Bytes::new()).await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        let wrong = app().dispatch(parts(Method::POST, "/health"), Bytes::new()).await;
        assert_eq!(wrong.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn json_body_round_trips() {
        let response = app()
            .dispatch(json_parts("/json"), Bytes::from_static(br#"{"a":1}"#))
            .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body_string(response).await, r#"{"a":1}"#);
    }

    #[tokio::test]
    async fn json_body_without_content_type_is_rejected() {
        let response = app()
            .dispatch(parts(Method::POST, "/json"), Bytes::from_static(br#"{"a":1}"#))
            .await;
        assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn malformed_json_is_400() {
        let response = app().dispatch(json_parts("/json"), Bytes::from_static(b"{")).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn query_parameters_are_decoded() {
        let response = app().dispatch(parts(Method::GET, "/query?a=1&b=two"), Bytes::new()).await;
        let body: serde_json::Value = serde_json::from_str(&body_string(response).await).unwrap();
        assert_eq!(body["a"], "1");
        assert_eq!(body["b"], "two");
    }

    #[tokio::test]
    async fn guard_blocks_matched_routes_only() {
        let guarded = Router::new()
            .route("/health", get(ok_text))
            .guard(|_req, _state: &()| Err(error_text(StatusCode::UNAUTHORIZED, "no")))
            .into_app((), options());

        let blocked = guarded.dispatch(parts(Method::GET, "/health"), Bytes::new()).await;
        assert_eq!(blocked.status(), StatusCode::UNAUTHORIZED);

        let unmatched = guarded.dispatch(parts(Method::GET, "/other"), Bytes::new()).await;
        assert_eq!(unmatched.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn cors_reflects_only_configured_origins() {
        let mut allowed = parts(Method::GET, "/health");
        allowed.headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost:3000"));
        let response = app().dispatch(allowed, Bytes::new()).await;
        assert_eq!(
            response.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(),
            "http://localhost:3000"
        );

        let mut other = parts(Method::GET, "/health");
        other.headers.insert(header::ORIGIN, HeaderValue::from_static("http://evil.example"));
        let response = app().dispatch(other, Bytes::new()).await;
        assert!(response.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    }

    /// Serve the app on a real socket and check status, body and a 404 over HTTP/1.1.
    #[tokio::test]
    async fn serves_requests_over_tcp() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = probe.local_addr().unwrap().to_string();
        drop(probe);

        let server_addr = addr.clone();
        tokio::spawn(async move {
            let _ = serve_app(&server_addr, app()).await;
        });

        async fn send(addr: &str, request: &str) -> String {
            for _ in 0..50 {
                if let Ok(mut stream) = tokio::net::TcpStream::connect(addr).await {
                    stream.write_all(request.as_bytes()).await.unwrap();
                    let mut buf = Vec::new();
                    stream.read_to_end(&mut buf).await.unwrap();
                    return String::from_utf8_lossy(&buf).into_owned();
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("server did not start on {addr}");
        }

        let ok = send(&addr, "GET /items/abc HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await;
        assert!(ok.starts_with("HTTP/1.1 200"), "unexpected response: {ok}");
        assert!(ok.ends_with("abc"), "unexpected body: {ok}");

        let missing = send(&addr, "GET /nope HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await;
        assert!(missing.starts_with("HTTP/1.1 404"), "unexpected response: {missing}");
    }

    #[tokio::test]
    async fn preflight_is_answered_for_allowed_origin() {
        let mut preflight = parts(Method::OPTIONS, "/health");
        preflight.headers.insert(header::ORIGIN, HeaderValue::from_static("http://localhost:3000"));
        preflight
            .headers
            .insert(header::ACCESS_CONTROL_REQUEST_METHOD, HeaderValue::from_static("GET"));
        let response = app().dispatch(preflight, Bytes::new()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::ACCESS_CONTROL_ALLOW_METHODS).is_some());
    }
}

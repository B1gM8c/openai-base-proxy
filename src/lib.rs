use std::collections::HashSet;
use std::env;
use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::ws::{
    CloseFrame as AxumCloseFrame, Message as AxumMessage, WebSocket, WebSocketUpgrade,
};
use axum::http::{HeaderMap, HeaderName, Method, Response, StatusCode, Uri, header};
use axum::response::IntoResponse;
use axum::routing::get;
use futures_util::StreamExt;
use futures_util::{SinkExt, stream::SplitSink};
use thiserror::Error;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as TungsteniteMessage;
use tokio_tungstenite::tungstenite::handshake::{client::generate_key, derive_accept_key};
use tokio_tungstenite::tungstenite::protocol::frame::{
    CloseFrame as TungsteniteCloseFrame, coding::CloseCode as TungsteniteCloseCode,
};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use url::Url;

const DEFAULT_UPSTREAM_BASE_URL: &str = "https://api.openai.com";
const DEFAULT_BIND_ADDR: &str = "0.0.0.0:3000";
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 30;
const X_PROXY_TOKEN: &str = "x-proxy-token";
const CLOSE_INTERNAL_ERROR: u16 = 1011;
const MAX_WEBSOCKET_MESSAGE_BYTES: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyConfig {
    pub upstream_base_url: String,
    pub bind_addr: SocketAddr,
    pub connect_timeout: Duration,
    pub proxy_token: Option<String>,
}

impl ProxyConfig {
    pub fn new(upstream_base_url: impl AsRef<str>) -> Result<Self, ConfigError> {
        Ok(Self {
            upstream_base_url: normalize_upstream_base_url(upstream_base_url.as_ref())?,
            bind_addr: DEFAULT_BIND_ADDR
                .parse()
                .map_err(|_| ConfigError::InvalidBindAddress(DEFAULT_BIND_ADDR.to_owned()))?,
            connect_timeout: Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            proxy_token: None,
        })
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        let upstream_base_url = env::var("UPSTREAM_BASE_URL")
            .or_else(|_| env::var("OPENAI_BASE_URL"))
            .unwrap_or_else(|_| DEFAULT_UPSTREAM_BASE_URL.to_owned());
        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| DEFAULT_BIND_ADDR.to_owned());
        let connect_timeout_secs = env::var("CONNECT_TIMEOUT_SECS")
            .ok()
            .map(|raw| {
                raw.parse::<u64>()
                    .map_err(|_| ConfigError::InvalidConnectTimeout(raw.clone()))
                    .and_then(|secs| {
                        if secs == 0 {
                            Err(ConfigError::InvalidConnectTimeout(raw))
                        } else {
                            Ok(secs)
                        }
                    })
            })
            .transpose()?
            .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS);

        Ok(Self {
            upstream_base_url: normalize_upstream_base_url(&upstream_base_url)?,
            bind_addr: bind_addr
                .parse()
                .map_err(|_| ConfigError::InvalidBindAddress(bind_addr.clone()))?,
            connect_timeout: Duration::from_secs(connect_timeout_secs),
            proxy_token: env::var("PROXY_TOKEN")
                .or_else(|_| env::var("OPENAI_PROXY_TOKEN"))
                .ok()
                .filter(|token| !token.is_empty()),
        })
    }
}

#[derive(Clone)]
pub struct AppState {
    client: reqwest::Client,
    websocket_client: reqwest::Client,
    config: ProxyConfig,
}

impl AppState {
    pub fn new(config: ProxyConfig) -> Result<Self, ConfigError> {
        let client_builder = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_gzip()
                .no_brotli()
                .no_zstd()
                .no_deflate()
                .connect_timeout(config.connect_timeout)
        };
        let client = client_builder()
            .build()
            .map_err(ConfigError::BuildHttpClient)?;
        // RFC 6455 Upgrade requires HTTP/1.1 even when the server advertises h2 via ALPN.
        let websocket_client = client_builder()
            .http1_only()
            .build()
            .map_err(ConfigError::BuildHttpClient)?;
        Ok(Self {
            client,
            websocket_client,
            config,
        })
    }

    pub fn config(&self) -> &ProxyConfig {
        &self.config
    }
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/__healthz", get(healthz))
        .route("/docs", get(scalar_docs))
        .route("/scalar", get(scalar_docs))
        .route("/openapi.json", get(openapi_json))
        .fallback(proxy)
        .with_state(state)
}

pub async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, "ok\n")
}

pub async fn scalar_docs() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        SCALAR_DOCS_HTML,
    )
}

pub async fn openapi_json() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        OPENAPI_JSON,
    )
}

pub async fn proxy(
    State(state): State<AppState>,
    maybe_websocket: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response<Body> {
    if is_websocket_request(&headers) {
        let Ok(websocket) = maybe_websocket else {
            return proxy_error(
                StatusCode::BAD_REQUEST,
                "invalid_websocket_upgrade",
                "invalid websocket upgrade request",
            );
        };

        return proxy_websocket(state, websocket, method, uri, headers).await;
    }

    proxy_http(state, method, uri, headers, body).await
}

const SCALAR_DOCS_HTML: &str = r#"<!doctype html>
<html lang="en">
  <head>
    <title>OpenAI Base Proxy API Reference</title>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <style>
      body { margin: 0; }
      #app { min-height: 100vh; }
    </style>
  </head>
  <body>
    <div id="app"></div>
    <script src="https://cdn.jsdelivr.net/npm/@scalar/api-reference"></script>
    <script>
      Scalar.createApiReference('#app', {
        url: '/openapi.json',
        theme: 'default',
        layout: 'modern',
        defaultHttpClient: { target: 'shell', client: 'curl' },
        persistAuth: false,
        hideClientButton: false,
      })
    </script>
  </body>
</html>
"#;

const OPENAPI_JSON: &str = include_str!("openapi.json");

async fn proxy_http(
    state: AppState,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response<Body> {
    if !proxy_token_is_valid(&state.config, &headers) {
        return proxy_error(
            StatusCode::UNAUTHORIZED,
            "proxy_auth_required",
            "proxy authentication is required",
        );
    }

    let upstream_url = match build_upstream_url(&state.config, &uri) {
        Ok(url) => url,
        Err(_) => {
            return proxy_error(
                StatusCode::BAD_GATEWAY,
                "invalid_upstream_url",
                "proxy could not build upstream URL",
            );
        }
    };

    let method = match to_reqwest_method(&method) {
        Ok(method) => method,
        Err(_) => {
            return proxy_error(
                StatusCode::BAD_REQUEST,
                "invalid_method",
                "request method is not supported",
            );
        }
    };

    let request_stream = body
        .into_data_stream()
        .map(|chunk| chunk.map_err(std::io::Error::other));

    let upstream_response = state
        .client
        .request(method, upstream_url)
        .headers(filter_request_headers(&headers))
        .body(reqwest::Body::wrap_stream(request_stream))
        .send()
        .await;

    let upstream_response = match upstream_response {
        Ok(response) => response,
        Err(error) if error.is_timeout() => {
            return proxy_error(
                StatusCode::GATEWAY_TIMEOUT,
                "upstream_timeout",
                "upstream request timed out",
            );
        }
        Err(_) => {
            return proxy_error(
                StatusCode::BAD_GATEWAY,
                "upstream_connect_error",
                "upstream request failed",
            );
        }
    };

    let status = StatusCode::from_u16(upstream_response.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let headers = filter_response_headers(upstream_response.headers());
    let response_stream = upstream_response
        .bytes_stream()
        .map(|chunk| chunk.map_err(std::io::Error::other));

    build_response(status, headers, Body::from_stream(response_stream))
}

async fn proxy_websocket(
    state: AppState,
    websocket: WebSocketUpgrade,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response<Body> {
    if method != Method::GET {
        return proxy_error(
            StatusCode::METHOD_NOT_ALLOWED,
            "invalid_websocket_method",
            "websocket requests must use GET",
        );
    }

    if !is_supported_openai_websocket_path(&uri) {
        return proxy_error(
            StatusCode::BAD_REQUEST,
            "unsupported_websocket_path",
            "websocket proxying is limited to OpenAI /v1 API paths",
        );
    }

    if !proxy_token_is_valid(&state.config, &headers) {
        return proxy_error(
            StatusCode::UNAUTHORIZED,
            "proxy_auth_required",
            "proxy authentication is required",
        );
    }

    let upstream_url = match build_upstream_url(&state.config, &uri) {
        Ok(url) => url,
        Err(_) => {
            return proxy_error(
                StatusCode::BAD_GATEWAY,
                "invalid_upstream_url",
                "proxy could not build upstream websocket URL",
            );
        }
    };

    let forwarded = filter_websocket_handshake_headers(&headers, HeaderDirection::Request);
    let key = generate_key();
    let opening = state
        .websocket_client
        .get(upstream_url)
        .headers(forwarded.clone())
        .header(header::CONNECTION, "Upgrade")
        .header(header::UPGRADE, "websocket")
        .header(header::SEC_WEBSOCKET_VERSION, "13")
        .header(header::SEC_WEBSOCKET_KEY, &key)
        .send();

    let upstream_response = match timeout(state.config.connect_timeout, opening).await {
        Ok(Ok(response)) => response,
        Ok(Err(err)) if !err.is_timeout() => return websocket_connect_error(),
        _ => {
            return proxy_error(
                StatusCode::GATEWAY_TIMEOUT,
                "upstream_timeout",
                "upstream websocket connection timed out",
            );
        }
    };
    if upstream_response.status() != StatusCode::SWITCHING_PROTOCOLS {
        // The server declined the upgrade. Keep its HTTP decoder attached until EOF.
        let status = upstream_response.status();
        let headers = filter_response_headers(upstream_response.headers());
        return build_response(
            status,
            headers,
            Body::new(reqwest::Body::from(upstream_response)),
        );
    }
    if !valid_websocket_accept(upstream_response.headers(), &key, &forwarded) {
        return websocket_connect_error();
    }
    // Large Base64 media events can arrive as a single frame on either leg.
    let mut websocket = websocket
        .max_message_size(MAX_WEBSOCKET_MESSAGE_BYTES)
        .max_frame_size(MAX_WEBSOCKET_MESSAGE_BYTES);
    let upstream_config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WEBSOCKET_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_WEBSOCKET_MESSAGE_BYTES));
    let mut metadata =
        filter_websocket_handshake_headers(upstream_response.headers(), HeaderDirection::Response);
    metadata.remove(header::SEC_WEBSOCKET_PROTOCOL);
    if let Some(protocol) = upstream_response
        .headers()
        .get(header::SEC_WEBSOCKET_PROTOCOL)
    {
        websocket.set_selected_protocol(protocol.clone());
    }

    let Ok(upgraded) = upstream_response.upgrade().await else {
        return websocket_connect_error();
    };
    let upstream_websocket =
        WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(upstream_config)).await;
    let mut response = websocket.on_upgrade(move |client_websocket| async move {
        bridge_websockets(client_websocket, upstream_websocket).await;
    });
    response.headers_mut().extend(metadata);
    response
}

pub fn build_upstream_url(config: &ProxyConfig, uri: &Uri) -> Result<String, ProxyError> {
    let path_and_query = uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");

    if !path_and_query.starts_with('/') {
        return Err(ProxyError::InvalidPathAndQuery);
    }

    // SDK base URLs may already include the version segment sent by the client.
    let upstream_includes_v1 = config
        .upstream_base_url
        .split_once("://")
        .is_some_and(|(_, host_and_path)| host_and_path.ends_with("/v1"));
    let suffix = if upstream_includes_v1 && (uri.path() == "/v1" || uri.path().starts_with("/v1/"))
    {
        &path_and_query["/v1".len()..]
    } else {
        path_and_query
    };
    Ok(format!("{}{suffix}", config.upstream_base_url))
}

pub fn build_upstream_websocket_url(config: &ProxyConfig, uri: &Uri) -> Result<String, ProxyError> {
    let upstream_url = build_upstream_url(config, uri)?;
    let url = match upstream_url.strip_prefix("https://") {
        Some(rest) => format!("wss://{rest}"),
        None => match upstream_url.strip_prefix("http://") {
            Some(rest) => format!("ws://{rest}"),
            None => return Err(ProxyError::InvalidWebSocketBaseUrl),
        },
    };

    Ok(url)
}

pub fn filter_request_headers(headers: &HeaderMap) -> HeaderMap {
    filter_headers(headers, HeaderDirection::Request)
}

pub fn filter_response_headers(headers: &HeaderMap) -> HeaderMap {
    filter_headers(headers, HeaderDirection::Response)
}

#[derive(Copy, Clone)]
enum HeaderDirection {
    Request,
    Response,
}

fn filter_headers(headers: &HeaderMap, direction: HeaderDirection) -> HeaderMap {
    let connection_headers = connection_header_names(headers);
    let mut filtered = HeaderMap::new();

    for (name, value) in headers {
        if should_filter_header(name, direction, &connection_headers) {
            continue;
        }
        filtered.append(name.clone(), value.clone());
    }

    filtered
}

fn should_filter_header(
    name: &HeaderName,
    direction: HeaderDirection,
    connection_headers: &HashSet<HeaderName>,
) -> bool {
    connection_headers.contains(name)
        || name == header::CONNECTION
        || name.as_str().eq_ignore_ascii_case("keep-alive")
        || name == header::PROXY_AUTHENTICATE
        || name == header::PROXY_AUTHORIZATION
        || name == header::TE
        || name == header::TRAILER
        || name == header::TRANSFER_ENCODING
        || name == header::UPGRADE
        || name.as_str().eq_ignore_ascii_case("proxy-connection")
        || name
            .as_str()
            .eq_ignore_ascii_case("proxy-authentication-info")
        || name.as_str().eq_ignore_ascii_case("trailers")
        || name.as_str().eq_ignore_ascii_case(X_PROXY_TOKEN)
        || matches!(direction, HeaderDirection::Request) && name == header::HOST
        || name == header::CONTENT_LENGTH
}

fn filter_websocket_handshake_headers(
    headers: &HeaderMap,
    direction: HeaderDirection,
) -> HeaderMap {
    let mut filtered = filter_headers(headers, direction);
    for name in [
        "sec-websocket-accept",
        "sec-websocket-extensions",
        "sec-websocket-key",
        "sec-websocket-version",
    ] {
        filtered.remove(name);
    }
    filtered
}

fn connection_header_names(headers: &HeaderMap) -> HashSet<HeaderName> {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
        .collect()
}

fn proxy_token_is_valid(config: &ProxyConfig, headers: &HeaderMap) -> bool {
    let Some(expected_token) = &config.proxy_token else {
        return true;
    };

    headers
        .get(X_PROXY_TOKEN)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|actual_token| actual_token == expected_token)
}

fn is_websocket_request(headers: &HeaderMap) -> bool {
    let has_upgrade = headers
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));

    let has_connection_upgrade = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|value| value.trim().eq_ignore_ascii_case("upgrade"));

    has_upgrade && has_connection_upgrade
}

fn is_supported_openai_websocket_path(uri: &Uri) -> bool {
    uri.path().starts_with("/v1/")
}

fn valid_websocket_accept(response: &HeaderMap, key: &str, offer: &HeaderMap) -> bool {
    // Extensions are removed from the offer because each hop has its own frame codec.
    if !is_websocket_request(response) || response.contains_key(header::SEC_WEBSOCKET_EXTENSIONS) {
        return false;
    }
    let mut accepts = response.get_all(header::SEC_WEBSOCKET_ACCEPT).iter();
    let expected = derive_accept_key(key.as_bytes());
    if accepts.next().map(|value| value.as_bytes()) != Some(expected.as_bytes())
        || accepts.next().is_some()
    {
        return false;
    }
    let mut selected = response.get_all(header::SEC_WEBSOCKET_PROTOCOL).iter();
    let Some(protocol) = selected.next() else {
        return true;
    };
    selected.next().is_none()
        && offer
            .get_all(header::SEC_WEBSOCKET_PROTOCOL)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|value| !value.trim().is_empty() && value.trim().as_bytes() == protocol.as_bytes())
}

async fn bridge_websockets(
    client_websocket: WebSocket,
    upstream_websocket: WebSocketStream<reqwest::Upgraded>,
) {
    let (mut client_sender, mut client_receiver) = client_websocket.split();
    let (mut upstream_sender, mut upstream_receiver) = upstream_websocket.split();

    loop {
        tokio::select! {
            client_message = client_receiver.next() => {
                match client_message {
                    Some(Ok(message)) => {
                        let is_close = matches!(message, AxumMessage::Close(_));
                        if let Err(error) = upstream_sender.send(axum_to_tungstenite_message(message)).await {
                            tracing::debug!(%error, "failed to forward websocket message to upstream");
                            close_axum_sender(&mut client_sender, CLOSE_INTERNAL_ERROR, "upstream websocket write failed").await;
                            break;
                        }
                        if is_close {
                            break;
                        }
                    }
                    Some(Err(error)) => {
                        tracing::debug!(%error, "failed to read websocket message from client");
                        let _ = upstream_sender
                            .send(TungsteniteMessage::Close(Some(TungsteniteCloseFrame {
                                code: TungsteniteCloseCode::Error,
                                reason: "client websocket read failed".into(),
                            })))
                            .await;
                        break;
                    }
                    None => break,
                }
            }
            upstream_message = upstream_receiver.next() => {
                match upstream_message {
                    Some(Ok(message)) => {
                        if matches!(message, TungsteniteMessage::Frame(_)) {
                            continue;
                        }
                        let is_close = matches!(message, TungsteniteMessage::Close(_));
                        if let Err(error) = client_sender.send(tungstenite_to_axum_message(message)).await {
                            tracing::debug!(%error, "failed to forward websocket message to client");
                            let _ = upstream_sender
                                .send(TungsteniteMessage::Close(Some(TungsteniteCloseFrame {
                                    code: TungsteniteCloseCode::Error,
                                    reason: "client websocket write failed".into(),
                                })))
                                .await;
                            break;
                        }
                        if is_close {
                            break;
                        }
                    }
                    Some(Err(error)) => {
                        tracing::debug!(%error, "failed to read websocket message from upstream");
                        close_axum_sender(&mut client_sender, CLOSE_INTERNAL_ERROR, "upstream websocket read failed").await;
                        break;
                    }
                    None => break,
                }
            }
        }
    }
}

fn axum_to_tungstenite_message(message: AxumMessage) -> TungsteniteMessage {
    match message {
        AxumMessage::Text(text) => TungsteniteMessage::Text(text.to_string().into()),
        AxumMessage::Binary(bytes) => TungsteniteMessage::Binary(bytes),
        AxumMessage::Ping(bytes) => TungsteniteMessage::Ping(bytes),
        AxumMessage::Pong(bytes) => TungsteniteMessage::Pong(bytes),
        AxumMessage::Close(frame) => {
            TungsteniteMessage::Close(frame.map(|frame| TungsteniteCloseFrame {
                code: TungsteniteCloseCode::from(frame.code),
                reason: frame.reason.to_string().into(),
            }))
        }
    }
}

fn tungstenite_to_axum_message(message: TungsteniteMessage) -> AxumMessage {
    match message {
        TungsteniteMessage::Text(text) => AxumMessage::Text(text.to_string().into()),
        TungsteniteMessage::Binary(bytes) => AxumMessage::Binary(bytes),
        TungsteniteMessage::Ping(bytes) => AxumMessage::Ping(bytes),
        TungsteniteMessage::Pong(bytes) => AxumMessage::Pong(bytes),
        TungsteniteMessage::Close(frame) => AxumMessage::Close(frame.map(|frame| AxumCloseFrame {
            code: u16::from(frame.code),
            reason: frame.reason.to_string().into(),
        })),
        TungsteniteMessage::Frame(_) => AxumMessage::Close(Some(AxumCloseFrame {
            code: CLOSE_INTERNAL_ERROR,
            reason: "unexpected websocket frame".into(),
        })),
    }
}

async fn close_axum_sender(
    client_sender: &mut SplitSink<WebSocket, AxumMessage>,
    code: u16,
    reason: &'static str,
) {
    let _ = client_sender
        .send(AxumMessage::Close(Some(AxumCloseFrame {
            code,
            reason: reason.into(),
        })))
        .await;
}

fn normalize_upstream_base_url(raw: &str) -> Result<String, ConfigError> {
    let url = Url::parse(raw).map_err(ConfigError::InvalidUpstreamBaseUrl)?;

    if url.query().is_some() || url.fragment().is_some() {
        return Err(ConfigError::UpstreamBaseUrlCannotContainQueryOrFragment);
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(ConfigError::UpstreamBaseUrlCannotContainCredentials);
    }

    match url.scheme() {
        "https" => {}
        "http" if is_loopback_host(url.host_str()) => {}
        scheme => return Err(ConfigError::UnsupportedUpstreamScheme(scheme.to_owned())),
    }

    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn is_loopback_host(host: Option<&str>) -> bool {
    matches!(host, Some("localhost") | Some("127.0.0.1") | Some("[::1]"))
}

fn to_reqwest_method(method: &Method) -> Result<reqwest::Method, ()> {
    reqwest::Method::from_bytes(method.as_str().as_bytes()).map_err(|_| ())
}

fn build_response(status: StatusCode, headers: HeaderMap, body: Body) -> Response<Body> {
    let mut builder = Response::builder().status(status);
    if let Some(response_headers) = builder.headers_mut() {
        *response_headers = headers;
    }

    builder.body(body).unwrap_or_else(|_| {
        proxy_error(
            StatusCode::BAD_GATEWAY,
            "response_build_error",
            "proxy failed to build response",
        )
    })
}

fn websocket_connect_error() -> Response<Body> {
    proxy_error(
        StatusCode::BAD_GATEWAY,
        "upstream_websocket_connect_error",
        "upstream websocket connection failed",
    )
}

fn proxy_error(status: StatusCode, code: &str, message: &str) -> Response<Body> {
    let body =
        format!(r#"{{"error":{{"type":"proxy_error","code":"{code}","message":"{message}"}}}}"#);

    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("invalid upstream base URL: {0}")]
    InvalidUpstreamBaseUrl(url::ParseError),
    #[error("upstream base URL must use https, or http for localhost tests")]
    UnsupportedUpstreamScheme(String),
    #[error("upstream base URL must not contain query or fragment")]
    UpstreamBaseUrlCannotContainQueryOrFragment,
    #[error("upstream base URL must not contain credentials")]
    UpstreamBaseUrlCannotContainCredentials,
    #[error("invalid bind address: {0}")]
    InvalidBindAddress(String),
    #[error("CONNECT_TIMEOUT_SECS must be a positive integer, got {0}")]
    InvalidConnectTimeout(String),
    #[error("failed to build HTTP client: {0}")]
    BuildHttpClient(reqwest::Error),
}

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("request URI does not contain an origin-form path and query")]
    InvalidPathAndQuery,
    #[error("upstream base URL cannot be mapped to a websocket URL")]
    InvalidWebSocketBaseUrl,
}

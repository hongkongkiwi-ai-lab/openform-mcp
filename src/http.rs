use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;
use url::{Host, Url};

use crate::mcp::{handle_json_rpc, AppContext, SERVER_NAME, SERVER_VERSION};

/// Maximum HTTP request body size for `/mcp` (2 MiB).
pub const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct HttpSecurityConfig {
    pub allowed_origins: Vec<String>,
    pub allow_any_origin: bool,
    pub allowed_hosts: Vec<String>,
    pub enforce_loopback_host: bool,
}

impl Default for HttpSecurityConfig {
    fn default() -> Self {
        Self {
            allowed_origins: Vec::new(),
            allow_any_origin: false,
            allowed_hosts: Vec::new(),
            enforce_loopback_host: true,
        }
    }
}

#[derive(Clone)]
struct HttpState {
    ctx: Arc<AppContext>,
    api_key: Option<String>,
    security: HttpSecurityConfig,
}

/// Returns true if `host` refers to a loopback address (`localhost`, `127.0.0.0/8`, `::1`).
pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    if unbracketed.eq_ignore_ascii_case("localhost") {
        return true;
    }
    unbracketed
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Refuses non-loopback HTTP binds without an API key unless explicitly opted in.
pub fn validate_bind_auth(
    host: &str,
    api_key: Option<&str>,
    allow_unauthenticated: bool,
) -> Result<(), String> {
    let has_key = api_key.map(str::trim).filter(|s| !s.is_empty()).is_some();
    if !is_loopback_host(host) && !has_key && !allow_unauthenticated {
        return Err(format!(
            "Refusing to bind unauthenticated HTTP server on non-loopback host '{host}'. \
             Set --api-key / MCP_API_KEY, bind to 127.0.0.1, or pass --allow-unauthenticated / MCP_ALLOW_UNAUTHENTICATED=1."
        ));
    }
    Ok(())
}

/// Validates the `Origin` header against DNS rebinding / cross-origin browser requests.
/// Absent `Origin` is allowed (non-browser MCP clients).
pub fn is_valid_origin(
    headers: &HeaderMap,
    allowed_origins: &[String],
    allow_any_origin: bool,
) -> bool {
    let Some(raw) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin_str) = raw.to_str() else {
        return false;
    };
    let origin = origin_str.trim();
    if origin.is_empty() || origin.eq_ignore_ascii_case("null") {
        return false;
    }
    if allow_any_origin {
        return true;
    }

    let normalized = origin.trim_end_matches('/');
    if allowed_origins.iter().any(|allowed| {
        allowed
            .trim()
            .trim_end_matches('/')
            .eq_ignore_ascii_case(normalized)
    }) {
        return true;
    }

    let Ok(parsed) = Url::parse(origin) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !(parsed.path().is_empty() || parsed.path() == "/")
    {
        return false;
    }

    match parsed.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// Validates the `Host` header against DNS rebinding attacks.
pub fn is_valid_host(
    headers: &HeaderMap,
    allowed_hosts: &[String],
    enforce_loopback_host: bool,
) -> bool {
    let Some(raw) = headers.get(header::HOST) else {
        return true;
    };
    let Ok(host_str) = raw.to_str() else {
        return false;
    };
    let host_trimmed = host_str.trim();
    if host_trimmed.is_empty()
        || host_trimmed
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '@' || c == '\\')
    {
        return false;
    }

    let hostname = if let Some(rest) = host_trimmed.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        let ip_part = &rest[..end];
        let after = &rest[end + 1..];
        if !after.is_empty() {
            let Some(port_str) = after.strip_prefix(':') else {
                return false;
            };
            if port_str.parse::<u16>().is_err() {
                return false;
            }
        }
        ip_part
    } else if let Some((h, port_str)) = host_trimmed.rsplit_once(':') {
        if h.contains(':') || h.is_empty() || port_str.parse::<u16>().is_err() {
            return false;
        }
        h
    } else {
        host_trimmed
    };

    if !enforce_loopback_host && allowed_hosts.is_empty() {
        return true;
    }
    if is_loopback_host(hostname) {
        return true;
    }
    allowed_hosts.iter().any(|allowed| {
        let a = allowed.trim();
        !a.is_empty() && (a.eq_ignore_ascii_case(hostname) || a.eq_ignore_ascii_case(host_trimmed))
    })
}

async fn origin_and_host_guard(
    State(state): State<HttpState>,
    req: Request,
    next: Next,
) -> Response {
    if !is_valid_origin(
        req.headers(),
        &state.security.allowed_origins,
        state.security.allow_any_origin,
    ) {
        return (
            StatusCode::FORBIDDEN,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": -32003,
                    "message": "Forbidden: Origin header not allowed"
                }
            })),
        )
            .into_response();
    }

    if !is_valid_host(
        req.headers(),
        &state.security.allowed_hosts,
        state.security.enforce_loopback_host,
    ) {
        return (
            StatusCode::FORBIDDEN,
            [(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))],
            Json(json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": -32003,
                    "message": "Forbidden: Host header not allowed"
                }
            })),
        )
            .into_response();
    }

    next.run(req).await
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn check_auth(headers: &HeaderMap, expected_key: Option<&str>) -> Result<(), Response> {
    let Some(expected) = expected_key.filter(|k| !k.is_empty()) else {
        return Ok(());
    };

    if let Some(auth_val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(token) = auth_val
            .strip_prefix("Bearer ")
            .or_else(|| auth_val.strip_prefix("bearer "))
        {
            if constant_time_eq(token.trim().as_bytes(), expected.as_bytes()) {
                return Ok(());
            }
        }
    }

    if let Some(api_key_val) = headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
        if constant_time_eq(api_key_val.trim().as_bytes(), expected.as_bytes()) {
            return Ok(());
        }
    }

    Err((
        StatusCode::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Bearer")],
        Json(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": {
                "code": -32001,
                "message": "Unauthorized: valid Bearer token or X-API-Key header required"
            }
        })),
    )
        .into_response())
}

async fn health_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        Json(json!({
            "status": "ok",
            "server": SERVER_NAME,
            "version": SERVER_VERSION
        })),
    )
}

async fn mcp_post_handler(
    State(state): State<HttpState>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Err(resp) = check_auth(&headers, state.api_key.as_deref()) {
        return resp;
    }

    match handle_json_rpc(&state.ctx, &body).await {
        Some(resp_json) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            resp_json,
        )
            .into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

async fn mcp_get_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_auth(&headers, state.api_key.as_deref()) {
        return resp;
    }
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(header::ALLOW, "POST, DELETE")],
        Json(json!({
            "error": "Method Not Allowed: send JSON-RPC requests via POST /mcp"
        })),
    )
        .into_response()
}

async fn mcp_delete_handler(State(state): State<HttpState>, headers: HeaderMap) -> Response {
    if let Err(resp) = check_auth(&headers, state.api_key.as_deref()) {
        return resp;
    }
    StatusCode::OK.into_response()
}

/// Builds the Axum router for Streamable HTTP MCP hosting (`/mcp` and `/health`).
pub fn build_router(ctx: Arc<AppContext>, api_key: Option<String>) -> Router {
    build_router_with_config(ctx, api_key, HttpSecurityConfig::default())
}

/// Builds the Axum router with explicit `Origin`/`Host` security configuration.
pub fn build_router_with_config(
    ctx: Arc<AppContext>,
    api_key: Option<String>,
    security: HttpSecurityConfig,
) -> Router {
    let state = HttpState {
        ctx,
        api_key: api_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        security,
    };
    let mcp_routes = Router::new()
        .route(
            "/mcp",
            post(mcp_post_handler)
                .get(mcp_get_handler)
                .delete(mcp_delete_handler),
        )
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            origin_and_host_guard,
        ))
        .with_state(state);

    Router::new()
        .route("/health", get(health_handler))
        .merge(mcp_routes)
}

fn parse_csv_env(name: &str) -> Vec<String> {
    std::env::var(name)
        .ok()
        .map(|v| {
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn parse_bool_env(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                let _ = sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

/// Starts the Streamable HTTP MCP server on `host:port`.
pub async fn serve_http(
    ctx: Arc<AppContext>,
    host: &str,
    port: u16,
    api_key: Option<String>,
    allow_unauthenticated: bool,
) -> Result<(), String> {
    validate_bind_auth(host, api_key.as_deref(), allow_unauthenticated)?;

    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("Failed to bind HTTP server on {addr}: {e}"))?;
    let local_addr = listener.local_addr().map(|a| a.to_string()).unwrap_or(addr);
    let auth_status = if api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
    {
        "enabled"
    } else {
        "disabled"
    };
    eprintln!(
        "{SERVER_NAME} v{SERVER_VERSION} ready on http://{local_addr}/mcp (health: http://{local_addr}/health, auth: {auth_status}, openform_url={})",
        ctx.openform_url
    );

    let security = HttpSecurityConfig {
        allowed_origins: parse_csv_env("MCP_ALLOWED_ORIGINS"),
        allow_any_origin: parse_bool_env("MCP_ALLOW_ANY_ORIGIN"),
        allowed_hosts: parse_csv_env("MCP_ALLOWED_HOSTS"),
        enforce_loopback_host: is_loopback_host(host),
    };
    let router = build_router_with_config(ctx, api_key, security);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| format!("HTTP server error: {e}"))
}

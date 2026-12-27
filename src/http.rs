use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tokio::net::TcpListener;

use crate::mcp::{handle_json_rpc, AppContext, SERVER_NAME, SERVER_VERSION};

#[derive(Clone)]
struct HttpState {
    ctx: Arc<AppContext>,
    api_key: Option<String>,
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
    let state = HttpState {
        ctx,
        api_key: api_key
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    Router::new()
        .route("/health", get(health_handler))
        .route(
            "/mcp",
            post(mcp_post_handler)
                .get(mcp_get_handler)
                .delete(mcp_delete_handler),
        )
        .with_state(state)
}

/// Starts the Streamable HTTP MCP server on `host:port`.
pub async fn serve_http(
    ctx: Arc<AppContext>,
    host: &str,
    port: u16,
    api_key: Option<String>,
) -> Result<(), String> {
    let addr = format!("{host}:{port}");
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("Failed to bind HTTP server on {addr}: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or(addr);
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

    let router = build_router(ctx, api_key);
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| format!("HTTP server error: {e}"))
}

use std::sync::Arc;

use async_trait::async_trait;
use openform_mcp::mcp::{handle_json_rpc, AppContext, SERVER_NAME, SERVER_VERSION};
use openform_mcp::storage::{
    D1Database, Database, HttpBackend, HttpResponse, NoopUploads, R2Uploads, Uploads,
};
use serde_json::{json, Map, Value};
use worker::{Context, Env, Fetch, Headers, Method, Request, RequestInit, Response, Result};

const DEFAULT_D1_DATABASE_ID: &str = "082d6b3f-fbad-4524-a9bd-d725c015f863";
const DEFAULT_R2_BUCKET: &str = "openform-uploads";

#[derive(Clone, Default)]
struct WorkerHttpBackend;

#[async_trait]
impl HttpBackend for WorkerHttpBackend {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> std::result::Result<HttpResponse, String> {
        let method = method.to_string();
        let url = url.to_string();
        let headers: Vec<(String, String)> = headers
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();

        // Workers fetch uses wasm-bindgen JsFuture (!Send); run on the isolate's local executor.
        let (sender, receiver) = futures::channel::oneshot::channel();
        wasm_bindgen_futures::spawn_local(async move {
            let result = Self::send_inner(&method, &url, &headers, body).await;
            let _ = sender.send(result);
        });

        receiver
            .await
            .map_err(|err| format!("Worker HTTP channel closed: {err}"))?
    }
}

impl WorkerHttpBackend {
    async fn send_inner(
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<String>,
    ) -> std::result::Result<HttpResponse, String> {
        let worker_method = match method {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "PATCH" => Method::Patch,
            "DELETE" => Method::Delete,
            "HEAD" => Method::Head,
            other => return Err(format!("Unsupported HTTP method: {other}")),
        };

        let request_headers = Headers::new();
        request_headers
            .set(
                "User-Agent",
                &format!("{SERVER_NAME}-worker/{SERVER_VERSION}"),
            )
            .map_err(|e| format!("Failed to set User-Agent header: {e}"))?;
        for (name, value) in headers {
            request_headers
                .set(name, value)
                .map_err(|e| format!("Failed to set header '{name}': {e}"))?;
        }

        let mut init = RequestInit::new();
        init.with_method(worker_method)
            .with_headers(request_headers);
        if let Some(payload) = body {
            init.with_body(Some(wasm_bindgen::JsValue::from_str(&payload)));
        }

        let request = Request::new_with_init(url, &init)
            .map_err(|e| format!("Failed to construct Worker Request for {url}: {e}"))?;
        let mut response = Fetch::Request(request)
            .send()
            .await
            .map_err(|e| format!("Worker fetch failed for {url}: {e}"))?;
        let status = response.status_code();
        let text = response
            .text()
            .await
            .map_err(|e| format!("Failed to read Worker response body for {url}: {e}"))?;

        Ok(HttpResponse { status, body: text })
    }
}

/// Fallback Database returned when D1 credentials are not configured yet so
/// protocol handshakes (`initialize`, `ping`, `tools/list`) still succeed.
struct UnconfiguredDatabase {
    message: String,
}

#[async_trait]
impl Database for UnconfiguredDatabase {
    async fn query(
        &self,
        _sql: &str,
        _params: &[Value],
    ) -> std::result::Result<Vec<Map<String, Value>>, String> {
        Err(self.message.clone())
    }

    async fn execute(&self, _sql: &str, _params: &[Value]) -> std::result::Result<u64, String> {
        Err(self.message.clone())
    }
}

fn env_var(env: &Env, key: &str) -> Option<String> {
    env.var(key)
        .ok()
        .map(|v| v.to_string())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn build_app_context(env: &Env) -> AppContext {
    let cf_account = env_var(env, "CLOUDFLARE_ACCOUNT_ID");
    let cf_token = env_var(env, "CLOUDFLARE_API_TOKEN");
    let d1_id = env_var(env, "CLOUDFLARE_D1_DATABASE_ID")
        .unwrap_or_else(|| DEFAULT_D1_DATABASE_ID.to_string());
    let r2_bucket =
        env_var(env, "CLOUDFLARE_R2_BUCKET").unwrap_or_else(|| DEFAULT_R2_BUCKET.to_string());
    let openform_url = env_var(env, "OPENFORM_URL");
    let default_user_id = env_var(env, "DEFAULT_USER_ID");

    let backend: Arc<dyn HttpBackend> = Arc::new(WorkerHttpBackend);

    let (db, uploads): (Arc<dyn Database>, Arc<dyn Uploads>) = match (cf_account, cf_token) {
        (Some(account_id), Some(api_token)) => (
            Arc::new(D1Database::with_backend(
                backend.clone(),
                account_id.clone(),
                d1_id,
                api_token.clone(),
            )),
            Arc::new(R2Uploads::with_backend(
                backend, account_id, r2_bucket, api_token,
            )),
        ),
        _ => (
            Arc::new(UnconfiguredDatabase {
                message: "Missing CLOUDFLARE_ACCOUNT_ID or CLOUDFLARE_API_TOKEN Worker secret"
                    .to_string(),
            }),
            Arc::new(NoopUploads),
        ),
    };

    AppContext::new(db, uploads, openform_url.as_deref(), default_user_id)
}

fn cors(mut response: Response) -> Result<Response> {
    let headers = response.headers_mut();
    headers.set("Access-Control-Allow-Origin", "*")?;
    headers.set(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization, X-API-Key, Mcp-Session-Id, MCP-Protocol-Version",
    )?;
    headers.set("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS")?;
    headers.set(
        "Access-Control-Expose-Headers",
        "Mcp-Session-Id, MCP-Protocol-Version",
    )?;
    Ok(response)
}

fn json_response(value: &Value, status: u16) -> Result<Response> {
    let mut resp = Response::from_json(value)?;
    if status != 200 {
        resp = resp.with_status(status);
    }
    cors(resp)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (l, r) in left.iter().zip(right.iter()) {
        diff |= l ^ r;
    }
    diff == 0
}

fn authorized(req: &Request, env: &Env) -> bool {
    let expected = ["MCP_API_KEY", "OPENFORM_MCP_API_KEY", "MCP_AUTH_TOKEN"]
        .into_iter()
        .find_map(|key| env_var(env, key));
    let Some(expected) = expected else {
        return false;
    };

    let bearer = req
        .headers()
        .get("Authorization")
        .ok()
        .flatten()
        .and_then(|v| {
            v.split_once(' ').and_then(|(scheme, key)| {
                scheme
                    .eq_ignore_ascii_case("Bearer")
                    .then(|| key.trim().to_owned())
            })
        });
    let api_key = req.headers().get("X-API-Key").ok().flatten();

    bearer.is_some_and(|v| constant_time_eq(v.as_bytes(), expected.as_bytes()))
        || api_key.is_some_and(|v| constant_time_eq(v.as_bytes(), expected.as_bytes()))
}

async fn handle_mcp_payload(ctx: &AppContext, body: &str) -> Result<Response> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return json_response(
            &json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": "Empty request body" }
            }),
            400,
        );
    }

    if trimmed.starts_with('[') {
        let items: Vec<Value> = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                return json_response(
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("Parse error: {e}") }
                    }),
                    400,
                );
            }
        };
        if items.is_empty() {
            return json_response(
                &json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "Empty JSON-RPC batch" }
                }),
                400,
            );
        }
        let mut responses = Vec::with_capacity(items.len());
        for item in items {
            if let Some(resp_str) = handle_json_rpc(ctx, &item.to_string()).await {
                if let Ok(val) = serde_json::from_str::<Value>(&resp_str) {
                    responses.push(val);
                }
            }
        }
        if responses.is_empty() {
            return cors(Response::empty()?.with_status(202));
        }
        return json_response(&Value::Array(responses), 200);
    }

    match handle_json_rpc(ctx, trimmed).await {
        Some(resp_str) => {
            let mut resp = Response::ok(resp_str)?;
            resp.headers_mut()
                .set("Content-Type", "application/json; charset=utf-8")?;
            cors(resp)
        }
        None => cors(Response::empty()?.with_status(202)),
    }
}

#[worker::event(fetch)]
async fn main(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let path = req.path();

    if req.method() == Method::Options {
        return cors(Response::empty()?.with_status(204));
    }

    if path == "/health" {
        return json_response(
            &json!({
                "status": "ok",
                "server": SERVER_NAME,
                "version": SERVER_VERSION,
                "transport": "streamable-http",
                "runtime": "cloudflare-workers"
            }),
            200,
        );
    }

    if path != "/mcp" && path != "/" {
        return cors(Response::error("Not Found", 404)?);
    }

    if !authorized(&req, &env) {
        return cors(Response::error("Unauthorized", 401)?);
    }

    if req.method() == Method::Delete {
        return cors(Response::empty()?.with_status(200));
    }

    if req.method() != Method::Post {
        return cors(Response::error(
            "Use POST /mcp with a JSON-RPC 2.0 body",
            405,
        )?);
    }

    let body = req.text().await?;
    let app_ctx = build_app_context(&env);
    handle_mcp_payload(&app_ctx, &body).await
}

use std::process::{Command, Stdio};
use std::sync::Arc;

use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use openform_mcp::http::build_router;
use openform_mcp::mcp::AppContext;
use openform_mcp::proxy::{
    build_http_client_with_proxy, is_direct_proxy, redact_proxy_url, resolve_proxy_config,
    ResolvedProxyConfig,
};
use openform_mcp::storage::{LocalUploads, SqliteDatabase};

fn make_ctx() -> (Arc<AppContext>, TempDir) {
    let dir = TempDir::new().expect("tempdir");
    let db_path = dir.path().join("openform.sqlite");
    let uploads_path = dir.path().join("uploads");
    let db = Arc::new(SqliteDatabase::open(&db_path).expect("open sqlite"));
    let uploads = Arc::new(LocalUploads::new(uploads_path).expect("local uploads"));
    let ctx = Arc::new(AppContext::new(
        db,
        uploads,
        Some("https://forms.coachmax.training"),
        None,
    ));
    (ctx, dir)
}

#[test]
fn proxy_credential_redaction() {
    assert_eq!(
        redact_proxy_url("http://alice:s3cr3t@proxy.internal:8080"),
        "http://***:***@proxy.internal:8080/"
    );
    assert_eq!(
        redact_proxy_url("socks5://tokenonly@socks.internal:1080"),
        "socks5://***@socks.internal:1080"
    );
    assert_eq!(
        redact_proxy_url("http://proxy.internal:8080"),
        "http://proxy.internal:8080"
    );
    assert_eq!(
        redact_proxy_url("user:pass@proxy.internal:3128"),
        "***:***@proxy.internal:3128"
    );
    assert_eq!(redact_proxy_url("   "), "");
}

#[test]
fn cli_proxy_overrides_env_with_redacted_warning() {
    let env = vec![
        ("HTTPS_PROXY", "http://envuser:envpass@env-proxy.local:8080"),
        ("socks_proxy", "socks5://suser:spass@socks.local:1080"),
        ("no_proxy", "localhost,127.0.0.1"),
    ];

    let resolved = resolve_proxy_config(
        Some("http://cliuser:clipass@cli-proxy.local:3128"),
        Some("*.internal,localhost"),
        env,
    );

    assert_eq!(
        resolved.proxy_url.as_deref(),
        Some("http://cliuser:clipass@cli-proxy.local:3128")
    );
    assert_eq!(resolved.no_proxy.as_deref(), Some("*.internal,localhost"));
    assert_eq!(resolved.warnings.len(), 2);

    let proxy_warn = &resolved.warnings[0];
    assert!(proxy_warn.contains("--proxy"));
    assert!(proxy_warn.contains("cli-proxy.local:3128"));
    assert!(proxy_warn.contains("HTTPS_PROXY="));
    assert!(proxy_warn.contains("socks_proxy="));
    assert!(!proxy_warn.contains("clipass"));
    assert!(!proxy_warn.contains("cliuser"));
    assert!(!proxy_warn.contains("envpass"));
    assert!(!proxy_warn.contains("envuser"));
    assert!(!proxy_warn.contains("spass"));
    assert!(!proxy_warn.contains("suser"));
    assert!(proxy_warn.contains("***:***"));

    let no_proxy_warn = &resolved.warnings[1];
    assert!(no_proxy_warn.contains("--no-proxy"));
    assert!(no_proxy_warn.contains("no_proxy=localhost,127.0.0.1"));
}

#[test]
fn no_warning_when_only_cli_or_only_env_is_set() {
    // Only CLI flags set
    let only_cli = resolve_proxy_config(
        Some("http://127.0.0.1:8080"),
        Some("localhost"),
        Vec::<(&str, &str)>::new(),
    );
    assert_eq!(only_cli.proxy_url.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(only_cli.no_proxy.as_deref(), Some("localhost"));
    assert!(only_cli.warnings.is_empty());

    // Only env vars set
    let only_env = resolve_proxy_config(
        None,
        None,
        vec![
            ("HTTPS_PROXY", "http://127.0.0.1:8080"),
            ("NO_PROXY", "localhost"),
        ],
    );
    assert_eq!(only_env.proxy_url.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(only_env.no_proxy.as_deref(), Some("localhost"));
    assert!(only_env.warnings.is_empty());
}

#[test]
fn socks_proxy_and_case_insensitive_env_precedence() {
    // SOCKS_PROXY lowercase works
    let socks_only = resolve_proxy_config(
        None,
        None,
        vec![
            ("socks_proxy", "socks5h://127.0.0.1:1080"),
            ("No_Proxy", ".local"),
        ],
    );
    assert_eq!(
        socks_only.proxy_url.as_deref(),
        Some("socks5h://127.0.0.1:1080")
    );
    assert_eq!(socks_only.no_proxy.as_deref(), Some(".local"));
    assert!(socks_only.warnings.is_empty());

    // Ensure reqwest client builds cleanly with socks5h proxy
    let client = build_http_client_with_proxy(&socks_only);
    assert!(
        client.is_ok(),
        "expected socks5h client build to succeed: {client:?}"
    );

    // Precedence: MCP_PROXY > HTTPS_PROXY > HTTP_PROXY > ALL_PROXY > SOCKS_PROXY
    let precedence = resolve_proxy_config(
        None,
        None,
        vec![
            ("SOCKS_PROXY", "socks5://127.0.0.1:1080"),
            ("all_proxy", "http://127.0.0.1:1081"),
            ("http_proxy", "http://127.0.0.1:1082"),
            ("Https_Proxy", "http://127.0.0.1:1083"),
            ("mcp_proxy", "http://127.0.0.1:1084"),
        ],
    );
    assert_eq!(
        precedence.proxy_url.as_deref(),
        Some("http://127.0.0.1:1084")
    );
    assert!(precedence.warnings.is_empty());
}

#[test]
fn is_direct_proxy_matches_direct_and_none_case_insensitively() {
    for val in ["direct", "DIRECT", " Direct ", "none", "NONE", " None "] {
        assert!(is_direct_proxy(val), "expected direct for {val:?}");
    }
    for val in [
        "",
        "   ",
        "http://127.0.0.1:8080",
        "socks5://127.0.0.1:1080",
    ] {
        assert!(!is_direct_proxy(val), "expected non-direct for {val:?}");
    }
}

#[test]
fn direct_and_none_bypass_env_proxies_via_cli_and_mcp_proxy() {
    for sentinel in ["direct", "DIRECT", "none", "None"] {
        // CLI --proxy bypasses HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / SOCKS_PROXY
        let cli_resolved = resolve_proxy_config(
            Some(sentinel),
            None,
            vec![
                ("HTTP_PROXY", "http://127.0.0.1:8080"),
                ("HTTPS_PROXY", "http://127.0.0.1:8081"),
                ("ALL_PROXY", "http://127.0.0.1:8082"),
                ("SOCKS_PROXY", "socks5://127.0.0.1:1080"),
            ],
        );
        assert_eq!(cli_resolved.proxy_url, None);
        assert!(build_http_client_with_proxy(&cli_resolved).is_ok());

        // MCP_PROXY bypasses HTTP_PROXY / HTTPS_PROXY / ALL_PROXY / SOCKS_PROXY
        let env_resolved = resolve_proxy_config(
            None,
            None,
            vec![
                ("MCP_PROXY", sentinel),
                ("HTTP_PROXY", "http://127.0.0.1:8080"),
                ("HTTPS_PROXY", "http://127.0.0.1:8081"),
                ("ALL_PROXY", "http://127.0.0.1:8082"),
                ("SOCKS_PROXY", "socks5://127.0.0.1:1080"),
            ],
        );
        assert_eq!(env_resolved.proxy_url, None);
        assert!(build_http_client_with_proxy(&env_resolved).is_ok());
    }
}

#[test]
fn mcp_proxy_insecure_enables_insecure_tls() {
    for truthy in ["1", "true", "TRUE", "yes", "Yes"] {
        let resolved = resolve_proxy_config(None, None, vec![("MCP_PROXY_INSECURE", truthy)]);
        assert!(
            resolved.insecure_tls,
            "expected insecure_tls for MCP_PROXY_INSECURE={truthy}"
        );
        assert!(build_http_client_with_proxy(&resolved).is_ok());
    }

    for falsy in ["0", "false", "no", ""] {
        let resolved = resolve_proxy_config(None, None, vec![("MCP_PROXY_INSECURE", falsy)]);
        assert!(
            !resolved.insecure_tls,
            "expected insecure_tls=false for MCP_PROXY_INSECURE={falsy}"
        );
    }

    let unset = resolve_proxy_config(None, None, Vec::<(&str, &str)>::new());
    assert!(!unset.insecure_tls);
}

#[tokio::test]
async fn local_http_proxy_routing_and_no_proxy_bypass() {
    // Spin up a mock HTTP proxy server that returns "via-proxy" for any proxied HTTP request.
    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind proxy");
    let proxy_addr = proxy_listener.local_addr().unwrap();

    let proxy_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = proxy_listener.accept().await {
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = format!(
                "via-proxy:{first_line}",
                first_line = req.lines().next().unwrap_or("")
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    // 1. Request with proxy configured should hit the local proxy
    let cfg = ResolvedProxyConfig {
        proxy_url: Some(format!("http://{proxy_addr}")),
        no_proxy: None,
        insecure_tls: false,
        warnings: Vec::new(),
    };
    let client = build_http_client_with_proxy(&cfg).expect("build proxied client");
    let resp_text = client
        .get("http://example.invalid/test-path")
        .send()
        .await
        .expect("proxied request should succeed via local mock proxy")
        .text()
        .await
        .expect("read body");
    assert!(
        resp_text.starts_with("via-proxy:GET http://example.invalid/test-path"),
        "unexpected proxied response: {resp_text}"
    );
    let _ = proxy_task.await;

    // 2. Request with NO_PROXY matching 127.0.0.1 bypasses the proxy and hits the origin directly
    let origin_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind origin");
    let origin_addr = origin_listener.local_addr().unwrap();
    let origin_task = tokio::spawn(async move {
        if let Ok((mut socket, _)) = origin_listener.accept().await {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let body = "direct-origin";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(resp.as_bytes()).await;
        }
    });

    // Point proxy at an unreachable port, but bypass 127.0.0.1 via no_proxy
    let bypass_cfg = ResolvedProxyConfig {
        proxy_url: Some("http://127.0.0.1:1".to_string()),
        no_proxy: Some("127.0.0.1,localhost".to_string()),
        insecure_tls: false,
        warnings: Vec::new(),
    };
    let bypass_client = build_http_client_with_proxy(&bypass_cfg).expect("build bypass client");
    let direct_text = bypass_client
        .get(format!("http://{origin_addr}/direct"))
        .send()
        .await
        .expect("bypassed request should reach origin directly")
        .text()
        .await
        .expect("read body");
    assert_eq!(direct_text, "direct-origin");
    let _ = origin_task.await;
}

#[test]
fn cli_override_warning_goes_to_stderr_never_stdout() {
    let bin = env!("CARGO_BIN_EXE_openform-mcp");
    let output = Command::new(bin)
        .args([
            "--proxy",
            "http://cli_user:cli_secret@127.0.0.1:8888",
            "--no-proxy",
            "localhost",
            "tools",
        ])
        .env("HTTPS_PROXY", "http://env_user:env_secret@127.0.0.1:9999")
        .env("NO_PROXY", "127.0.0.1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run openform-mcp tools");

    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();

    // stdout must be pure valid JSON with no warnings or secrets
    let tools: Value = serde_json::from_str(&stdout).expect("stdout must be valid JSON");
    assert_eq!(tools.as_array().unwrap().len(), 19);
    assert!(!stdout.contains("Warning:"));
    assert!(!stdout.contains("cli_secret"));
    assert!(!stdout.contains("env_secret"));

    // stderr must contain redacted warnings and zero plaintext credentials
    assert!(stderr.contains("Warning: CLI --proxy"));
    assert!(stderr.contains("Warning: CLI --no-proxy"));
    assert!(stderr.contains("***:***"));
    assert!(!stderr.contains("cli_secret"));
    assert!(!stderr.contains("env_secret"));
}

#[test]
fn cli_call_subcommand_works() {
    let bin = env!("CARGO_BIN_EXE_openform-mcp");
    let output = Command::new(bin)
        .args([
            "--sqlite-path",
            ":memory:",
            "call",
            "get_stats",
            "--args",
            "{}",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run openform-mcp call get_stats");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stats: Value = serde_json::from_str(&stdout).expect("valid JSON stats");
    assert_eq!(stats["total_forms"], 0);
    assert_eq!(stats["total_responses"], 0);
}

#[tokio::test]
async fn streamable_http_health_mcp_and_auth() {
    let (ctx, _dir) = make_ctx();
    let app = build_router(ctx, Some("super-secret-key".to_string()));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{addr}");

    // 1. /health is accessible without auth
    let health = client.get(format!("{base}/health")).send().await.unwrap();
    assert_eq!(health.status(), 200);
    let health_json: Value = health.json().await.unwrap();
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["server"], "openform-mcp");

    // 2. POST /mcp without auth -> 401
    let unauth = client
        .post(format!("{base}/mcp"))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // 3. POST /mcp with Bearer token -> 200
    let init = client
        .post(format!("{base}/mcp"))
        .bearer_auth("super-secret-key")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(init.status(), 200);
    let init_json: Value = init.json().await.unwrap();
    assert_eq!(init_json["result"]["serverInfo"]["name"], "openform-mcp");

    // 4. POST /mcp with X-API-Key header and tool call -> 200
    let stats = client
        .post(format!("{base}/mcp"))
        .header("X-API-Key", "super-secret-key")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "get_stats", "arguments": {} }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stats.status(), 200);
    let stats_json: Value = stats.json().await.unwrap();
    assert_eq!(stats_json["result"]["isError"], false);

    // 5. Notification -> 202 Accepted
    let notif = client
        .post(format!("{base}/mcp"))
        .bearer_auth("super-secret-key")
        .json(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif.status(), 202);

    // 6. GET /mcp -> 405 Method Not Allowed
    let get_mcp = client
        .get(format!("{base}/mcp"))
        .bearer_auth("super-secret-key")
        .send()
        .await
        .unwrap();
    assert_eq!(get_mcp.status(), 405);

    // 7. DELETE /mcp -> 200 OK
    let del_mcp = client
        .delete(format!("{base}/mcp"))
        .bearer_auth("super-secret-key")
        .send()
        .await
        .unwrap();
    assert_eq!(del_mcp.status(), 200);

    server.abort();
}

#[tokio::test]
async fn non_loopback_bind_requires_api_key_or_explicit_opt_in() {
    use openform_mcp::http::{serve_http, validate_bind_auth};

    // Loopback binds allowed without API key
    assert!(validate_bind_auth("127.0.0.1", None, false).is_ok());
    assert!(validate_bind_auth("localhost", None, false).is_ok());
    assert!(validate_bind_auth("::1", None, false).is_ok());

    // Non-loopback binds rejected without API key unless explicitly opted in
    assert!(validate_bind_auth("0.0.0.0", None, false).is_err());
    assert!(validate_bind_auth("0.0.0.0", Some("   "), false).is_err());
    assert!(validate_bind_auth("::", None, false).is_err());
    assert!(validate_bind_auth("192.168.1.10", None, false).is_err());

    // Allowed with API key or explicit opt-in
    assert!(validate_bind_auth("0.0.0.0", Some("strong-key"), false).is_ok());
    assert!(validate_bind_auth("0.0.0.0", None, true).is_ok());

    // serve_http refuses before binding
    let (ctx, _dir) = make_ctx();
    let err = serve_http(ctx, "0.0.0.0", 0, None, false)
        .await
        .expect_err("non-loopback bind without API key must fail");
    assert!(
        err.contains("Refusing to bind unauthenticated HTTP server"),
        "unexpected error: {err}"
    );
}

#[tokio::test]
async fn http_enforces_origin_host_and_body_size_limits() {
    use openform_mcp::http::{build_router_with_config, HttpSecurityConfig, MAX_HTTP_BODY_BYTES};

    let (ctx, _dir) = make_ctx();
    let config = HttpSecurityConfig {
        allowed_origins: vec!["https://trusted.example.com".to_string()],
        allow_any_origin: false,
        allowed_hosts: vec!["mcp.internal".to_string()],
        enforce_loopback_host: true,
    };
    let app = build_router_with_config(ctx, None, config);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{addr}");
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

    // 1. Absent Origin + loopback Host -> 200
    let ok_no_origin = client
        .post(format!("{base}/mcp"))
        .json(&ping)
        .send()
        .await
        .unwrap();
    assert_eq!(ok_no_origin.status(), 200);

    // 2. Loopback Origin -> 200
    for origin in [
        "http://localhost:3000",
        "http://127.0.0.1:8080",
        "http://[::1]:5173",
        "https://trusted.example.com",
    ] {
        let resp = client
            .post(format!("{base}/mcp"))
            .header("Origin", origin)
            .json(&ping)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "origin {origin} should be allowed");
    }

    // 3. Foreign/malicious Origin -> 403 Forbidden
    for bad_origin in [
        "https://evil.example.com",
        "http://localhost.evil.com",
        "null",
        "file:///etc/passwd",
    ] {
        let resp = client
            .post(format!("{base}/mcp"))
            .header("Origin", bad_origin)
            .json(&ping)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403, "origin {bad_origin} must be rejected");
    }

    // 4. DNS-rebinding Host header -> 403 Forbidden, allowlisted Host -> 200
    let bad_host = client
        .post(format!("{base}/mcp"))
        .header("Host", "evil.example.com:8080")
        .json(&ping)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_host.status(), 403);

    let allowed_host = client
        .post(format!("{base}/mcp"))
        .header("Host", "mcp.internal:8080")
        .json(&ping)
        .send()
        .await
        .unwrap();
    assert_eq!(allowed_host.status(), 200);

    // 5. Oversized HTTP body (> 2 MiB) -> 413 Payload Too Large
    let huge = vec![b'x'; MAX_HTTP_BODY_BYTES + 128];
    let too_large = client
        .post(format!("{base}/mcp"))
        .header("Content-Type", "application/json")
        .body(huge)
        .send()
        .await
        .unwrap();
    assert_eq!(too_large.status(), 413);

    server.abort();
}

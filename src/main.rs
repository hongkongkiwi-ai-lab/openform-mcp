use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{json, Value};
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader};

use openform_mcp::db::DEFAULT_OPENFORM_URL;
use openform_mcp::http::serve_http;
use openform_mcp::mcp::{
    handle_json_rpc, tool_definitions, AppContext, SERVER_NAME, SERVER_VERSION,
};
use openform_mcp::proxy::{build_http_client_with_proxy, resolve_proxy_from_process_env};
use openform_mcp::storage::{
    D1Database, Database, LocalUploads, NoopUploads, R2Uploads, SqliteDatabase, Uploads,
};

const DEFAULT_D1_DATABASE_ID: &str = "082d6b3f-fbad-4524-a9bd-d725c015f863";
const DEFAULT_R2_BUCKET: &str = "openform-uploads";
const DEFAULT_HTTP_HOST: &str = "127.0.0.1";
const DEFAULT_HTTP_PORT: u16 = 8080;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Transport {
    Stdio,
    Http,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the MCP server over newline-delimited JSON-RPC stdio (default)
    Stdio,
    /// Run the MCP server over Streamable HTTP (/mcp and /health)
    #[command(alias = "serve")]
    Http,
    /// List available MCP tools as JSON
    Tools,
    /// Invoke a single MCP tool from the command line
    Call {
        /// Tool name (e.g. list_forms, get_stats, create_form)
        tool: String,
        /// Tool arguments as a JSON object
        #[arg(long, default_value = "{}")]
        args: String,
    },
}

#[derive(Debug, Parser)]
#[command(
    name = "openform-mcp",
    version,
    about = "MCP server (stdio, Streamable HTTP, CLI) for OpenForm backed by Cloudflare D1/R2 REST APIs or local SQLite"
)]
struct Cli {
    /// Transport mode when no subcommand is specified
    #[arg(long, env = "MCP_TRANSPORT", value_enum, default_value_t = Transport::Stdio, global = true)]
    transport: Transport,

    /// Bind host for Streamable HTTP mode
    #[arg(long, env = "MCP_HOST", default_value = DEFAULT_HTTP_HOST, global = true)]
    host: String,

    /// Bind port for Streamable HTTP mode
    #[arg(long, env = "MCP_PORT", default_value_t = DEFAULT_HTTP_PORT, global = true)]
    port: u16,

    /// Optional API key for Streamable HTTP mode (Bearer token or X-API-Key header)
    #[arg(long, env = "MCP_API_KEY", global = true)]
    api_key: Option<String>,

    /// Outbound HTTP/HTTPS/SOCKS proxy URL (overrides MCP_PROXY, HTTPS_PROXY, HTTP_PROXY, ALL_PROXY, SOCKS_PROXY, UPSTREAM_PROXY_URL)
    #[arg(long, alias = "upstream-proxy-url", value_name = "URL", global = true)]
    proxy: Option<String>,

    /// Comma-separated list of hosts/domains to bypass the outbound proxy (overrides NO_PROXY/no_proxy)
    #[arg(long, value_name = "LIST", global = true)]
    no_proxy: Option<String>,

    /// Public OpenForm base URL
    #[arg(long, env = "OPENFORM_URL", default_value = DEFAULT_OPENFORM_URL, global = true)]
    openform_url: String,

    /// Default owner `users.id` used when creating forms
    #[arg(long, env = "DEFAULT_USER_ID", global = true)]
    default_user_id: Option<String>,

    /// Cloudflare account ID (required for D1/R2 REST API backend)
    #[arg(long, env = "CLOUDFLARE_ACCOUNT_ID", global = true)]
    cf_account_id: Option<String>,

    /// Cloudflare API token with D1 and R2 permissions (required for D1/R2 REST API backend)
    #[arg(long, env = "CLOUDFLARE_API_TOKEN", global = true)]
    cf_api_token: Option<String>,

    /// Cloudflare D1 database ID
    #[arg(long, env = "CLOUDFLARE_D1_DATABASE_ID", default_value = DEFAULT_D1_DATABASE_ID, global = true)]
    d1_database_id: String,

    /// Cloudflare R2 bucket name for uploaded files
    #[arg(long, env = "CLOUDFLARE_R2_BUCKET", default_value = DEFAULT_R2_BUCKET, global = true)]
    r2_bucket: String,

    /// Optional local SQLite database path (uses bundled SQLite instead of Cloudflare D1)
    #[arg(long, env = "OPENFORM_SQLITE_PATH", global = true)]
    sqlite_path: Option<PathBuf>,

    /// Optional local directory for uploaded files (used instead of Cloudflare R2)
    #[arg(long, env = "OPENFORM_UPLOADS_DIR", global = true)]
    uploads_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(String::from)
}

fn build_context(cli: &Cli) -> Result<AppContext, String> {
    let proxy_config =
        resolve_proxy_from_process_env(cli.proxy.as_deref(), cli.no_proxy.as_deref());
    for warning in &proxy_config.warnings {
        eprintln!("{warning}");
    }

    let cf_account = non_empty(&cli.cf_account_id);
    let cf_token = non_empty(&cli.cf_api_token);

    let need_http = cli.sqlite_path.is_none()
        || (cli.uploads_dir.is_none() && cf_account.is_some() && cf_token.is_some());

    let http_client = if need_http {
        Some(build_http_client_with_proxy(&proxy_config)?)
    } else {
        None
    };

    let db: Arc<dyn Database> = if let Some(path) = &cli.sqlite_path {
        if path.as_os_str() == ":memory:" {
            Arc::new(SqliteDatabase::open_in_memory()?)
        } else {
            Arc::new(SqliteDatabase::open(path)?)
        }
    } else {
        let account_id = cf_account.clone().ok_or_else(|| {
            "Missing --cf-account-id / CLOUDFLARE_ACCOUNT_ID (or pass --sqlite-path for local mode)"
                .to_string()
        })?;
        let api_token = cf_token.clone().ok_or_else(|| {
            "Missing --cf-api-token / CLOUDFLARE_API_TOKEN (or pass --sqlite-path for local mode)"
                .to_string()
        })?;
        let client = http_client
            .clone()
            .expect("http_client initialized when sqlite_path is None");
        Arc::new(D1Database::new(
            client,
            account_id,
            cli.d1_database_id.clone(),
            api_token,
        ))
    };

    let uploads: Arc<dyn Uploads> = if let Some(dir) = &cli.uploads_dir {
        Arc::new(LocalUploads::new(dir.clone())?)
    } else if let (Some(account_id), Some(api_token), Some(client)) =
        (cf_account, cf_token, http_client)
    {
        Arc::new(R2Uploads::new(
            client,
            account_id,
            cli.r2_bucket.clone(),
            api_token,
        ))
    } else {
        Arc::new(NoopUploads)
    };

    Ok(AppContext::new(
        db,
        uploads,
        Some(&cli.openform_url),
        non_empty(&cli.default_user_id),
    ))
}

async fn run_stdio(ctx: &AppContext) {
    eprintln!(
        "{SERVER_NAME} v{SERVER_VERSION} ready on stdio (openform_url={})",
        ctx.openform_url
    );

    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin).lines();
    let mut stdout = io::stdout();

    while let Ok(Some(line)) = reader.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(response) = handle_json_rpc(ctx, trimmed).await {
            if let Err(e) = stdout.write_all(response.as_bytes()).await {
                eprintln!("{SERVER_NAME}: stdout write error: {e}");
                break;
            }
            if let Err(e) = stdout.write_all(b"\n").await {
                eprintln!("{SERVER_NAME}: stdout newline error: {e}");
                break;
            }
            if let Err(e) = stdout.flush().await {
                eprintln!("{SERVER_NAME}: stdout flush error: {e}");
                break;
            }
        }
    }
}

async fn run_cli_call(ctx: &AppContext, tool: &str, raw_args: &str) -> Result<(), String> {
    let parsed_args: Value = serde_json::from_str(raw_args)
        .map_err(|e| format!("Invalid --args JSON: {e}"))?;
    if !parsed_args.is_object() {
        return Err("--args must be a JSON object".to_string());
    }
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": parsed_args
        }
    });
    let resp_str = handle_json_rpc(ctx, &req.to_string())
        .await
        .ok_or_else(|| "No response returned from tool invocation".to_string())?;
    let resp: Value = serde_json::from_str(&resp_str)
        .map_err(|e| format!("Invalid JSON-RPC response: {e}"))?;

    if let Some(err) = resp.get("error") {
        return Err(err.to_string());
    }

    let is_error = resp["result"]["isError"].as_bool().unwrap_or(false);
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or(&resp_str);

    if is_error {
        return Err(text.to_string());
    }

    println!("{text}");
    Ok(())
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();

    if matches!(cli.command, Some(Command::Tools)) {
        // Still emit proxy warnings if someone inspects proxy config with `tools`,
        // without requiring DB credentials.
        let proxy_config =
            resolve_proxy_from_process_env(cli.proxy.as_deref(), cli.no_proxy.as_deref());
        for warning in &proxy_config.warnings {
            eprintln!("{warning}");
        }
        let pretty = serde_json::to_string_pretty(&tool_definitions())
            .expect("serialize tool definitions");
        println!("{pretty}");
        return;
    }

    let ctx = match build_context(&cli) {
        Ok(ctx) => Arc::new(ctx),
        Err(err) => {
            eprintln!("{SERVER_NAME} v{SERVER_VERSION}: configuration error: {err}");
            std::process::exit(1);
        }
    };

    match cli.command {
        Some(Command::Stdio) => run_stdio(&ctx).await,
        Some(Command::Http) => {
            if let Err(err) = serve_http(ctx, &cli.host, cli.port, non_empty(&cli.api_key)).await {
                eprintln!("{SERVER_NAME} v{SERVER_VERSION}: {err}");
                std::process::exit(1);
            }
        }
        Some(Command::Call { tool, args }) => {
            if let Err(err) = run_cli_call(&ctx, &tool, &args).await {
                eprintln!("{SERVER_NAME}: {err}");
                std::process::exit(1);
            }
        }
        Some(Command::Tools) => unreachable!(),
        None => match cli.transport {
            Transport::Stdio => run_stdio(&ctx).await,
            Transport::Http => {
                if let Err(err) =
                    serve_http(ctx, &cli.host, cli.port, non_empty(&cli.api_key)).await
                {
                    eprintln!("{SERVER_NAME} v{SERVER_VERSION}: {err}");
                    std::process::exit(1);
                }
            }
        },
    }
}

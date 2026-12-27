use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use tokio::io::{self, AsyncBufReadExt, AsyncWriteExt, BufReader};

use openform_mcp::db::DEFAULT_OPENFORM_URL;
use openform_mcp::mcp::{handle_json_rpc, AppContext, SERVER_NAME, SERVER_VERSION};
use openform_mcp::storage::{
    build_http_client, D1Database, Database, LocalUploads, NoopUploads, R2Uploads, SqliteDatabase,
    Uploads,
};

const DEFAULT_D1_DATABASE_ID: &str = "082d6b3f-fbad-4524-a9bd-d725c015f863";
const DEFAULT_R2_BUCKET: &str = "openform-uploads";

#[derive(Debug, Parser)]
#[command(
    name = "openform-mcp",
    version,
    about = "Stdio MCP server for OpenForm backed by Cloudflare D1/R2 REST APIs or local SQLite"
)]
struct Cli {
    /// Public OpenForm base URL
    #[arg(long, env = "OPENFORM_URL", default_value = DEFAULT_OPENFORM_URL)]
    openform_url: String,

    /// Default owner user ID when creating forms
    #[arg(long, env = "DEFAULT_USER_ID")]
    default_user_id: Option<String>,

    /// Cloudflare account ID (required for D1/R2 REST API backend)
    #[arg(long, env = "CLOUDFLARE_ACCOUNT_ID")]
    cf_account_id: Option<String>,

    /// Cloudflare API token with D1 and R2 permissions (required for D1/R2 REST API backend)
    #[arg(long, env = "CLOUDFLARE_API_TOKEN")]
    cf_api_token: Option<String>,

    /// Cloudflare D1 database ID
    #[arg(
        long,
        env = "CLOUDFLARE_D1_DATABASE_ID",
        default_value = DEFAULT_D1_DATABASE_ID
    )]
    d1_database_id: String,

    /// Cloudflare R2 bucket name for uploaded files
    #[arg(long, env = "CLOUDFLARE_R2_BUCKET", default_value = DEFAULT_R2_BUCKET)]
    r2_bucket: String,

    /// Optional local SQLite database path (uses bundled SQLite instead of Cloudflare D1)
    #[arg(long, env = "OPENFORM_SQLITE_PATH")]
    sqlite_path: Option<PathBuf>,

    /// Optional local directory for uploaded files (used instead of Cloudflare R2)
    #[arg(long, env = "OPENFORM_UPLOADS_DIR")]
    uploads_dir: Option<PathBuf>,

    /// Optional explicit upstream proxy URL applied to outbound HTTP requests
    #[arg(long, env = "UPSTREAM_PROXY_URL")]
    upstream_proxy_url: Option<String>,
}

fn non_empty(opt: &Option<String>) -> Option<String> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn build_context(cli: &Cli) -> Result<AppContext, String> {
    let cf_account = non_empty(&cli.cf_account_id);
    let cf_token = non_empty(&cli.cf_api_token);

    let need_http = cli.sqlite_path.is_none()
        || (cli.uploads_dir.is_none() && cf_account.is_some() && cf_token.is_some());
    let http_client = if need_http {
        Some(build_http_client(cli.upstream_proxy_url.as_deref())?)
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

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let ctx = match build_context(&cli) {
        Ok(ctx) => ctx,
        Err(err) => {
            eprintln!("{SERVER_NAME} v{SERVER_VERSION}: configuration error: {err}");
            std::process::exit(1);
        }
    };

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
        if let Some(response) = handle_json_rpc(&ctx, trimmed).await {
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

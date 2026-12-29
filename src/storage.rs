#[cfg(feature = "native")]
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
#[cfg(feature = "native")]
use std::sync::Mutex;
#[cfg(feature = "native")]
use std::time::UNIX_EPOCH;

use async_trait::async_trait;
#[cfg(feature = "native")]
use chrono::{DateTime, Utc};
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
#[cfg(feature = "native")]
use reqwest::Client;
#[cfg(feature = "native")]
use rusqlite::types::{Value as SqlValue, ValueRef};
#[cfg(feature = "native")]
use rusqlite::Connection;
use serde::Deserialize;
#[cfg(feature = "native")]
use serde_json::Number;
use serde_json::{json, Map, Value};
use url::Url;

use crate::types::{FileListResult, FileObject};

const CF_API_BASE: &str = "https://api.cloudflare.com/client/v4";

/// Minimal HTTP response returned by [`HttpBackend`].
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Platform-agnostic HTTP backend for Cloudflare D1/R2 REST API calls.
#[async_trait]
pub trait HttpBackend: Send + Sync {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<HttpResponse, String>;
}

#[cfg(feature = "native")]
#[derive(Debug, Clone)]
pub struct ReqwestBackend {
    client: Client,
}

#[cfg(feature = "native")]
impl ReqwestBackend {
    pub fn new(client: Client) -> Self {
        Self { client }
    }
}

#[cfg(feature = "native")]
#[async_trait]
impl HttpBackend for ReqwestBackend {
    async fn send(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<String>,
    ) -> Result<HttpResponse, String> {
        let parsed_method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|e| format!("Invalid HTTP method '{method}': {e}"))?;
        let mut req = self.client.request(parsed_method, url);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        if let Some(payload) = body {
            req = req.body(payload);
        }
        let resp = req.send().await.map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        let text = resp.text().await.map_err(|e| e.to_string())?;
        Ok(HttpResponse { status, body: text })
    }
}

/// RFC 3986 unreserved characters are not percent-encoded; everything else (including `/`) is.
const PATH_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'/');

pub fn encode_r2_object_key(key: &str) -> String {
    utf8_percent_encode(key, PATH_ENCODE_SET).to_string()
}

#[cfg(feature = "native")]
pub fn build_http_client(upstream_proxy_url: Option<&str>) -> Result<Client, String> {
    let config = crate::proxy::ResolvedProxyConfig {
        proxy_url: upstream_proxy_url
            .map(str::trim)
            .filter(|s| !s.is_empty() && !crate::proxy::is_direct_proxy(s))
            .map(String::from),
        no_proxy: None,
        insecure_tls: false,
        warnings: Vec::new(),
    };
    crate::proxy::build_http_client_with_proxy(&config)
}

#[async_trait]
pub trait Database: Send + Sync {
    async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Map<String, Value>>, String>;
    async fn execute(&self, sql: &str, params: &[Value]) -> Result<u64, String>;
}

#[async_trait]
pub trait Uploads: Send + Sync {
    async fn list(
        &self,
        prefix: Option<&str>,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<FileListResult, String>;

    async fn delete(&self, key: &str) -> Result<(), String>;

    async fn delete_many(&self, keys: &[String]) -> Result<usize, String> {
        let mut deleted = 0;
        for key in keys {
            self.delete(key).await?;
            deleted += 1;
        }
        Ok(deleted)
    }
}

// ---------------------------------------------------------------------------
// Cloudflare D1 REST API Backend
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct D1Database {
    http: Arc<dyn HttpBackend>,
    api_base: String,
    account_id: String,
    database_id: String,
    api_token: String,
}

impl D1Database {
    #[cfg(feature = "native")]
    pub fn new(client: Client, account_id: String, database_id: String, api_token: String) -> Self {
        Self::with_backend(
            Arc::new(ReqwestBackend::new(client)),
            account_id,
            database_id,
            api_token,
        )
    }

    pub fn with_backend(
        http: Arc<dyn HttpBackend>,
        account_id: String,
        database_id: String,
        api_token: String,
    ) -> Self {
        Self {
            http,
            api_base: CF_API_BASE.to_string(),
            account_id,
            database_id,
            api_token,
        }
    }

    pub fn with_api_base(mut self, api_base: String) -> Self {
        self.api_base = api_base.trim_end_matches('/').to_string();
        self
    }

    async fn run_query(&self, sql: &str, params: &[Value]) -> Result<D1QueryOutcome, String> {
        let url = format!(
            "{}/accounts/{}/d1/database/{}/query",
            self.api_base, self.account_id, self.database_id
        );
        let auth = format!("Bearer {}", self.api_token);
        let payload = json!({ "sql": sql, "params": params }).to_string();
        let resp = self
            .http
            .send(
                "POST",
                &url,
                &[
                    ("Authorization", auth.as_str()),
                    ("Content-Type", "application/json"),
                ],
                Some(payload),
            )
            .await
            .map_err(|e| format!("Cloudflare D1 request failed: {e}"))?;

        if !(200..300).contains(&resp.status) {
            if let Err(parsed_err) = parse_d1_response(&resp.body) {
                return Err(format!("Cloudflare D1 HTTP {}: {parsed_err}", resp.status));
            }
            return Err(format!("Cloudflare D1 HTTP {}: {}", resp.status, resp.body));
        }

        parse_d1_response(&resp.body)
    }
}

#[async_trait]
impl Database for D1Database {
    async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Map<String, Value>>, String> {
        let outcome = self.run_query(sql, params).await?;
        Ok(outcome.rows)
    }

    async fn execute(&self, sql: &str, params: &[Value]) -> Result<u64, String> {
        let outcome = self.run_query(sql, params).await?;
        Ok(outcome.changes)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct D1QueryOutcome {
    pub rows: Vec<Map<String, Value>>,
    pub changes: u64,
}

#[derive(Debug, Deserialize)]
struct CfError {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct D1Envelope {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    errors: Vec<CfError>,
    #[serde(default)]
    result: Vec<D1StatementResult>,
}

#[derive(Debug, Deserialize)]
struct D1StatementResult {
    #[serde(default = "default_true")]
    success: bool,
    #[serde(default)]
    results: Vec<Map<String, Value>>,
    #[serde(default)]
    meta: Option<D1Meta>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct D1Meta {
    #[serde(default)]
    changes: Option<u64>,
}

fn default_true() -> bool {
    true
}

fn format_cf_errors(errors: &[CfError]) -> String {
    if errors.is_empty() {
        return "Unknown Cloudflare API error".to_string();
    }
    errors
        .iter()
        .map(|e| match (e.code, e.message.as_deref()) {
            (Some(code), Some(msg)) => format!("[{code}] {msg}"),
            (None, Some(msg)) => msg.to_string(),
            (Some(code), None) => format!("error code {code}"),
            (None, None) => "unknown error".to_string(),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn parse_d1_response(body: &str) -> Result<D1QueryOutcome, String> {
    let env: D1Envelope =
        serde_json::from_str(body).map_err(|e| format!("Invalid D1 JSON response: {e}"))?;
    if !env.success {
        return Err(format_cf_errors(&env.errors));
    }
    let Some(first) = env.result.into_iter().next() else {
        return Ok(D1QueryOutcome {
            rows: Vec::new(),
            changes: 0,
        });
    };
    if !first.success {
        return Err(first
            .error
            .unwrap_or_else(|| "D1 statement execution failed".to_string()));
    }
    let changes = first.meta.and_then(|m| m.changes).unwrap_or(0);
    Ok(D1QueryOutcome {
        rows: first.results,
        changes,
    })
}

// ---------------------------------------------------------------------------
// Cloudflare R2 REST API Backend
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct R2Uploads {
    http: Arc<dyn HttpBackend>,
    api_base: String,
    account_id: String,
    bucket: String,
    api_token: String,
}

impl R2Uploads {
    #[cfg(feature = "native")]
    pub fn new(client: Client, account_id: String, bucket: String, api_token: String) -> Self {
        Self::with_backend(
            Arc::new(ReqwestBackend::new(client)),
            account_id,
            bucket,
            api_token,
        )
    }

    pub fn with_backend(
        http: Arc<dyn HttpBackend>,
        account_id: String,
        bucket: String,
        api_token: String,
    ) -> Self {
        Self {
            http,
            api_base: CF_API_BASE.to_string(),
            account_id,
            bucket,
            api_token,
        }
    }

    pub fn with_api_base(mut self, api_base: String) -> Self {
        self.api_base = api_base.trim_end_matches('/').to_string();
        self
    }
}

#[async_trait]
impl Uploads for R2Uploads {
    async fn list(
        &self,
        prefix: Option<&str>,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<FileListResult, String> {
        let base_url = format!(
            "{}/accounts/{}/r2/buckets/{}/objects",
            self.api_base, self.account_id, self.bucket
        );
        let mut parsed_url =
            Url::parse(&base_url).map_err(|e| format!("Invalid Cloudflare R2 URL: {e}"))?;
        {
            let mut pairs = parsed_url.query_pairs_mut();
            pairs.append_pair("per_page", &limit.clamp(1, 1000).to_string());
            if let Some(p) = prefix.filter(|s| !s.is_empty()) {
                pairs.append_pair("prefix", p);
            }
            if let Some(c) = cursor.filter(|s| !s.is_empty()) {
                pairs.append_pair("cursor", c);
            }
        }

        let auth = format!("Bearer {}", self.api_token);
        let resp = self
            .http
            .send(
                "GET",
                parsed_url.as_str(),
                &[("Authorization", auth.as_str())],
                None,
            )
            .await
            .map_err(|e| format!("Cloudflare R2 list request failed: {e}"))?;

        if !(200..300).contains(&resp.status) {
            if let Err(parsed_err) = parse_r2_list_response(&resp.body) {
                return Err(format!("Cloudflare R2 HTTP {}: {parsed_err}", resp.status));
            }
            return Err(format!("Cloudflare R2 HTTP {}: {}", resp.status, resp.body));
        }

        parse_r2_list_response(&resp.body)
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        let encoded = encode_r2_object_key(key);
        let url = format!(
            "{}/accounts/{}/r2/buckets/{}/objects/{}",
            self.api_base, self.account_id, self.bucket, encoded
        );
        let auth = format!("Bearer {}", self.api_token);
        let resp = self
            .http
            .send("DELETE", &url, &[("Authorization", auth.as_str())], None)
            .await
            .map_err(|e| format!("Cloudflare R2 delete request failed: {e}"))?;

        if resp.status == 404 {
            return Ok(());
        }
        if !(200..300).contains(&resp.status) {
            return Err(format!(
                "Cloudflare R2 delete HTTP {}: {}",
                resp.status, resp.body
            ));
        }
        if !resp.body.trim().is_empty() {
            if let Ok(env) = serde_json::from_str::<R2DeleteEnvelope>(&resp.body) {
                if !env.success {
                    return Err(format_cf_errors(&env.errors));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct R2DeleteEnvelope {
    #[serde(default = "default_true")]
    success: bool,
    #[serde(default)]
    errors: Vec<CfError>,
}

#[derive(Debug, Deserialize)]
struct R2ListEnvelope {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    errors: Vec<CfError>,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    result_info: Option<R2ResultInfo>,
}

#[derive(Debug, Deserialize)]
struct R2ResultInfo {
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default, alias = "truncated")]
    is_truncated: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct R2RawObject {
    key: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    etag: Option<String>,
    #[serde(default, alias = "uploaded")]
    last_modified: Option<String>,
    #[serde(default)]
    http_metadata: Option<R2HttpMetadata>,
}

#[derive(Debug, Deserialize)]
struct R2HttpMetadata {
    #[serde(default, alias = "contentType")]
    content_type: Option<String>,
}

pub fn parse_r2_list_response(body: &str) -> Result<FileListResult, String> {
    let env: R2ListEnvelope =
        serde_json::from_str(body).map_err(|e| format!("Invalid R2 JSON response: {e}"))?;
    if !env.success {
        return Err(format_cf_errors(&env.errors));
    }

    let raw_items: Vec<R2RawObject> = match env.result {
        Value::Array(arr) => serde_json::from_value(Value::Array(arr))
            .map_err(|e| format!("Invalid R2 objects array: {e}"))?,
        Value::Object(mut map) => {
            if let Some(objs) = map.remove("objects") {
                serde_json::from_value(objs)
                    .map_err(|e| format!("Invalid R2 result.objects: {e}"))?
            } else {
                Vec::new()
            }
        }
        Value::Null => Vec::new(),
        other => {
            return Err(format!("Unexpected R2 result shape: {other}"));
        }
    };

    let objects = raw_items
        .into_iter()
        .map(|o| FileObject {
            key: o.key,
            size: o.size,
            uploaded: o.last_modified.unwrap_or_default(),
            etag: o.etag,
            content_type: o.http_metadata.and_then(|m| m.content_type),
        })
        .collect();

    let truncated = env
        .result_info
        .as_ref()
        .and_then(|ri| ri.is_truncated)
        .unwrap_or(false);
    let cursor = if truncated {
        env.result_info
            .and_then(|ri| ri.cursor)
            .filter(|c| !c.is_empty())
    } else {
        None
    };

    Ok(FileListResult {
        objects,
        truncated,
        cursor,
    })
}

// ---------------------------------------------------------------------------
// Local SQLite Backend (rusqlite bundled)
// ---------------------------------------------------------------------------

#[cfg(feature = "native")]
const SQLITE_SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS users (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  password_hash TEXT,
  full_name TEXT,
  avatar_url TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE IF NOT EXISTS forms (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  title TEXT NOT NULL DEFAULT 'Untitled Form',
  description TEXT,
  slug TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'published', 'closed')),
  theme TEXT NOT NULL DEFAULT 'minimal' CHECK (theme IN ('midnight', 'ocean', 'sunset', 'forest', 'lavender', 'minimal')),
  questions TEXT NOT NULL DEFAULT '[]',
  thank_you_message TEXT NOT NULL DEFAULT 'Thank you for your response!',
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE(user_id, slug)
);

CREATE TABLE IF NOT EXISTS responses (
  id TEXT PRIMARY KEY,
  form_id TEXT NOT NULL REFERENCES forms(id) ON DELETE CASCADE,
  answers TEXT NOT NULL DEFAULT '{}',
  submitted_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE INDEX IF NOT EXISTS idx_forms_slug ON forms(slug);
CREATE INDEX IF NOT EXISTS idx_forms_user_id ON forms(user_id);
CREATE INDEX IF NOT EXISTS idx_forms_status ON forms(status);
CREATE INDEX IF NOT EXISTS idx_responses_form_id ON responses(form_id);
CREATE INDEX IF NOT EXISTS idx_responses_submitted_at ON responses(submitted_at DESC);
"#;

#[cfg(feature = "native")]
pub struct SqliteDatabase {
    conn: Arc<Mutex<Connection>>,
}

#[cfg(feature = "native")]
impl SqliteDatabase {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create SQLite parent directory: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| {
            format!(
                "Failed to open SQLite database at '{}': {e}",
                path.display()
            )
        })?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("Failed to open in-memory SQLite database: {e}"))?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(SQLITE_SCHEMA)
            .map_err(|e| format!("Failed to initialize SQLite schema: {e}"))?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }
}

#[cfg(feature = "native")]
fn json_to_sql_value(val: &Value) -> SqlValue {
    match val {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                SqlValue::Integer(i)
            } else if let Some(u) = n.as_u64() {
                SqlValue::Integer(u as i64)
            } else {
                SqlValue::Real(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => SqlValue::Text(s.clone()),
        other => SqlValue::Text(other.to_string()),
    }
}

#[cfg(feature = "native")]
fn sql_value_ref_to_json(val: ValueRef<'_>) -> Value {
    match val {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Number(Number::from(i)),
        ValueRef::Real(f) => Number::from_f64(f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        ValueRef::Text(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Blob(bytes) => Value::String(String::from_utf8_lossy(bytes).into_owned()),
    }
}

#[cfg(feature = "native")]
#[async_trait]
impl Database for SqliteDatabase {
    async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Map<String, Value>>, String> {
        let conn = Arc::clone(&self.conn);
        let sql = sql.to_string();
        let sql_params: Vec<SqlValue> = params.iter().map(json_to_sql_value).collect();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn
                .prepare(&sql)
                .map_err(|e| format!("SQLite prepare failed: {e}"))?;
            let col_names: Vec<String> =
                stmt.column_names().into_iter().map(String::from).collect();

            let rows_iter = stmt
                .query_map(rusqlite::params_from_iter(sql_params.iter()), |row| {
                    let mut map = Map::with_capacity(col_names.len());
                    for (i, name) in col_names.iter().enumerate() {
                        let v = row.get_ref(i)?;
                        map.insert(name.clone(), sql_value_ref_to_json(v));
                    }
                    Ok(map)
                })
                .map_err(|e| format!("SQLite query failed: {e}"))?;

            let mut out = Vec::new();
            for row in rows_iter {
                out.push(row.map_err(|e| format!("SQLite row decode failed: {e}"))?);
            }
            Ok(out)
        })
        .await
        .map_err(|e| format!("SQLite query task failed: {e}"))?
    }

    async fn execute(&self, sql: &str, params: &[Value]) -> Result<u64, String> {
        let conn = Arc::clone(&self.conn);
        let sql = sql.to_string();
        let sql_params: Vec<SqlValue> = params.iter().map(json_to_sql_value).collect();
        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap_or_else(|e| e.into_inner());
            let changed = conn
                .execute(&sql, rusqlite::params_from_iter(sql_params.iter()))
                .map_err(|e| format!("SQLite execute failed: {e}"))?;
            Ok(changed as u64)
        })
        .await
        .map_err(|e| format!("SQLite execute task failed: {e}"))?
    }
}

// ---------------------------------------------------------------------------
// Local Filesystem Uploads Backend
// ---------------------------------------------------------------------------

#[cfg(feature = "native")]
#[derive(Debug, Clone)]
pub struct LocalUploads {
    root: PathBuf,
}

#[cfg(feature = "native")]
impl LocalUploads {
    pub fn new(root: PathBuf) -> Result<Self, String> {
        std::fs::create_dir_all(&root).map_err(|e| {
            format!(
                "Failed to create uploads directory '{}': {e}",
                root.display()
            )
        })?;
        let canonical_root = std::fs::canonicalize(&root).map_err(|e| {
            format!(
                "Failed to canonicalize uploads directory '{}': {e}",
                root.display()
            )
        })?;
        Ok(Self {
            root: canonical_root,
        })
    }

    pub fn safe_join(&self, key: &str) -> Result<PathBuf, String> {
        if key.is_empty() {
            return Err("Invalid object key '': empty path not allowed".to_string());
        }
        let rel = Path::new(key);
        if rel.is_absolute() {
            return Err(format!(
                "Invalid object key '{key}': absolute path not allowed"
            ));
        }
        let mut cur = self.root.clone();
        let canonical_root =
            std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        let mut has_component = false;
        for comp in rel.components() {
            match comp {
                Component::Normal(seg) => {
                    has_component = true;
                    cur.push(seg);
                    if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                        let resolved = std::fs::canonicalize(&cur).map_err(|_| {
                            format!(
                                "Invalid object key '{key}': symlink target could not be resolved"
                            )
                        })?;
                        if !resolved.starts_with(&canonical_root) {
                            return Err(format!(
                                "Invalid object key '{key}': symlink target escapes uploads root"
                            ));
                        }
                        if meta.file_type().is_symlink() && resolved == canonical_root {
                            return Err(format!(
                                "Invalid object key '{key}': symlink points to uploads root"
                            ));
                        }
                    }
                }
                _ => {
                    return Err(format!(
                        "Invalid object key '{key}': path traversal not allowed"
                    ));
                }
            }
        }
        if !has_component {
            return Err(format!(
                "Invalid object key '{key}': path traversal not allowed"
            ));
        }
        Ok(cur)
    }

    fn collect_files(dir: &Path, root: &Path, out: &mut Vec<FileObject>) -> Result<(), String> {
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => {
                return Err(format!(
                    "Failed to read uploads directory '{}': {err}",
                    dir.display()
                ))
            }
        };
        for entry in entries {
            let entry = entry.map_err(|e| format!("Failed to read directory entry: {e}"))?;
            let path = entry.path();
            let ft = entry
                .file_type()
                .map_err(|e| format!("Failed to read file type for '{}': {e}", path.display()))?;
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                Self::collect_files(&path, root, out)?;
            } else if ft.is_file() {
                let meta = entry.metadata().map_err(|e| {
                    format!("Failed to read metadata for '{}': {e}", path.display())
                })?;
                let rel = path
                    .strip_prefix(root)
                    .map_err(|e| format!("Failed to compute relative path: {e}"))?;
                let key = rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                let uploaded = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| {
                        DateTime::<Utc>::from_timestamp(d.as_secs() as i64, d.subsec_nanos())
                            .unwrap_or_else(Utc::now)
                            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    })
                    .unwrap_or_else(|| {
                        Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                    });
                let content_type = guess_content_type(&key).map(String::from);
                let etag = Some(format!(
                    "\"{}-{}\"",
                    meta.len(),
                    meta.modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                ));
                out.push(FileObject {
                    key,
                    size: meta.len(),
                    uploaded,
                    etag,
                    content_type,
                });
            }
        }
        Ok(())
    }
}

#[cfg(feature = "native")]
fn guess_content_type(key: &str) -> Option<&'static str> {
    let ext = Path::new(key)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "pdf" => Some("application/pdf"),
        "txt" => Some("text/plain"),
        "csv" => Some("text/csv"),
        "json" => Some("application/json"),
        "zip" => Some("application/zip"),
        _ => None,
    }
}

#[cfg(feature = "native")]
#[async_trait]
impl Uploads for LocalUploads {
    async fn list(
        &self,
        prefix: Option<&str>,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<FileListResult, String> {
        let root = self.root.clone();
        let prefix = prefix.filter(|s| !s.is_empty()).map(String::from);
        let cursor = cursor.filter(|s| !s.is_empty()).map(String::from);
        tokio::task::spawn_blocking(move || {
            let mut all = Vec::new();
            Self::collect_files(&root, &root, &mut all)?;
            if let Some(ref p) = prefix {
                all.retain(|o| o.key.starts_with(p.as_str()));
            }
            all.sort_by(|a, b| a.key.cmp(&b.key));
            if let Some(ref c) = cursor {
                all.retain(|o| o.key.as_str() > c.as_str());
            }
            let max_items = limit.clamp(1, 1000);
            let truncated = all.len() > max_items;
            let objects: Vec<FileObject> = all.into_iter().take(max_items).collect();
            let next_cursor = if truncated {
                objects.last().map(|o| o.key.clone())
            } else {
                None
            };
            Ok(FileListResult {
                objects,
                truncated,
                cursor: next_cursor,
            })
        })
        .await
        .map_err(|e| format!("Local uploads list task failed: {e}"))?
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        let uploads = self.clone();
        let key = key.to_string();
        tokio::task::spawn_blocking(move || {
            let path = uploads.safe_join(&key)?;
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Failed to delete file '{key}': {e}")),
            }
        })
        .await
        .map_err(|e| format!("Local uploads delete task failed: {e}"))?
    }
}

// ---------------------------------------------------------------------------
// No-op Uploads Backend (when local SQLite is used without uploads dir)
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
pub struct NoopUploads;

#[async_trait]
impl Uploads for NoopUploads {
    async fn list(
        &self,
        _prefix: Option<&str>,
        _limit: usize,
        _cursor: Option<&str>,
    ) -> Result<FileListResult, String> {
        Ok(FileListResult {
            objects: Vec::new(),
            truncated: false,
            cursor: None,
        })
    }

    async fn delete(&self, _key: &str) -> Result<(), String> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn safe_join_blocks_traversal_and_absolute_paths() {
        let dir = TempDir::new().unwrap();
        let uploads = LocalUploads::new(dir.path().join("uploads")).unwrap();

        assert!(uploads.safe_join("").is_err());
        assert!(uploads.safe_join("/etc/passwd").is_err());
        assert!(uploads.safe_join("../escape.txt").is_err());
        assert!(uploads.safe_join("sub/../../escape.txt").is_err());
        assert!(uploads.safe_join(".").is_err());

        let ok = uploads.safe_join("form-1/file.txt").unwrap();
        assert!(ok.starts_with(&uploads.root));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn safe_join_and_list_block_symlinks_escaping_root() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new().unwrap();
        let uploads_root = dir.path().join("uploads");
        let outside_dir = dir.path().join("outside");
        std::fs::create_dir_all(&outside_dir).unwrap();
        let secret_file = outside_dir.join("secret.txt");
        std::fs::write(&secret_file, "top-secret").unwrap();

        let uploads = LocalUploads::new(uploads_root.clone()).unwrap();
        std::fs::write(uploads_root.join("legit.txt"), "ok").unwrap();
        symlink(&secret_file, uploads_root.join("escape-file")).unwrap();
        symlink(&outside_dir, uploads_root.join("escape-dir")).unwrap();

        // Direct symlink to file outside root must be rejected
        assert!(uploads.safe_join("escape-file").is_err());
        // Symlinked directory traversal must be rejected
        assert!(uploads.safe_join("escape-dir/secret.txt").is_err());
        // Non-existent file through symlinked directory must also be rejected
        assert!(uploads.safe_join("escape-dir/new.txt").is_err());

        // Delete must refuse symlink escape and keep outside file intact
        assert!(uploads.delete("escape-file").await.is_err());
        assert!(uploads.delete("escape-dir/secret.txt").await.is_err());
        assert!(secret_file.exists());

        // List must skip symlinks and only return legit files
        let listed = uploads.list(None, 100, None).await.unwrap();
        assert_eq!(listed.objects.len(), 1);
        assert_eq!(listed.objects[0].key, "legit.txt");
    }
}

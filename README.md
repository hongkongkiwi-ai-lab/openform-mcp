![Forms  /  MCP · Form responses](.github/readme.svg)

# OpenForm MCP

**Build a form, review submissions and export responses from OpenForm using an MCP client or the command line.**

[Storage](#backends) · [Build](#build) · [Transports](#hosting-modes) · [Tools](#tools-19)

For a response report, select a form with `list_forms`, check its totals with `get_form_summary` and request `export_responses_csv` only if you need the individual records.

The [OpenForm](https://forms.coachmax.training) server runs in Rust. Choose stdio, Streamable HTTP (`/mcp` and `/health`) or direct CLI calls (`tools` and `call`). It supports MCP protocol versions `2025-06-18`, `2025-03-26`, and `2024-11-05`.

## Backends

- **Cloudflare D1 + R2 REST API** (production): talks directly to Cloudflare D1 (`openform-db`) and R2 (`openform-uploads`) using a Cloudflare API token.
- **Local SQLite + local uploads directory** (development/testing): bundled SQLite via `rusqlite` that auto-initializes the OpenForm schema (`users`, `forms`, `responses`).

## Build

```bash
cargo build --release
```

## Hosting Modes

### 1. Local stdio MCP (default)

```bash
# Cloudflare D1 / R2 mode
CLOUDFLARE_ACCOUNT_ID=... \
CLOUDFLARE_API_TOKEN=... \
./target/release/openform-mcp stdio

# Local SQLite mode
./target/release/openform-mcp \
  --sqlite-path /tmp/openform.sqlite \
  --uploads-dir /tmp/openform-uploads \
  stdio
```

Running `openform-mcp` without a subcommand defaults to `stdio` (or `--transport http` / `MCP_TRANSPORT=http`).

### 2. Streamable HTTP MCP (`/mcp` + `/health`)

```bash
# Unauthenticated local bind
./target/release/openform-mcp \
  --sqlite-path /tmp/openform.sqlite \
  --host 127.0.0.1 \
  --port 8080 \
  http

# With optional API key protection (accepts Authorization: Bearer <KEY> or X-API-Key: <KEY>)
MCP_API_KEY="replace-with-strong-key" \
CLOUDFLARE_ACCOUNT_ID=... \
CLOUDFLARE_API_TOKEN=... \
./target/release/openform-mcp --host 0.0.0.0 --port 8080 http
```

Endpoints:
- `GET /health` — liveness probe returning `{"status":"ok","server":"openform-mcp","version":"..."}` (no auth required).
- `POST /mcp` — Streamable HTTP JSON-RPC 2.0 endpoint (returns `200 OK` with JSON response, or `202 Accepted` for notifications).
- `DELETE /mcp` — session termination (`200 OK`).
- `GET /mcp` — returns `405 Method Not Allowed` (stateless JSON-RPC mode).

### 3. CLI Wrapper (`tools` / `call`)

```bash
# List all available MCP tools as JSON
./target/release/openform-mcp tools

# Invoke a single tool directly
./target/release/openform-mcp \
  --sqlite-path /tmp/openform.sqlite \
  call get_stats --args '{}'
```

### 4. Docker (multi-arch OCI)

```bash
# Build for current architecture
docker build -t openform-mcp:latest .

# Build multi-arch (linux/amd64, linux/arm64)
docker buildx build --platform linux/amd64,linux/arm64 -t openform-mcp:latest .

# Run Streamable HTTP server
docker run --rm -p 8080:8080 \
  -e MCP_API_KEY="replace-with-strong-key" \
  -e CLOUDFLARE_ACCOUNT_ID=... \
  -e CLOUDFLARE_API_TOKEN=... \
  openform-mcp:latest
```

### 5. Apple Container (macOS)

```bash
# Build OCI image
container build -t openform-mcp:latest .

# Run Streamable HTTP server
container run --rm -p 8080:8080 \
  -e MCP_API_KEY="replace-with-strong-key" \
  -e OPENFORM_SQLITE_PATH=":memory:" \
  openform-mcp:latest
```

## Outbound Proxy Configuration

Outbound HTTP/HTTPS/SOCKS requests (to Cloudflare D1/R2 REST APIs) support both CLI flags and environment variables:

- **CLI flags (highest precedence):**
  - `--proxy <URL>` (alias `--upstream-proxy-url`): HTTP, HTTPS, or SOCKS5/SOCKS5h proxy URL (e.g. `http://user:pass@proxy.internal:8080`, `socks5h://127.0.0.1:1080`).
  - `--no-proxy <LIST>`: comma-separated hosts/domains/CIDRs to bypass the proxy (e.g. `localhost,127.0.0.1,.internal`).
- **Environment variables (case-insensitive, checked in precedence order when `--proxy` is unset):**
  1. `MCP_PROXY` / `mcp_proxy`
  2. `HTTPS_PROXY` / `https_proxy`
  3. `HTTP_PROXY` / `http_proxy`
  4. `ALL_PROXY` / `all_proxy`
  5. `SOCKS_PROXY` / `socks_proxy`
  6. `UPSTREAM_PROXY_URL` / `upstream_proxy_url`
  - Bypass list: `NO_PROXY` / `no_proxy` (when `--no-proxy` is unset).

**Override warning:** When both `--proxy` and any proxy environment variable are set (or both `--no-proxy` and `NO_PROXY`/`no_proxy` are set), the CLI flag wins and a credential-redacted warning (`***` / `***:***`) is written to `stderr` (never `stdout`, keeping stdio JSON-RPC clean).

## Configuration (CLI / Environment Variables)

| Flag | Environment Variable | Default | Description |
| --- | --- | --- | --- |
| `--transport` | `MCP_TRANSPORT` | `stdio` | Default transport (`stdio` or `http`) when no subcommand is given |
| `--host` | `MCP_HOST` | `127.0.0.1` | Bind host for Streamable HTTP mode |
| `--port` | `MCP_PORT` | `8080` | Bind port for Streamable HTTP mode |
| `--api-key` | `MCP_API_KEY` | — | Optional API key for Streamable HTTP (`/mcp`) |
| `--proxy` | *(overrides proxy env vars)* | — | Outbound HTTP/HTTPS/SOCKS proxy URL |
| `--no-proxy` | *(overrides `NO_PROXY`)* | — | Comma-separated proxy bypass list |
| `--openform-url` | `OPENFORM_URL` | `https://forms.coachmax.training` | Public OpenForm base URL |
| `--default-user-id` | `DEFAULT_USER_ID` | — | Owner `users.id` used when creating forms |
| `--cf-account-id` | `CLOUDFLARE_ACCOUNT_ID` | — | Cloudflare account ID (required for D1/R2) |
| `--cf-api-token` | `CLOUDFLARE_API_TOKEN` | — | Cloudflare API token with D1 and R2 permissions |
| `--d1-database-id` | `CLOUDFLARE_D1_DATABASE_ID` | `082d6b3f-fbad-4524-a9bd-d725c015f863` | Cloudflare D1 database ID |
| `--r2-bucket` | `CLOUDFLARE_R2_BUCKET` | `openform-uploads` | Cloudflare R2 bucket name |
| `--sqlite-path` | `OPENFORM_SQLITE_PATH` | — | Local SQLite DB path (or `:memory:`) |
| `--uploads-dir` | `OPENFORM_UPLOADS_DIR` | — | Local directory for uploaded files |

## Tools (19)

- **Workspace**: `get_stats`
- **Forms**: `list_forms`, `get_form`, `create_form`, `update_form`, `set_form_status`, `duplicate_form`, `delete_form`
- **Questions**: `add_question`, `update_question`, `delete_question`
- **Responses**: `list_responses`, `get_response`, `submit_response`, `delete_response`, `get_form_summary`, `export_responses_csv`
- **Files**: `list_files`, `delete_file`

## Resources

- `openform://stats`
- `openform://forms`
- `openform://forms/{id}`
- `openform://forms/{id}/responses`
- `openform://forms/{id}/summary`

## Testing

```bash
cargo test
cargo clippy --all-targets
```

# openform-mcp

Pure Rust stdio MCP (Model Context Protocol) server for [OpenForm](https://forms.coachmax.training).

Communicates via newline-delimited JSON-RPC 2.0 over `stdin`/`stdout` (diagnostics on `stderr`). Supports MCP protocol versions `2025-06-18`, `2025-03-26`, and `2024-11-05`.

Backends:
- **Cloudflare D1 + R2 REST API** (production): talks directly to Cloudflare D1 (`openform-db`) and R2 (`openform-uploads`) using a Cloudflare API token.
- **Local SQLite + local uploads directory** (development/testing): bundled SQLite via `rusqlite` that auto-initializes the OpenForm schema (`users`, `forms`, `responses`).

## Build & Run

```bash
cargo build --release
```

### Cloudflare D1 / R2 mode

```bash
CLOUDFLARE_ACCOUNT_ID=... \
CLOUDFLARE_API_TOKEN=... \
./target/release/openform-mcp
```

### Local SQLite mode

```bash
./target/release/openform-mcp \
  --sqlite-path ./openform.sqlite \
  --uploads-dir ./uploads
```

## Configuration (CLI flags & environment variables)

| Flag | Environment Variable | Default | Description |
| --- | --- | --- | --- |
| `--openform-url` | `OPENFORM_URL` | `https://forms.coachmax.training` | Public OpenForm base URL |
| `--default-user-id` | `DEFAULT_USER_ID` | — | Owner `users.id` used when creating forms |
| `--cf-account-id` | `CLOUDFLARE_ACCOUNT_ID` | — | Cloudflare account ID (required for D1/R2) |
| `--cf-api-token` | `CLOUDFLARE_API_TOKEN` | — | Cloudflare API token with D1 and R2 permissions |
| `--d1-database-id` | `CLOUDFLARE_D1_DATABASE_ID` | `082d6b3f-fbad-4524-a9bd-d725c015f863` | Cloudflare D1 database ID |
| `--r2-bucket` | `CLOUDFLARE_R2_BUCKET` | `openform-uploads` | Cloudflare R2 bucket name |
| `--sqlite-path` | `OPENFORM_SQLITE_PATH` | — | Local SQLite DB path (or `:memory:`) |
| `--uploads-dir` | `OPENFORM_UPLOADS_DIR` | — | Local directory for uploaded files |
| `--upstream-proxy-url` | `UPSTREAM_PROXY_URL` | — | Explicit upstream HTTP/HTTPS/SOCKS proxy URL (in addition to `HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY`/`NO_PROXY`) |

## Tools (19)

- **Workspace**: `get_stats`
- **Forms**: `list_forms`, `get_form`, `create_form`, `update_form`, `set_form_status`, `duplicate_form`, `delete_form`
- **Questions**: `add_question`, `update_question`, `delete_question`
- **Responses & Analytics**: `list_responses`, `get_response`, `get_form_summary`, `export_responses_csv`, `submit_response`, `delete_response`
- **Uploads (R2 / local)**: `list_files`, `delete_file`

## Resources & Templates

- `openform://stats`
- `openform://forms`
- `openform://forms/{id}`
- `openform://forms/{id}/responses`
- `openform://forms/{id}/summary`

## Testing

```bash
cargo test
```

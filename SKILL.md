---
name: openform-mcp
description: Create, edit, publish, and analyze OpenForm forms, questions, responses, CSV exports, and uploaded files via CLI or MCP. Use when the user asks to manage OpenForm forms, inspect submissions, summarize responses, export CSV data, or clean up form uploads.
---

# OpenForm MCP

`openform-mcp` manages [OpenForm](https://forms.coachmax.training) forms, questions, responses, summaries, CSV exports, and uploaded files. It runs as a CLI (`tools` / `call`), a local stdio MCP server, a Streamable HTTP MCP server, or a pure-WASM Cloudflare Worker.

## Installation

Build and install from source:

```bash
cargo install --git https://github.com/hongkongkiwi-ai-lab/openform-mcp --locked
```

Or build locally:

```bash
cargo build --release
# Binary: ./target/release/openform-mcp
```

## Configuration & Environment Variables

Choose either the Cloudflare D1/R2 REST API backend (production) or the bundled local SQLite backend (development/testing):

| Flag | Environment Variable | Default | Description |
| --- | --- | --- | --- |
| `--cf-account-id` | `CLOUDFLARE_ACCOUNT_ID` | — | Cloudflare account ID (required for D1/R2 mode) |
| `--cf-api-token` | `CLOUDFLARE_API_TOKEN` | — | Cloudflare API token with D1 and R2 permissions |
| `--d1-database-id` | `CLOUDFLARE_D1_DATABASE_ID` | `082d6b3f-fbad-4524-a9bd-d725c015f863` | Cloudflare D1 database ID |
| `--r2-bucket` | `CLOUDFLARE_R2_BUCKET` | `openform-uploads` | Cloudflare R2 bucket name |
| `--sqlite-path` | `OPENFORM_SQLITE_PATH` | — | Local SQLite DB path (or `:memory:`) |
| `--uploads-dir` | `OPENFORM_UPLOADS_DIR` | — | Local directory for uploaded files |
| `--openform-url` | `OPENFORM_URL` | `https://forms.coachmax.training` | Public OpenForm base URL |
| `--default-user-id` | `DEFAULT_USER_ID` | — | Default owner `users.id` used when creating forms |
| `--transport` | `MCP_TRANSPORT` | `stdio` | Default transport (`stdio` or `http`) |
| `--host` / `--port` | `MCP_HOST` / `MCP_PORT` | `127.0.0.1` / `8080` | Bind address for Streamable HTTP mode |
| `--api-key` | `MCP_API_KEY` | — | Optional Bearer / `X-API-Key` auth for HTTP mode |
| `--proxy` / `--no-proxy` | `MCP_PROXY`, `HTTPS_PROXY`, `NO_PROXY` | — | Outbound HTTP/HTTPS/SOCKS proxy settings |

## CLI Usage

List all 19 tools and their JSON schemas:

```bash
openform-mcp tools
```

Invoke any tool directly with `call <tool> --args '<json>'`:

```bash
# Workspace stats
openform-mcp call get_stats --args '{}'

# List published forms
openform-mcp call list_forms --args '{"status":"published"}'

# Inspect a form by slug
openform-mcp call get_form --args '{"slug":"feedback"}'

# Create a draft form with questions
openform-mcp call create_form --args '{"title":"Event Feedback","theme":"ocean","questions":[{"type":"rating","title":"Overall rating","required":true,"minValue":1,"maxValue":5}]}'

# Summarize responses before exporting raw CSV
openform-mcp call get_form_summary --args '{"slug":"feedback"}'
openform-mcp call export_responses_csv --args '{"slug":"feedback"}'

# Local SQLite testing mode
openform-mcp --sqlite-path /tmp/openform.sqlite call list_forms --args '{}'
```

## MCP Server Usage

### Stdio (default)

```bash
openform-mcp stdio
```

Client config:

```json
{
  "mcpServers": {
    "openform": {
      "command": "openform-mcp",
      "args": ["stdio"],
      "env": {
        "CLOUDFLARE_ACCOUNT_ID": "<account-id>",
        "CLOUDFLARE_API_TOKEN": "<api-token>"
      }
    }
  }
}
```

### Streamable HTTP

```bash
MCP_API_KEY="<secret>" openform-mcp --host 0.0.0.0 --port 8080 http
```

### Cloudflare Worker

Deploy `worker/` with `cd worker && npx wrangler deploy` after setting `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_API_TOKEN`, and optional `MCP_API_KEY`. Connect MCP clients to `https://<worker-name>.<account>.workers.dev/mcp`.

## Tools (19)

| Category | Tools |
| --- | --- |
| Workspace | `get_stats` |
| Forms | `list_forms`, `get_form`, `create_form`, `update_form`, `set_form_status`, `duplicate_form`, `delete_form` |
| Questions | `add_question`, `update_question`, `delete_question` |
| Responses | `list_responses`, `get_response`, `submit_response`, `delete_response`, `get_form_summary`, `export_responses_csv` |
| Files | `list_files`, `delete_file` |

## Resources

- `openform://stats`
- `openform://forms`
- `openform://forms/{id}`
- `openform://forms/{id}/responses`
- `openform://forms/{id}/summary`

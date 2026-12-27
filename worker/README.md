# Pure-WASM Cloudflare Worker (`openform-mcp`)

Stateless Streamable HTTP MCP server compiled directly to `wasm32-unknown-unknown` using `workers-rs`, reusing the core `openform-mcp` crate with Cloudflare `fetch` as its `HttpBackend`.

## Endpoints

- `GET /health` — liveness probe (`200 OK`, no auth required).
- `POST /mcp` (and `POST /`) — Streamable HTTP JSON-RPC 2.0 endpoint exposing all 19 OpenForm MCP tools and 5 resources.
- `DELETE /mcp` (and `DELETE /`) — stateless session termination (`200 OK`).
- `OPTIONS *` — CORS preflight (`204 No Content`).

## Prerequisites

- Rust with the `wasm32-unknown-unknown` target:
  ```bash
  rustup target add wasm32-unknown-unknown
  ```
- `worker-build`:
  ```bash
  cargo install worker-build
  ```
- Node.js / `npx wrangler` and a Cloudflare account for deployment.

## Build & Deploy

```bash
cd worker
./build.sh
```

Configure required Cloudflare secrets (and optional MCP auth key):

```bash
npx wrangler secret put CLOUDFLARE_ACCOUNT_ID
npx wrangler secret put CLOUDFLARE_API_TOKEN
# Optional: protect /mcp with Bearer token or X-API-Key
npx wrangler secret put MCP_API_KEY
```

Optional environment variables (set in `wrangler.jsonc` `vars` or via `wrangler secret put`):
- `CLOUDFLARE_D1_DATABASE_ID` (default: `082d6b3f-fbad-4524-a9bd-d725c015f863`)
- `CLOUDFLARE_R2_BUCKET` (default: `openform-uploads`)
- `OPENFORM_URL` (default: `https://forms.coachmax.training`)
- `DEFAULT_USER_ID`

Deploy:

```bash
npx wrangler deploy
```

Local dev server:

```bash
npx wrangler dev --port 8787
curl http://localhost:8787/health
```

# openform-mcp

MCP server for [OpenForm](https://forms.coachmax.training) running on Cloudflare Workers with direct D1 (`openform-db`) and R2 (`openform-uploads`) bindings, secured with **OAuth 2.1 + Cloudflare Access (OIDC)** via `@cloudflare/workers-oauth-provider`.

## Endpoint

- `POST /mcp` — Streamable HTTP JSON-RPC 2.0 (OAuth 2.1 Bearer token via Cloudflare Access, or optional static `MCP_API_KEY`)
- `GET /.well-known/oauth-protected-resource/mcp` — RFC 9728 Protected Resource Metadata
- `GET /.well-known/oauth-authorization-server` — RFC 8414 OAuth Authorization Server Metadata
- `POST /register` — Dynamic Client Registration (RFC 7591)
- `GET/POST /authorize` & `GET /callback` — Consent + Cloudflare Access OIDC login
- `POST /token` — OAuth 2.1 Token Endpoint (PKCE)
- `GET /health` — Health & configuration check

## Configuration

| Variable / Secret | Description |
| --- | --- |
| `OPENFORM_URL` (var) | Public OpenForm base URL (default: `https://forms.coachmax.training`) |
| `ACCESS_TEAM_DOMAIN` (var) | Cloudflare Access team domain (e.g. `quiet-heart-ed97.cloudflareaccess.com`) |
| `ACCESS_CLIENT_ID` (secret) | Cloudflare Access OIDC SaaS application client ID |
| `ACCESS_CLIENT_SECRET` (secret) | Cloudflare Access OIDC SaaS application client secret |
| `MCP_API_KEY` (optional secret) | Optional static Bearer token fallback for headless scripts |
| `DEFAULT_USER_ID` (optional var) | Owner `users.id` used when creating forms (defaults to first user in D1) |

## Tools

- **Forms**: `get_stats`, `list_forms`, `get_form`, `create_form`, `update_form`, `set_form_status`, `duplicate_form`, `delete_form`
- **Questions**: `add_question`, `update_question`, `delete_question`
- **Responses**: `list_responses`, `get_response`, `get_form_summary`, `export_responses_csv`, `submit_response`, `delete_response`
- **Uploads (R2)**: `list_files`, `delete_file`

## Resources

- `openform://stats`
- `openform://forms`
- `openform://forms/{id}`
- `openform://forms/{id}/responses`
- `openform://forms/{id}/summary`

## Development & Deploy

```bash
npm install
npm run typecheck
npm test
npx wrangler deploy
```

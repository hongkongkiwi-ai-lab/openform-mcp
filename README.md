# openform-mcp

MCP server for [OpenForm](https://forms.coachmax.training) on Cloudflare Workers, exposing Streamable HTTP JSON-RPC 2.0 at `POST /mcp` with direct D1 (`openform-db`) and R2 (`openform-uploads`) bindings.

## Endpoints

- `GET /` or `GET /health` — Health & configuration check
- `POST /mcp` — MCP JSON-RPC 2.0 endpoint (`Authorization: Bearer <MCP_API_KEY>`)

## Configuration

| Variable / Secret | Description |
| --- | --- |
| `MCP_API_KEY` (secret) | Bearer token required on `POST /mcp` |
| `OPENFORM_URL` (var) | Public OpenForm base URL (default: `https://forms.coachmax.training`) |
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
npx wrangler secret put MCP_API_KEY
```

import { handleJsonRpc } from './mcp.ts';
import { normalizeBaseUrl } from './db.ts';
import type { Env } from './types.ts';

function withCors(resp: Response): Response {
  const headers = new Headers(resp.headers);
  headers.set('Access-Control-Allow-Origin', '*');
  headers.set('Access-Control-Allow-Methods', 'GET, POST, OPTIONS');
  headers.set(
    'Access-Control-Allow-Headers',
    'Content-Type, Authorization, MCP-Session-Id, MCP-Protocol-Version'
  );
  return new Response(resp.body, {
    status: resp.status,
    statusText: resp.statusText,
    headers,
  });
}

function jsonResponse(body: unknown, status = 200): Response {
  return withCors(
    new Response(JSON.stringify(body), {
      status,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
    })
  );
}

function timingSafeEqual(a: string, b: string): boolean {
  const enc = new TextEncoder();
  const ba = enc.encode(a);
  const bb = enc.encode(b);
  if (ba.length !== bb.length) return false;
  let diff = 0;
  for (let i = 0; i < ba.length; i++) {
    diff |= ba[i] ^ bb[i];
  }
  return diff === 0;
}

export function isAuthorized(env: Env, authHeader: string | null): boolean {
  const expected = env.MCP_API_KEY?.trim();
  if (!expected) {
    return env.ALLOW_UNAUTHENTICATED === 'true';
  }
  if (!authHeader) return false;
  const match = authHeader.match(/^Bearer\s+(.+)$/i);
  if (!match) return false;
  return timingSafeEqual(match[1].trim(), expected);
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    const path = url.pathname;
    const method = req.method.toUpperCase();

    if (method === 'OPTIONS') {
      return withCors(new Response(null, { status: 204 }));
    }

    if (path === '/' || path === '/health') {
      return jsonResponse({
        name: 'openform-mcp',
        status: 'ok',
        endpoint: '/mcp',
        openform_url: normalizeBaseUrl(env.OPENFORM_URL),
        auth_required: Boolean(env.MCP_API_KEY?.trim()) || env.ALLOW_UNAUTHENTICATED !== 'true',
      });
    }

    if (path !== '/mcp') {
      return jsonResponse({ error: 'Not found. Use POST /mcp.' }, 404);
    }

    if (method !== 'POST') {
      return jsonResponse({ error: 'Method not allowed. Use POST /mcp.' }, 405);
    }

    if (!isAuthorized(env, req.headers.get('authorization'))) {
      return jsonResponse({ error: 'Unauthorized' }, 401);
    }

    const raw = await req.text();
    const out = await handleJsonRpc(env, raw);
    if (out === null) {
      return withCors(new Response(null, { status: 202 }));
    }
    return withCors(
      new Response(out, {
        status: 200,
        headers: { 'Content-Type': 'application/json; charset=utf-8' },
      })
    );
  },
};

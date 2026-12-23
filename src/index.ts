import OAuthProvider from '@cloudflare/workers-oauth-provider';
import { accessOAuthHandler } from './access-oauth.ts';
import { handleJsonRpc } from './mcp.ts';
import type { AuthUserProps, Env } from './types.ts';

export const MCP_RESOURCE_URL = 'https://mcp.forms.coachmax.training/mcp';

function withCors(resp: Response): Response {
  const headers = new Headers(resp.headers);
  headers.set('Access-Control-Allow-Origin', '*');
  headers.set('Access-Control-Allow-Methods', 'GET, POST, OPTIONS');
  headers.set('Access-Control-Allow-Headers', 'Content-Type, Authorization, MCP-Session-Id, MCP-Protocol-Version');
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
    }),
  );
}

export function timingSafeEqual(a: string, b: string): boolean {
  const enc = new TextEncoder();
  const ba = enc.encode(a);
  const bb = enc.encode(b);
  if (ba.length !== bb.length) return false;
  let diff = 0;
  for (let i = 0; i < ba.length; i++) diff |= ba[i] ^ bb[i];
  return diff === 0;
}

const mcpApiHandler = {
  async fetch(request: Request, env: Env): Promise<Response> {
    if (request.method === 'OPTIONS') {
      return withCors(new Response(null, { status: 204 }));
    }
    if (request.method !== 'POST') {
      return jsonResponse({ error: 'Method not allowed. Use POST /mcp.' }, 405);
    }
    const raw = await request.text();
    const out = await handleJsonRpc(env, raw);
    if (out === null) {
      return withCors(new Response(null, { status: 202 }));
    }
    return withCors(
      new Response(out, {
        status: 200,
        headers: { 'Content-Type': 'application/json; charset=utf-8' },
      }),
    );
  },
};

const provider = new OAuthProvider<Env>({
  apiRoute: '/mcp',
  apiHandler: mcpApiHandler,
  defaultHandler: accessOAuthHandler,
  authorizeEndpoint: '/authorize',
  tokenEndpoint: '/token',
  clientRegistrationEndpoint: '/register',
  scopesSupported: ['openid', 'email', 'profile'],
  allowPrivateUseRedirectUris: true,
  resourceMetadata: {
    resource: MCP_RESOURCE_URL,
  },
  resolveExternalToken: async ({ token, env }) => {
    const expected = env.MCP_API_KEY?.trim();
    if (!expected || !timingSafeEqual(token, expected)) {
      return null;
    }
    const props: AuthUserProps = {
      email: 'api-key@openform-mcp',
      authType: 'api_key',
    };
    return {
      props,
      audience: MCP_RESOURCE_URL,
    };
  },
});

export default provider;

import { normalizeBaseUrl } from './db.ts';
import type { AuthUserProps, Env } from './types.ts';

interface AccessOidcConfig {
  issuer: string;
  authorizationEndpoint: string;
  tokenEndpoint: string;
  jwksUri: string;
  clientId: string;
  clientSecret: string;
}

interface Jwk {
  kid?: string;
  kty: string;
  alg?: string;
  n?: string;
  e?: string;
}

interface IdTokenClaims {
  iss?: string;
  sub?: string;
  aud?: string | string[];
  exp?: number;
  nbf?: number;
  email?: string;
  name?: string;
}

export function resolveAccessOidcConfig(env: Env): AccessOidcConfig | null {
  const team = env.ACCESS_TEAM_DOMAIN?.trim().replace(/^https?:\/\//, '').replace(/\/+$/, '');
  const clientId = env.ACCESS_CLIENT_ID?.trim();
  const clientSecret = env.ACCESS_CLIENT_SECRET?.trim();
  if (!team || !clientId || !clientSecret) return null;
  const issuer = `https://${team}/cdn-cgi/access/sso/oidc/${clientId}`;
  return {
    issuer,
    authorizationEndpoint: `${issuer}/authorization`,
    tokenEndpoint: `${issuer}/token`,
    jwksUri: `${issuer}/jwks`,
    clientId,
    clientSecret,
  };
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function base64UrlToUint8Array(input: string): Uint8Array {
  const padded = input.replace(/-/g, '+').replace(/_/g, '/') + '='.repeat((4 - (input.length % 4)) % 4);
  const binary = atob(padded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

function decodeJwtPart<T>(segment: string): T {
  return JSON.parse(new TextDecoder().decode(base64UrlToUint8Array(segment))) as T;
}

export async function verifyAccessIdToken(
  idToken: string,
  opts: { jwksUri: string; expectedIssuer: string; expectedAudience: string; fetchFn?: typeof fetch },
): Promise<IdTokenClaims> {
  const parts = idToken.split('.');
  if (parts.length !== 3) throw new Error('Malformed id_token JWT');
  const [headerSeg, payloadSeg, sigSeg] = parts;
  const header = decodeJwtPart<{ alg?: string; kid?: string }>(headerSeg);
  if (header.alg !== 'RS256') throw new Error(`Unsupported id_token alg: ${header.alg ?? 'none'}`);

  const fetchImpl = opts.fetchFn ?? fetch;
  const jwksRes = await fetchImpl(opts.jwksUri, { headers: { Accept: 'application/json' } });
  if (!jwksRes.ok) throw new Error(`Failed to fetch Access JWKS (${jwksRes.status})`);
  const jwks = (await jwksRes.json()) as { keys?: Jwk[] };
  const keys = jwks.keys ?? [];
  const jwk = (header.kid ? keys.find((k) => k.kid === header.kid) : keys[0]) ?? keys[0];
  if (!jwk || jwk.kty !== 'RSA' || !jwk.n || !jwk.e) {
    throw new Error('Matching RSA key not found in Access JWKS');
  }

  const cryptoKey = await crypto.subtle.importKey(
    'jwk',
    { kty: 'RSA', n: jwk.n, e: jwk.e, alg: 'RS256', ext: true },
    { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' },
    false,
    ['verify'],
  );

  const signingInput = new TextEncoder().encode(`${headerSeg}.${payloadSeg}`);
  const signature = base64UrlToUint8Array(sigSeg);
  const valid = await crypto.subtle.verify('RSASSA-PKCS1-v1_5', cryptoKey, signature, signingInput);
  if (!valid) throw new Error('Invalid id_token signature');

  const claims = decodeJwtPart<IdTokenClaims>(payloadSeg);
  const now = Math.floor(Date.now() / 1000);
  if (typeof claims.exp === 'number' && claims.exp < now - 60) {
    throw new Error('id_token expired');
  }
  if (typeof claims.nbf === 'number' && claims.nbf > now + 60) {
    throw new Error('id_token not yet valid');
  }
  const normalizedIss = claims.iss?.replace(/\/+$/, '');
  const expectedIss = opts.expectedIssuer.replace(/\/+$/, '');
  if (normalizedIss !== expectedIss) {
    throw new Error(`id_token issuer mismatch: got ${claims.iss ?? 'none'}`);
  }
  const audList = Array.isArray(claims.aud) ? claims.aud : claims.aud ? [claims.aud] : [];
  if (!audList.includes(opts.expectedAudience)) {
    throw new Error('id_token audience mismatch');
  }
  return claims;
}

function renderConsentPage(params: {
  clientName: string;
  redirectHost: string;
  scopes: string[];
  handle: string;
}): string {
  const clientName = escapeHtml(params.clientName);
  const redirectHost = escapeHtml(params.redirectHost);
  const handle = escapeHtml(params.handle);
  const scopesHtml =
    params.scopes.length > 0
      ? `<ul class="scopes">${params.scopes.map((s) => `<li>${escapeHtml(s)}</li>`).join('')}</ul>`
      : '';
  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Authorize OpenForm MCP</title>
  <style>
    * { box-sizing: border-box; }
    body { margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; background: #0f172a; color: #e2e8f0; min-height: 100vh; display: flex; align-items: center; justify-content: center; padding: 20px; }
    .card { width: 100%; max-width: 440px; background: #1e293b; border: 1px solid #334155; border-radius: 14px; padding: 28px; box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35); }
    h1 { margin: 0 0 8px; font-size: 20px; font-weight: 600; color: #f8fafc; }
    p { margin: 0 0 16px; font-size: 14px; line-height: 1.5; color: #cbd5e1; }
    .meta { background: #0f172a; border: 1px solid #334155; border-radius: 8px; padding: 12px 14px; margin-bottom: 16px; font-size: 13px; }
    .meta strong { color: #f8fafc; }
    .scopes { margin: 8px 0 0; padding-left: 18px; color: #94a3b8; }
    .remember { display: flex; align-items: center; gap: 8px; font-size: 13px; color: #cbd5e1; margin-bottom: 18px; }
    .actions { display: flex; gap: 10px; }
    button { flex: 1; padding: 11px 14px; border-radius: 8px; font-size: 14px; font-weight: 600; cursor: pointer; border: 0; }
    .approve { background: #3b82f6; color: #fff; }
    .approve:hover { background: #2563eb; }
    .deny { background: #334155; color: #e2e8f0; }
    .deny:hover { background: #475569; }
  </style>
</head>
<body>
  <main class="card">
    <h1>Authorize OpenForm MCP</h1>
    <p><strong>${clientName}</strong> wants to connect to your OpenForm MCP server using Cloudflare Access.</p>
    <div class="meta">
      <div><strong>Client:</strong> ${clientName}</div>
      <div><strong>Redirect:</strong> ${redirectHost}</div>
      ${scopesHtml}
    </div>
    <form method="POST" action="/authorize">
      <input type="hidden" name="handle" value="${handle}" />
      <label class="remember">
        <input type="checkbox" name="remember" value="1" checked />
        Remember this client for 30 days
      </label>
      <div class="actions">
        <button class="deny" type="submit" name="decision" value="deny">Deny</button>
        <button class="approve" type="submit" name="decision" value="approve">Continue with Access</button>
      </div>
    </form>
  </main>
</body>
</html>`;
}

function getConsentSecret(env: Env): string | undefined {
  const secret = env.COOKIE_ENCRYPTION_KEY?.trim() || env.ACCESS_CLIENT_SECRET?.trim();
  return secret && secret.length >= 32 ? secret : undefined;
}

async function redirectToAccessOidc(
  request: Request,
  env: Env,
  authRequest: Awaited<ReturnType<Env['OAUTH_PROVIDER']['parseAuthRequest']>>,
  extraHeaders?: Headers,
): Promise<Response> {
  const oidc = resolveAccessOidcConfig(env);
  if (!oidc) {
    return new Response('Cloudflare Access OIDC is not configured on this worker', { status: 503 });
  }
  const upstream = await env.OAUTH_PROVIDER.beginUpstream(authRequest, { headers: extraHeaders });
  const callbackUrl = new URL('/callback', request.url).href;
  const target = new URL(oidc.authorizationEndpoint);
  target.searchParams.set('response_type', 'code');
  target.searchParams.set('client_id', oidc.clientId);
  target.searchParams.set('redirect_uri', callbackUrl);
  target.searchParams.set('scope', 'openid email profile');
  target.searchParams.set('state', upstream.state);

  const headers = new Headers(upstream.headers);
  headers.set('Location', target.toString());
  return new Response(null, { status: 302, headers });
}

async function handleAuthorizeGet(request: Request, env: Env): Promise<Response> {
  const oidc = resolveAccessOidcConfig(env);
  if (!oidc) {
    return new Response('Cloudflare Access OIDC is not configured on this worker', { status: 503 });
  }

  let authRequest: Awaited<ReturnType<Env['OAUTH_PROVIDER']['parseAuthRequest']>>;
  try {
    authRequest = await env.OAUTH_PROVIDER.parseAuthRequest(request);
  } catch (err) {
    const message = err instanceof Error ? err.message : 'Invalid authorization request';
    return new Response(message, { status: 400 });
  }

  if (!authRequest.clientId) {
    return new Response('Missing client_id', { status: 400 });
  }

  const secret = getConsentSecret(env);
  if (secret) {
    const remembered = await env.OAUTH_PROVIDER.isConsentRemembered(request, authRequest, { secret });
    if (remembered) {
      return redirectToAccessOidc(request, env, authRequest);
    }
  }

  const [consentInfo, consentTx] = await Promise.all([
    env.OAUTH_PROVIDER.describeConsent(authRequest),
    env.OAUTH_PROVIDER.beginConsent(authRequest),
  ]);

  const headers = new Headers(consentTx.headers);
  headers.set('Content-Type', 'text/html; charset=utf-8');
  headers.set('Cache-Control', 'no-store');
  headers.set('X-Frame-Options', 'DENY');
  headers.set('Content-Security-Policy', "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; frame-ancestors 'none'");

  return new Response(
    renderConsentPage({
      clientName: consentInfo.clientName || authRequest.clientId,
      redirectHost: consentInfo.redirectHost || authRequest.redirectUri,
      scopes: consentInfo.scope,
      handle: consentTx.handle,
    }),
    { status: 200, headers },
  );
}

async function handleAuthorizePost(request: Request, env: Env): Promise<Response> {
  const form = await request.formData();
  const handle = String(form.get('handle') ?? '');
  const decision = String(form.get('decision') ?? '');
  const remember = form.get('remember') === '1';

  if (!handle) {
    return new Response('Missing consent handle', { status: 400 });
  }

  if (decision === 'deny') {
    const denied = await env.OAUTH_PROVIDER.denyConsent(request, handle, {
      description: 'User denied authorization',
    });
    return new Response(null, { status: 302, headers: denied.headers });
  }

  const secret = getConsentSecret(env);
  const approved = await env.OAUTH_PROVIDER.approveConsent(
    request,
    handle,
    remember && secret ? { remember: { secret } } : undefined,
  );
  return redirectToAccessOidc(request, env, approved.request, approved.headers);
}

async function handleCallback(request: Request, env: Env): Promise<Response> {
  const oidc = resolveAccessOidcConfig(env);
  if (!oidc) {
    return new Response('Cloudflare Access OIDC is not configured on this worker', { status: 503 });
  }

  const url = new URL(request.url);
  const errCode = url.searchParams.get('error');
  if (errCode) {
    const desc = url.searchParams.get('error_description') ?? errCode;
    return new Response(`Cloudflare Access authentication failed: ${desc}`, { status: 400 });
  }

  const code = url.searchParams.get('code');
  const state = url.searchParams.get('state');
  if (!code || !state) {
    return new Response('Missing code or state parameter', { status: 400 });
  }

  let resumed: Awaited<ReturnType<Env['OAUTH_PROVIDER']['finishUpstream']>>;
  try {
    resumed = await env.OAUTH_PROVIDER.finishUpstream(request);
  } catch (err) {
    const message = err instanceof Error ? err.message : 'Invalid or expired OAuth state';
    return new Response(message, { status: 400 });
  }

  const callbackUrl = new URL('/callback', request.url).href;
  const tokenBody = new URLSearchParams({
    grant_type: 'authorization_code',
    client_id: oidc.clientId,
    client_secret: oidc.clientSecret,
    code,
    redirect_uri: callbackUrl,
  });

  const tokenRes = await fetch(oidc.tokenEndpoint, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/x-www-form-urlencoded',
      Accept: 'application/json',
    },
    body: tokenBody.toString(),
  });

  if (!tokenRes.ok) {
    const text = await tokenRes.text();
    return new Response(`Failed to exchange Access OIDC code (${tokenRes.status}): ${text}`, { status: 502 });
  }

  const tokenPayload = (await tokenRes.json()) as { id_token?: string; access_token?: string };
  if (!tokenPayload.id_token) {
    return new Response('Cloudflare Access token response missing id_token', { status: 502 });
  }

  let claims: IdTokenClaims;
  try {
    claims = await verifyAccessIdToken(tokenPayload.id_token, {
      jwksUri: oidc.jwksUri,
      expectedIssuer: oidc.issuer,
      expectedAudience: oidc.clientId,
    });
  } catch (err) {
    const message = err instanceof Error ? err.message : 'Failed to verify Access id_token';
    return new Response(message, { status: 401 });
  }

  const email = claims.email?.trim() || claims.sub?.trim();
  if (!email) {
    return new Response('Cloudflare Access id_token missing email/sub claim', { status: 401 });
  }

  const props: AuthUserProps = {
    sub: claims.sub,
    email,
    name: claims.name,
    authType: 'cloudflare_access_oidc',
  };

  const { redirectTo } = await env.OAUTH_PROVIDER.completeAuthorization({
    request: resumed.request,
    userId: encodeURIComponent(claims.sub || email),
    metadata: {
      label: claims.name ? `${claims.name} (${email})` : email,
    },
    scope: resumed.request.scope,
    props,
  });

  const headers = new Headers(resumed.headers);
  headers.set('Location', redirectTo);
  return new Response(null, { status: 302, headers });
}

export const accessOAuthHandler = {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const path = url.pathname;

    if (path === '/' || path === '/health') {
      return new Response(
        JSON.stringify({
          status: 'ok',
          service: 'openform-mcp',
          endpoint: '/mcp',
          openform_url: normalizeBaseUrl(env.OPENFORM_URL),
          oauth: true,
          access_oidc_configured: Boolean(resolveAccessOidcConfig(env)),
          static_key_enabled: Boolean(env.MCP_API_KEY?.trim()),
        }),
        {
          status: 200,
          headers: { 'Content-Type': 'application/json; charset=utf-8' },
        },
      );
    }

    if (path === '/authorize') {
      if (request.method === 'GET') return handleAuthorizeGet(request, env);
      if (request.method === 'POST') return handleAuthorizePost(request, env);
      return new Response('Method not allowed', { status: 405 });
    }

    if (path === '/callback') {
      if (request.method === 'GET') return handleCallback(request, env);
      return new Response('Method not allowed', { status: 405 });
    }

    return new Response(JSON.stringify({ error: 'Not found. Use POST /mcp.' }), {
      status: 404,
      headers: { 'Content-Type': 'application/json; charset=utf-8' },
    });
  },
};

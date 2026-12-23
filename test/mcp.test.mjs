import test from 'node:test';
import assert from 'node:assert/strict';
import worker from '../src/index.ts';
import { verifyAccessIdToken } from '../src/access-oauth.ts';
import { buildFormSummary, buildResponsesCsv, slugify, validateQuestion } from '../src/db.ts';

function createMockKv() {
  const store = new Map();
  return {
    async get(key, opts) {
      const val = store.get(key);
      if (val === undefined) return null;
      const type = typeof opts === 'string' ? opts : opts?.type;
      return type === 'json' ? JSON.parse(val) : val;
    },
    async put(key, value) {
      store.set(key, typeof value === 'string' ? value : JSON.stringify(value));
    },
    async delete(key) {
      store.delete(key);
    },
    async list({ prefix } = {}) {
      const keys = [...store.keys()]
        .filter((k) => !prefix || k.startsWith(prefix))
        .map((name) => ({ name }));
      return { keys, list_complete: true, cursor: '' };
    },
  };
}

function createMockEnv() {
  const users = [{ id: 'u1', email: 'andy@bluewire.net.nz', full_name: 'Andy', created_at: '2026-01-01T00:00:00Z' }];
  const forms = new Map();
  const responses = new Map();
  const files = new Map();

  const DB = {
    prepare(sql) {
      let bound = [];
      const stmt = {
        bind(...args) {
          bound = args;
          return stmt;
        },
        async first() {
          if (sql.includes('FROM users WHERE id = ?')) return users.find((u) => u.id === bound[0]) ?? null;
          if (sql.includes('FROM users ORDER BY')) return users[0] ?? null;
          if (sql.includes('FROM forms WHERE id = ?')) return forms.get(bound[0]) ?? null;
          if (sql.includes('FROM forms WHERE slug = ?')) return [...forms.values()].find((f) => f.slug === bound[0]) ?? null;
          if (sql.includes('FROM forms WHERE user_id = ? AND slug = ?')) {
            return [...forms.values()].find((f) => f.user_id === bound[0] && f.slug === bound[1] && f.id !== bound[2]) ?? null;
          }
          if (sql.includes('SELECT COUNT(*) AS count FROM responses WHERE')) {
            return { count: [...responses.values()].filter((r) => r.form_id === bound[0]).length };
          }
          if (sql.includes('SELECT COUNT(*) AS count FROM responses')) return { count: responses.size };
          if (sql.includes('FROM responses WHERE id = ?')) return responses.get(bound[0]) ?? null;
          return null;
        },
        async all() {
          if (sql.includes('SELECT status, COUNT(*) AS count FROM forms')) {
            const counts = new Map();
            for (const f of forms.values()) counts.set(f.status, (counts.get(f.status) ?? 0) + 1);
            return { results: [...counts.entries()].map(([status, count]) => ({ status, count })) };
          }
          if (sql.includes('SELECT form_id, COUNT(*) AS count FROM responses')) {
            const counts = new Map();
            for (const r of responses.values()) {
              if (bound.includes(r.form_id)) counts.set(r.form_id, (counts.get(r.form_id) ?? 0) + 1);
            }
            return { results: [...counts.entries()].map(([form_id, count]) => ({ form_id, count })) };
          }
          if (sql.includes('SELECT * FROM forms')) {
            let list = [...forms.values()];
            if (sql.includes('status = ?')) list = list.filter((f) => f.status === bound[0]);
            return { results: list };
          }
          if (sql.includes('SELECT * FROM responses')) {
            const list = [...responses.values()].filter((r) => r.form_id === bound[0]);
            return { results: list };
          }
          return { results: [] };
        },
        async run() {
          if (sql.includes('INSERT INTO forms')) {
            const [id, user_id, title, description, slug, status, theme, questions, thank_you_message, created_at, updated_at] = bound;
            forms.set(id, { id, user_id, title, description, slug, status, theme, questions, thank_you_message, created_at, updated_at });
            return { meta: { changes: 1 } };
          }
          if (sql.includes('UPDATE forms')) {
            const [title, description, slug, status, theme, questions, thank_you_message, updated_at, id] = bound;
            const cur = forms.get(id);
            if (!cur) return { meta: { changes: 0 } };
            forms.set(id, { ...cur, title, description, slug, status, theme, questions, thank_you_message, updated_at });
            return { meta: { changes: 1 } };
          }
          if (sql.includes('DELETE FROM forms')) {
            const existed = forms.delete(bound[0]);
            return { meta: { changes: existed ? 1 : 0 } };
          }
          if (sql.includes('INSERT INTO responses')) {
            const [id, form_id, answers, submitted_at] = bound;
            responses.set(id, { id, form_id, answers, submitted_at });
            return { meta: { changes: 1 } };
          }
          if (sql.includes('DELETE FROM responses')) {
            const existed = responses.delete(bound[0]);
            return { meta: { changes: existed ? 1 : 0 } };
          }
          return { meta: { changes: 0 } };
        },
      };
      return stmt;
    },
  };

  const UPLOADS = {
    async list(opts = {}) {
      const prefix = opts.prefix ?? '';
      const objects = [...files.values()].filter((f) => f.key.startsWith(prefix));
      return { objects, truncated: false };
    },
    async delete(keys) {
      const arr = Array.isArray(keys) ? keys : [keys];
      for (const k of arr) files.delete(k);
    },
  };

  return {
    DB,
    UPLOADS,
    OAUTH_KV: createMockKv(),
    OPENFORM_URL: 'https://forms.coachmax.training',
    ACCESS_TEAM_DOMAIN: 'quiet-heart-ed97.cloudflareaccess.com',
    ACCESS_CLIENT_ID: 'test-client-id',
    ACCESS_CLIENT_SECRET: 'test-client-secret',
    MCP_API_KEY: 'test-secret-key',
  };
}

function createMockCtx() {
  return {
    waitUntil() {},
    passThroughOnException() {},
    props: {},
  };
}

async function rpc(env, body, headers = {}) {
  const req = new Request('https://mcp.forms.coachmax.training/mcp', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: 'Bearer test-secret-key',
      ...headers,
    },
    body: JSON.stringify(body),
  });
  return worker.fetch(req, env, createMockCtx());
}

test('health endpoint reports OAuth + Access OIDC status', async () => {
  const env = createMockEnv();
  const res = await worker.fetch(new Request('https://mcp.forms.coachmax.training/health'), env, createMockCtx());
  assert.equal(res.status, 200);
  const data = await res.json();
  assert.equal(data.service, 'openform-mcp');
  assert.equal(data.oauth, true);
  assert.equal(data.access_oidc_configured, true);
  assert.equal(data.static_key_enabled, true);
});

test('OAuth discovery endpoints and unauthenticated WWW-Authenticate challenge', async () => {
  const env = createMockEnv();
  const unauth = await worker.fetch(
    new Request('https://mcp.forms.coachmax.training/mcp', { method: 'POST', body: '{}' }),
    env,
    createMockCtx(),
  );
  assert.equal(unauth.status, 401);
  const wwwAuth = unauth.headers.get('WWW-Authenticate') ?? '';
  assert.match(wwwAuth, /resource_metadata="https:\/\/mcp\.forms\.coachmax\.training\/\.well-known\/oauth-protected-resource\/mcp"/);

  const prmRes = await worker.fetch(
    new Request('https://mcp.forms.coachmax.training/.well-known/oauth-protected-resource/mcp'),
    env,
    createMockCtx(),
  );
  assert.equal(prmRes.status, 200);
  const prm = await prmRes.json();
  assert.equal(prm.resource, 'https://mcp.forms.coachmax.training/mcp');
  assert.ok(prm.authorization_servers.includes('https://mcp.forms.coachmax.training'));

  const asRes = await worker.fetch(
    new Request('https://mcp.forms.coachmax.training/.well-known/oauth-authorization-server'),
    env,
    createMockCtx(),
  );
  assert.equal(asRes.status, 200);
  const asMeta = await asRes.json();
  assert.equal(asMeta.authorization_endpoint, 'https://mcp.forms.coachmax.training/authorize');
  assert.equal(asMeta.token_endpoint, 'https://mcp.forms.coachmax.training/token');
  assert.equal(asMeta.registration_endpoint, 'https://mcp.forms.coachmax.training/register');
});

test('DCR + /authorize renders Cloudflare Access consent screen', async () => {
  const env = createMockEnv();
  const regRes = await worker.fetch(
    new Request('https://mcp.forms.coachmax.training/register', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        client_name: 'Claude Desktop Test',
        redirect_uris: ['http://127.0.0.1:43210/callback'],
        grant_types: ['authorization_code', 'refresh_token'],
        response_types: ['code'],
        token_endpoint_auth_method: 'none',
      }),
    }),
    env,
    createMockCtx(),
  );
  assert.equal(regRes.status, 201);
  const client = await regRes.json();
  assert.ok(client.client_id);

  const authUrl = new URL('https://mcp.forms.coachmax.training/authorize');
  authUrl.searchParams.set('response_type', 'code');
  authUrl.searchParams.set('client_id', client.client_id);
  authUrl.searchParams.set('redirect_uri', 'http://127.0.0.1:43210/callback');
  authUrl.searchParams.set('scope', 'openid email');
  authUrl.searchParams.set('code_challenge', 'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM');
  authUrl.searchParams.set('code_challenge_method', 'S256');
  authUrl.searchParams.set('state', 'client-state-123');

  const authRes = await worker.fetch(new Request(authUrl), env, createMockCtx());
  assert.equal(authRes.status, 200);
  const html = await authRes.text();
  assert.match(html, /Authorize OpenForm MCP/);
  assert.match(html, /Claude Desktop Test/);
  assert.match(html, /Continue with Access/);
});

test('verifyAccessIdToken verifies RS256 JWT against JWKS and rejects bad audience', async () => {
  const keyPair = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' },
    true,
    ['sign', 'verify'],
  );
  const publicJwk = await crypto.subtle.exportKey('jwk', keyPair.publicKey);
  const b64u = (buf) =>
    Buffer.from(buf).toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');

  const header = b64u(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'k1' }));
  const now = Math.floor(Date.now() / 1000);
  const payload = b64u(
    JSON.stringify({
      iss: 'https://quiet-heart-ed97.cloudflareaccess.com/cdn-cgi/access/sso/oidc/cid-1',
      aud: 'cid-1',
      sub: 'user-123',
      email: 'andy@bluewire.net.nz',
      name: 'Andy',
      exp: now + 300,
    }),
  );
  const sig = await crypto.subtle.sign('RSASSA-PKCS1-v1_5', keyPair.privateKey, new TextEncoder().encode(`${header}.${payload}`));
  const jwt = `${header}.${payload}.${b64u(new Uint8Array(sig))}`;

  const mockFetch = async () =>
    new Response(JSON.stringify({ keys: [{ ...publicJwk, kid: 'k1', alg: 'RS256' }] }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });

  const claims = await verifyAccessIdToken(jwt, {
    jwksUri: 'https://example.test/jwks',
    expectedIssuer: 'https://quiet-heart-ed97.cloudflareaccess.com/cdn-cgi/access/sso/oidc/cid-1',
    expectedAudience: 'cid-1',
    fetchFn: mockFetch,
  });
  assert.equal(claims.email, 'andy@bluewire.net.nz');

  await assert.rejects(
    verifyAccessIdToken(jwt, {
      jwksUri: 'https://example.test/jwks',
      expectedIssuer: 'https://quiet-heart-ed97.cloudflareaccess.com/cdn-cgi/access/sso/oidc/cid-1',
      expectedAudience: 'wrong-cid',
      fetchFn: mockFetch,
    }),
    /audience mismatch/,
  );
});

test('MCP lifecycle with static MCP_API_KEY fallback works end-to-end', async () => {
  const env = createMockEnv();

  const initRes = await rpc(env, { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18' } });
  assert.equal(initRes.status, 200);
  const initJson = await initRes.json();
  assert.equal(initJson.result.serverInfo.name, 'openform-mcp');

  const toolsRes = await rpc(env, { jsonrpc: '2.0', id: 2, method: 'tools/list' });
  const toolsJson = await toolsRes.json();
  assert.equal(toolsJson.result.tools.length, 19);

  const createRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 3,
    method: 'tools/call',
    params: {
      name: 'create_form',
      arguments: {
        title: 'Client Intake',
        status: 'published',
        questions: [
          { id: 'q1', type: 'short_text', title: 'Name', required: true },
          { id: 'q2', type: 'rating', title: 'Readiness', required: true, minValue: 1, maxValue: 5 },
        ],
      },
    },
  });
  const createJson = await createRes.json();
  assert.equal(createJson.result.isError, false);
  const form = JSON.parse(createJson.result.content[0].text);
  assert.equal(form.slug, 'client-intake');

  const submitRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 4,
    method: 'tools/call',
    params: { name: 'submit_response', arguments: { slug: 'client-intake', answers: { Name: 'Alex', Readiness: 5 } } },
  });
  assert.equal((await submitRes.json()).result.isError, false);

  const summaryRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 5,
    method: 'tools/call',
    params: { name: 'get_form_summary', arguments: { slug: 'client-intake' } },
  });
  const summary = JSON.parse((await summaryRes.json()).result.content[0].text);
  assert.equal(summary.total_responses, 1);
  assert.equal(summary.questions[1].average, 5);
});

test('helpers validate questions, slugify, and escape CSV properly', () => {
  assert.equal(slugify('Hello, World! 2026'), 'hello-world-2026');
  assert.throws(() => validateQuestion({ type: 'dropdown', title: 'Pick' }), /requires an options array/);
  const csv = buildResponsesCsv(
    {
      id: 'f1',
      user_id: 'u1',
      title: 'T',
      description: null,
      slug: 't',
      status: 'published',
      theme: 'minimal',
      questions: [{ id: 'q1', type: 'short_text', title: 'Note', required: false }],
      thank_you_message: 'ty',
      created_at: '2026-01-01',
      updated_at: '2026-01-01',
    },
    [{ id: 'r1', form_id: 'f1', submitted_at: '2026-01-02', answers: { q1: 'a,"b"\nc' } }],
  );
  assert.equal(csv, 'response_id,submitted_at,Note\nr1,2026-01-02,"a,""b""\nc"');
  const summary = buildFormSummary(
    {
      id: 'f1',
      user_id: 'u1',
      title: 'T',
      description: null,
      slug: 't',
      status: 'published',
      theme: 'minimal',
      questions: [{ id: 'q1', type: 'yes_no', title: 'Ready?', required: true }],
      thank_you_message: 'ty',
      created_at: '2026-01-01',
      updated_at: '2026-01-01',
    },
    [{ id: 'r1', form_id: 'f1', submitted_at: '2026-01-02', answers: { q1: 'yes' } }],
  );
  assert.equal(summary.total_responses, 1);
});

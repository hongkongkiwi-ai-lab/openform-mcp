import test from 'node:test';
import assert from 'node:assert/strict';
import worker from '../src/index.ts';
import { buildFormSummary, buildResponsesCsv, slugify, validateQuestion } from '../src/db.ts';

function createMockEnv(overrides = {}) {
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
          if (sql.includes('FROM users WHERE id = ?')) {
            return users.find((u) => u.id === bound[0]) ?? null;
          }
          if (sql.includes('FROM users ORDER BY')) {
            return users[0] ?? null;
          }
          if (sql.includes('FROM forms WHERE id = ?')) {
            return forms.get(bound[0]) ?? null;
          }
          if (sql.includes('FROM forms WHERE slug = ?')) {
            return [...forms.values()].find((f) => f.slug === bound[0]) ?? null;
          }
          if (sql.includes('FROM forms WHERE user_id = ? AND slug = ?')) {
            return [...forms.values()].find((f) => f.user_id === bound[0] && f.slug === bound[1]) ?? null;
          }
          if (sql.includes('SELECT COUNT(*) AS count FROM responses WHERE form_id = ?')) {
            const count = [...responses.values()].filter((r) => r.form_id === bound[0]).length;
            return { count };
          }
          if (sql.includes('SELECT COUNT(*) AS count FROM responses')) {
            return { count: responses.size };
          }
          if (sql.includes('FROM responses WHERE id = ?')) {
            return responses.get(bound[0]) ?? null;
          }
          return null;
        },
        async all() {
          if (sql.includes('SELECT status, COUNT(*) AS count FROM forms')) {
            const counts = new Map();
            for (const f of forms.values()) {
              counts.set(f.status, (counts.get(f.status) ?? 0) + 1);
            }
            return { results: [...counts.entries()].map(([status, count]) => ({ status, count })) };
          }
          if (sql.includes('SELECT form_id, COUNT(*) AS count FROM responses')) {
            const counts = new Map();
            for (const r of responses.values()) {
              if (bound.includes(r.form_id)) {
                counts.set(r.form_id, (counts.get(r.form_id) ?? 0) + 1);
              }
            }
            return { results: [...counts.entries()].map(([form_id, count]) => ({ form_id, count })) };
          }
          if (sql.includes('SELECT * FROM forms')) {
            let list = [...forms.values()];
            if (sql.includes('status = ?')) {
              list = list.filter((f) => f.status === bound[0]);
            }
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
    OPENFORM_URL: 'https://forms.coachmax.training',
    MCP_API_KEY: 'test-secret-key',
    ...overrides,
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
  return worker.fetch(req, env);
}

test('health endpoint returns ok without auth', async () => {
  const env = createMockEnv();
  const res = await worker.fetch(new Request('https://mcp.forms.coachmax.training/health'), env);
  assert.equal(res.status, 200);
  const data = await res.json();
  assert.equal(data.name, 'openform-mcp');
  assert.equal(data.auth_required, true);
});

test('POST /mcp rejects missing or invalid bearer token', async () => {
  const env = createMockEnv();
  const r1 = await worker.fetch(
    new Request('https://mcp.forms.coachmax.training/mcp', { method: 'POST', body: '{}' }),
    env
  );
  assert.equal(r1.status, 401);

  const r2 = await rpc(env, { jsonrpc: '2.0', id: 1, method: 'ping' }, { Authorization: 'Bearer wrong' });
  assert.equal(r2.status, 401);
});

test('MCP lifecycle: initialize, tools/list, create_form, submit_response, summary, csv', async () => {
  const env = createMockEnv();

  const initRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 1,
    method: 'initialize',
    params: { protocolVersion: '2025-06-18' },
  });
  assert.equal(initRes.status, 200);
  const initJson = await initRes.json();
  assert.equal(initJson.result.serverInfo.name, 'openform-mcp');

  const notifRes = await rpc(env, { jsonrpc: '2.0', method: 'notifications/initialized' });
  assert.equal(notifRes.status, 202);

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
  assert.equal(form.public_url, 'https://forms.coachmax.training/f/client-intake');

  const submitRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 4,
    method: 'tools/call',
    params: {
      name: 'submit_response',
      arguments: {
        slug: 'client-intake',
        answers: { Name: 'Alex', Readiness: 5 },
      },
    },
  });
  const submitJson = await submitRes.json();
  assert.equal(submitJson.result.isError, false);

  const summaryRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 5,
    method: 'tools/call',
    params: { name: 'get_form_summary', arguments: { slug: 'client-intake' } },
  });
  const summary = JSON.parse((await summaryRes.json()).result.content[0].text);
  assert.equal(summary.total_responses, 1);
  assert.equal(summary.questions[1].average, 5);

  const csvRes = await rpc(env, {
    jsonrpc: '2.0',
    id: 6,
    method: 'tools/call',
    params: { name: 'export_responses_csv', arguments: { slug: 'client-intake' } },
  });
  const csvData = JSON.parse((await csvRes.json()).result.content[0].text);
  assert.match(csvData.csv, /response_id,submitted_at,Name,Readiness/);
  assert.match(csvData.csv, /Alex,5/);
});

test('helpers validate questions, slugify, and escape CSV properly', () => {
  assert.equal(slugify('Hello, World! 2026'), 'hello-world-2026');
  assert.throws(() => validateQuestion({ type: 'dropdown', title: 'Pick one' }), /options/);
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
    [{ id: 'r1', form_id: 'f1', submitted_at: '2026-01-02', answers: { q1: 'a, "b"\nc' } }]
  );
  assert.equal(csv, 'response_id,submitted_at,Note\nr1,2026-01-02,"a, ""b""\nc"');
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
    [{ id: 'r1', form_id: 'f1', submitted_at: '2026-01-02', answers: { q1: 'yes' } }]
  );
  assert.equal(summary.total_responses, 1);
});

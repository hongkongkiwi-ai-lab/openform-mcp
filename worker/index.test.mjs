import test from "node:test";
import assert from "node:assert/strict";
import { DatabaseSync } from "node:sqlite";
import worker from "./src/index.js";

const SCHEMA_SQL = `
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS users (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  password_hash TEXT,
  full_name TEXT,
  avatar_url TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE TABLE IF NOT EXISTS forms (
  id TEXT PRIMARY KEY,
  user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  title TEXT NOT NULL DEFAULT 'Untitled Form',
  description TEXT,
  slug TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'published', 'closed')),
  theme TEXT NOT NULL DEFAULT 'minimal' CHECK (theme IN ('midnight', 'ocean', 'sunset', 'forest', 'lavender', 'minimal')),
  questions TEXT NOT NULL DEFAULT '[]',
  thank_you_message TEXT NOT NULL DEFAULT 'Thank you for your response!',
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  UNIQUE(user_id, slug)
);
CREATE TABLE IF NOT EXISTS responses (
  id TEXT PRIMARY KEY,
  form_id TEXT NOT NULL REFERENCES forms(id) ON DELETE CASCADE,
  answers TEXT NOT NULL DEFAULT '{}',
  submitted_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX IF NOT EXISTS idx_responses_form_id ON responses(form_id);
CREATE INDEX IF NOT EXISTS idx_responses_submitted_at ON responses(submitted_at DESC);
CREATE INDEX IF NOT EXISTS idx_forms_user_id ON forms(user_id);
CREATE INDEX IF NOT EXISTS idx_forms_status ON forms(status);
`;

function createMockD1() {
  const sqlite = new DatabaseSync(":memory:");
  sqlite.exec(SCHEMA_SQL);

  function makePrepared(sql, boundParams = []) {
    return {
      bind(...params) {
        return makePrepared(sql, params);
      },
      async all() {
        const stmt = sqlite.prepare(sql);
        const results = stmt.all(...boundParams);
        return { success: true, results, meta: { changes: 0 } };
      },
      async first() {
        const stmt = sqlite.prepare(sql);
        const row = stmt.get(...boundParams);
        return row ?? null;
      },
      async run() {
        const stmt = sqlite.prepare(sql);
        const info = stmt.run(...boundParams);
        return { success: true, meta: { changes: Number(info.changes ?? 0) } };
      },
    };
  }

  return {
    prepare(sql) {
      return makePrepared(sql);
    },
    _sqlite: sqlite,
  };
}

function createMockR2(initialObjects = []) {
  const store = new Map();
  for (const obj of initialObjects) {
    store.set(obj.key, {
      key: obj.key,
      size: obj.size ?? 128,
      uploaded: obj.uploaded ?? new Date("2025-01-15T12:00:00.000Z"),
      etag: obj.etag ?? `"etag-${obj.key}"`,
      httpMetadata: { contentType: obj.contentType ?? "application/octet-stream" },
    });
  }

  return {
    async list({ prefix = "", limit = 1000, cursor } = {}) {
      const sorted = [...store.values()]
        .filter((o) => !prefix || o.key.startsWith(prefix))
        .sort((a, b) => a.key.localeCompare(b.key));
      const filtered = cursor ? sorted.filter((o) => o.key > cursor) : sorted;
      const truncated = filtered.length > limit;
      const objects = filtered.slice(0, limit);
      const nextCursor = truncated ? objects[objects.length - 1].key : undefined;
      return { objects, truncated, cursor: nextCursor };
    },
    async delete(keyOrKeys) {
      const keys = Array.isArray(keyOrKeys) ? keyOrKeys : [keyOrKeys];
      for (const k of keys) {
        store.delete(k);
      }
    },
    _store: store,
  };
}

function createEnv(overrides = {}) {
  return {
    DB: createMockD1(),
    BUCKET: createMockR2(),
    OPENFORM_URL: "https://forms.coachmax.training",
    ...overrides,
  };
}

async function rpc(env, body, headers = {}) {
  const req = new Request("https://worker.example.com/mcp", {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
  return worker.fetch(req, env);
}

async function callToolRpc(env, name, args = {}, id = 1, headers = {}) {
  const res = await rpc(
    env,
    {
      jsonrpc: "2.0",
      id,
      method: "tools/call",
      params: { name, arguments: args },
    },
    headers
  );
  assert.equal(res.status, 200);
  const payload = await res.json();
  assert.equal(payload.id, id);
  assert.ok(payload.result, `Expected result, got ${JSON.stringify(payload)}`);
  const text = payload.result.content[0].text;
  return {
    isError: payload.result.isError,
    text,
    data: payload.result.isError ? null : JSON.parse(text),
  };
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

test("GET /health returns ok without auth even when MCP_TOKEN is configured", async () => {
  const env = createEnv({ MCP_TOKEN: "secret-token-123" });
  const res = await worker.fetch(new Request("https://worker.example.com/health"), env);
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.deepEqual(body, {
    status: "ok",
    server: "openform-mcp",
    version: "0.1.0",
  });
});

test("Bearer and X-API-Key authentication on /mcp", async () => {
  const env = createEnv({ MCP_TOKEN: "secret-token-123" });
  const initBody = { jsonrpc: "2.0", id: 1, method: "initialize", params: {} };

  // Missing auth
  const unauth = await rpc(env, initBody);
  assert.equal(unauth.status, 401);
  assert.equal(unauth.headers.get("www-authenticate"), "Bearer");
  const unauthJson = await unauth.json();
  assert.equal(unauthJson.error.code, -32001);

  // Wrong token
  const wrong = await rpc(env, initBody, { authorization: "Bearer wrong" });
  assert.equal(wrong.status, 401);

  // Valid Bearer token
  const bearerOk = await rpc(env, initBody, { authorization: "Bearer secret-token-123" });
  assert.equal(bearerOk.status, 200);

  // Valid X-API-Key header
  const apiKeyOk = await rpc(env, initBody, { "x-api-key": "secret-token-123" });
  assert.equal(apiKeyOk.status, 200);

  // Auth on GET /mcp and DELETE /mcp
  const getUnauth = await worker.fetch(new Request("https://worker.example.com/mcp"), env);
  assert.equal(getUnauth.status, 401);

  const getAuthed = await worker.fetch(
    new Request("https://worker.example.com/mcp", {
      headers: { authorization: "Bearer secret-token-123" },
    }),
    env
  );
  assert.equal(getAuthed.status, 405);
  assert.equal(getAuthed.headers.get("allow"), "POST, DELETE");

  const delAuthed = await worker.fetch(
    new Request("https://worker.example.com/mcp", {
      method: "DELETE",
      headers: { authorization: "Bearer secret-token-123" },
    }),
    env
  );
  assert.equal(delAuthed.status, 200);
});

test("initialize, notifications, and tools/list", async () => {
  const env = createEnv();

  const initRes = await rpc(env, {
    jsonrpc: "2.0",
    id: 1,
    method: "initialize",
    params: { protocolVersion: "2024-11-05" },
  });
  assert.equal(initRes.status, 200);
  const initJson = await initRes.json();
  assert.equal(initJson.result.protocolVersion, "2024-11-05");
  assert.equal(initJson.result.serverInfo.name, "openform-mcp");
  assert.equal(initJson.result.serverInfo.version, "0.1.0");

  // Unsupported version falls back to latest supported
  const fallbackRes = await rpc(env, {
    jsonrpc: "2.0",
    id: 2,
    method: "initialize",
    params: { protocolVersion: "1999-01-01" },
  });
  const fallbackJson = await fallbackRes.json();
  assert.equal(fallbackJson.result.protocolVersion, "2025-06-18");

  // Notification returns 202 Accepted
  const notifRes = await rpc(env, {
    jsonrpc: "2.0",
    method: "notifications/initialized",
  });
  assert.equal(notifRes.status, 202);

  // tools/list returns all 19 tools
  const toolsRes = await rpc(env, { jsonrpc: "2.0", id: 3, method: "tools/list" });
  assert.equal(toolsRes.status, 200);
  const toolsJson = await toolsRes.json();
  const names = toolsJson.result.tools.map((t) => t.name);
  assert.equal(names.length, 19);
  for (const expected of [
    "get_stats",
    "list_forms",
    "get_form",
    "create_form",
    "update_form",
    "set_form_status",
    "add_question",
    "update_question",
    "delete_question",
    "duplicate_form",
    "delete_form",
    "list_responses",
    "get_response",
    "get_form_summary",
    "export_responses_csv",
    "submit_response",
    "delete_response",
    "list_files",
    "delete_file",
  ]) {
    assert.ok(names.includes(expected), `Missing tool ${expected}`);
  }
});

test("core form lifecycle, questions, submissions, summary, CSV, and R2 cleanup", async () => {
  const env = createEnv();

  // 1. Validation failure on dropdown without options
  const badCreate = await callToolRpc(env, "create_form", {
    title: "Bad Form",
    questions: [{ type: "dropdown", title: "Pick one", required: true }],
  });
  assert.equal(badCreate.isError, true);
  assert.match(badCreate.text, /requires an options array/);

  // 2. Create form
  const created = await callToolRpc(env, "create_form", {
    title: "Customer Feedback",
    description: "Tell us what you think",
    theme: "ocean",
    questions: [
      { id: "q-name", type: "short_text", title: "Your Name", required: true },
      { id: "q-score", type: "rating", title: "Score", required: true, minValue: 1, maxValue: 5 },
      {
        id: "q-plan",
        type: "dropdown",
        title: "Plan",
        required: false,
        options: ["Free", "Pro"],
      },
    ],
  });
  assert.equal(created.isError, false);
  const formId = created.data.id;
  assert.equal(created.data.slug, "customer-feedback");
  assert.equal(created.data.status, "draft");
  assert.equal(created.data.public_url, "https://forms.coachmax.training/f/customer-feedback");

  // 3. Submit fails while draft
  const draftSubmit = await callToolRpc(env, "submit_response", {
    slug: "customer-feedback",
    answers: { "Your Name": "Alice", Score: 5 },
  });
  assert.equal(draftSubmit.isError, true);
  assert.match(draftSubmit.text, /not accepting responses/);

  // 4. Add, update, and delete a question
  const added = await callToolRpc(env, "add_question", {
    form_id: formId,
    question: { id: "q-notes", type: "long_text", title: "Notes", required: false },
  });
  assert.equal(added.isError, false);
  assert.equal(added.data.questions.length, 4);

  const updatedQ = await callToolRpc(env, "update_question", {
    form_id: formId,
    question_id: "q-notes",
    title: "Additional Notes",
  });
  assert.equal(updatedQ.isError, false);
  assert.equal(updatedQ.data.updated_question.title, "Additional Notes");

  const deletedQ = await callToolRpc(env, "delete_question", {
    form_id: formId,
    question_id: "q-notes",
  });
  assert.equal(deletedQ.isError, false);
  assert.equal(deletedQ.data.remaining_questions, 3);

  // 5. Publish form
  const published = await callToolRpc(env, "set_form_status", {
    id: formId,
    status: "published",
  });
  assert.equal(published.isError, false);
  assert.equal(published.data.status, "published");

  // 6. Required validation on submit
  const missingReq = await callToolRpc(env, "submit_response", {
    form_id: formId,
    answers: { "Your Name": "Bob" },
  });
  assert.equal(missingReq.isError, true);
  assert.match(missingReq.text, /Missing required answers: Score/);

  // 7. Submit two responses (mixing title & ID keys)
  const sub1 = await callToolRpc(env, "submit_response", {
    slug: "customer-feedback",
    answers: { "Your Name": "Alice", Score: 5, Plan: "Pro" },
  });
  assert.equal(sub1.isError, false);
  assert.equal(sub1.data.labeled_answers["Your Name"], "Alice");

  const sub2 = await callToolRpc(env, "submit_response", {
    form_id: formId,
    answers: { "q-name": "Bob", "q-score": 3, "q-plan": "Free" },
  });
  assert.equal(sub2.isError, false);

  // 8. List & get responses
  const listedResp = await callToolRpc(env, "list_responses", { form_id: formId });
  assert.equal(listedResp.isError, false);
  assert.equal(listedResp.data.total, 2);

  const gotResp = await callToolRpc(env, "get_response", { id: sub1.data.id });
  assert.equal(gotResp.isError, false);
  assert.equal(gotResp.data.labeled_answers.Score, 5);

  // 9. Summary analytics
  const summary = await callToolRpc(env, "get_form_summary", { form_id: formId });
  assert.equal(summary.isError, false);
  assert.equal(summary.data.total_responses, 2);
  const scoreSummary = summary.data.questions.find((q) => q.id === "q-score");
  assert.equal(scoreSummary.numeric.average, 4);
  assert.equal(scoreSummary.numeric.min, 3);
  assert.equal(scoreSummary.numeric.max, 5);
  const planSummary = summary.data.questions.find((q) => q.id === "q-plan");
  assert.deepEqual(planSummary.option_counts, { Pro: 1, Free: 1 });

  // 10. Export CSV
  const csvRes = await callToolRpc(env, "export_responses_csv", { form_id: formId });
  assert.equal(csvRes.isError, false);
  assert.equal(csvRes.data.row_count, 2);
  assert.match(csvRes.data.csv, /^response_id,submitted_at,Your Name,Score,Plan/m);
  assert.match(csvRes.data.csv, /Alice,5,Pro/);

  // 11. Duplicate & list_forms
  const dup = await callToolRpc(env, "duplicate_form", { id: formId });
  assert.equal(dup.isError, false);
  assert.equal(dup.data.status, "draft");
  assert.equal(dup.data.title, "Customer Feedback (Copy)");

  const listPublished = await callToolRpc(env, "list_forms", {
    status: "published",
    search: "feedback",
  });
  assert.equal(listPublished.isError, false);
  assert.equal(listPublished.data.total, 1);

  // 12. R2 list_files, stats, and delete_form with delete_files=true
  env.BUCKET = createMockR2([
    { key: `uploads/${formId}/doc.pdf`, size: 2048, contentType: "application/pdf" },
    { key: `uploads/other-form/img.png`, size: 512, contentType: "image/png" },
  ]);

  const files = await callToolRpc(env, "list_files", { form_id: formId });
  assert.equal(files.isError, false);
  assert.equal(files.data.files.length, 1);
  assert.equal(
    files.data.files[0].url,
    `https://forms.coachmax.training/api/files/uploads/${formId}/doc.pdf`
  );

  const stats = await callToolRpc(env, "get_stats");
  assert.equal(stats.isError, false);
  assert.equal(stats.data.total_forms, 2);
  assert.equal(stats.data.total_responses, 2);
  assert.equal(stats.data.uploaded_files_count, 2);

  const delForm = await callToolRpc(env, "delete_form", {
    id: formId,
    delete_files: true,
  });
  assert.equal(delForm.isError, false);
  assert.equal(delForm.data.deleted, true);
  assert.equal(delForm.data.deleted_files, 1);
  assert.equal(env.BUCKET._store.has(`uploads/${formId}/doc.pdf`), false);
  assert.equal(env.BUCKET._store.has("uploads/other-form/img.png"), true);

  // 13. Delete remaining file directly
  const delFile = await callToolRpc(env, "delete_file", { key: "uploads/other-form/img.png" });
  assert.equal(delFile.isError, false);
  assert.equal(env.BUCKET._store.size, 0);
});

test("MCP resources/list, resources/templates/list, and resources/read", async () => {
  const env = createEnv();
  await callToolRpc(env, "create_form", {
    title: "Resource Form",
    slug: "resource-form",
    status: "published",
  });

  const listRes = await rpc(env, { jsonrpc: "2.0", id: 10, method: "resources/list" });
  const listJson = await listRes.json();
  assert.equal(listJson.result.resources.length, 2);

  const tplRes = await rpc(env, { jsonrpc: "2.0", id: 11, method: "resources/templates/list" });
  const tplJson = await tplRes.json();
  assert.equal(tplJson.result.resourceTemplates.length, 3);

  const readRes = await rpc(env, {
    jsonrpc: "2.0",
    id: 12,
    method: "resources/read",
    params: { uri: "openform://forms/resource-form" },
  });
  const readJson = await readRes.json();
  const parsed = JSON.parse(readJson.result.contents[0].text);
  assert.equal(parsed.slug, "resource-form");
});

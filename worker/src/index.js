export const SERVER_NAME = "openform-mcp";
export const SERVER_VERSION = "0.1.0";
export const PROTOCOL_VERSION = "2025-06-18";
export const SUPPORTED_VERSIONS = ["2025-06-18", "2025-03-26", "2024-11-05"];
export const DEFAULT_OPENFORM_URL = "https://forms.coachmax.training";

export const QUESTION_TYPES = [
  "short_text",
  "long_text",
  "dropdown",
  "checkboxes",
  "email",
  "phone",
  "number",
  "date",
  "rating",
  "opinion_scale",
  "yes_no",
  "file_upload",
  "url",
];

export const FORM_STATUSES = ["draft", "published", "closed"];

export const THEME_PRESETS = [
  "midnight",
  "ocean",
  "sunset",
  "forest",
  "lavender",
  "minimal",
];

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

function nowIso() {
  return new Date().toISOString();
}

function asNonEmptyStr(val) {
  if (typeof val !== "string") return null;
  const trimmed = val.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function asRawStr(val) {
  return typeof val === "string" ? val : null;
}

function asInt(val) {
  if (typeof val === "number" && Number.isInteger(val) && val >= 0) return val;
  return null;
}

function asFiniteNumber(val) {
  return typeof val === "number" && Number.isFinite(val) ? val : null;
}

function normalizeBaseUrl(raw) {
  const s = asNonEmptyStr(raw) ?? DEFAULT_OPENFORM_URL;
  return s.replace(/\/+$/, "");
}

function publicFormUrl(baseUrl, slug) {
  return `${baseUrl}/f/${encodeURIComponent(slug)}`;
}

function valueToJsString(val) {
  if (val === null || val === undefined) return "";
  if (typeof val === "string") return val;
  if (typeof val === "number" || typeof val === "boolean") return String(val);
  return JSON.stringify(val);
}

function formatJsNumber(n) {
  if (Number.isInteger(n)) return String(n);
  return String(n);
}

function parseNumericAnswer(val) {
  if (typeof val === "number" && Number.isFinite(val)) return val;
  if (typeof val === "string") {
    const trimmed = val.trim();
    if (!trimmed) return null;
    const n = Number(trimmed);
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

function slugify(input) {
  const lower = String(input ?? "").toLowerCase();
  let out = "";
  let prevDash = false;
  for (const ch of lower) {
    if ((ch >= "a" && ch <= "z") || (ch >= "0" && ch <= "9")) {
      out += ch;
      prevDash = false;
    } else if (!prevDash && out.length > 0) {
      out += "-";
      prevDash = true;
    }
  }
  const cleaned = out.replace(/^-+|-+$/g, "");
  const truncated = cleaned.slice(0, 48).replace(/^-+|-+$/g, "");
  if (!truncated) {
    return `form-${crypto.randomUUID().slice(0, 8)}`;
  }
  return truncated;
}

function constantTimeEqual(a, b) {
  const enc = new TextEncoder();
  const ab = enc.encode(a);
  const bb = enc.encode(b);
  if (ab.length !== bb.length) return false;
  let diff = 0;
  for (let i = 0; i < ab.length; i++) {
    diff |= ab[i] ^ bb[i];
  }
  return diff === 0;
}

// ---------------------------------------------------------------------------
// Question Validation
// ---------------------------------------------------------------------------

function validateQuestion(raw, index) {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error(`Question ${index + 1} must be an object`);
  }
  const label = asNonEmptyStr(raw.title) ?? `Question ${index + 1}`;

  const qType = asRawStr(raw.type) ?? "";
  if (!QUESTION_TYPES.includes(qType)) {
    throw new Error(
      `Invalid question type "${qType}" for "${label}". Allowed: ${QUESTION_TYPES.join(", ")}`
    );
  }

  const id = asNonEmptyStr(raw.id) ?? crypto.randomUUID();
  const title = asNonEmptyStr(raw.title);
  if (!title) {
    throw new Error(`Question ${index + 1} is missing a non-empty "title"`);
  }

  const required = Boolean(raw.required);

  let options;
  if (Array.isArray(raw.options)) {
    const cleaned = raw.options
      .map((item) => valueToJsString(item).trim())
      .filter((s) => s.length > 0);
    if (cleaned.length > 0) options = cleaned;
  }

  if ((qType === "dropdown" || qType === "checkboxes") && (!options || options.length === 0)) {
    throw new Error(`Question "${label}" (${qType}) requires an options array`);
  }

  const minValue = asFiniteNumber(raw.minValue);
  const maxValue = asFiniteNumber(raw.maxValue);

  let allowedFileTypes;
  if (Array.isArray(raw.allowedFileTypes)) {
    const cleaned = raw.allowedFileTypes
      .map((item) => valueToJsString(item).trim())
      .filter((s) => s.length > 0);
    if (cleaned.length > 0) allowedFileTypes = cleaned;
  }

  const maxFileSize = asFiniteNumber(raw.maxFileSize);
  const description = asNonEmptyStr(raw.description);
  const placeholder = asNonEmptyStr(raw.placeholder);

  const q = { id, type: qType, title, required };
  if (description !== null) q.description = description;
  if (options !== undefined) q.options = options;
  if (minValue !== null) q.minValue = minValue;
  if (maxValue !== null) q.maxValue = maxValue;
  if (allowedFileTypes !== undefined) q.allowedFileTypes = allowedFileTypes;
  if (maxFileSize !== null) q.maxFileSize = maxFileSize;
  if (placeholder !== null) q.placeholder = placeholder;
  return q;
}

function validateQuestions(raw) {
  if (!Array.isArray(raw)) {
    throw new Error("questions must be an array");
  }
  return raw.map((q, i) => validateQuestion(q, i));
}

// ---------------------------------------------------------------------------
// D1 Database Layer
// ---------------------------------------------------------------------------

async function d1Query(db, sql, params = []) {
  if (!db) throw new Error("D1 binding (env.DB) is not configured");
  const stmt = db.prepare(sql);
  const bound = params.length > 0 ? stmt.bind(...params) : stmt;
  const res = await bound.all();
  if (res && res.success === false) {
    throw new Error(res.error || "D1 query failed");
  }
  return res?.results ?? [];
}

async function d1Execute(db, sql, params = []) {
  if (!db) throw new Error("D1 binding (env.DB) is not configured");
  const stmt = db.prepare(sql);
  const bound = params.length > 0 ? stmt.bind(...params) : stmt;
  const res = await bound.run();
  if (res && res.success === false) {
    throw new Error(res.error || "D1 execution failed");
  }
  return res?.meta?.changes ?? 0;
}

function parseFormRow(row) {
  let questions = [];
  if (typeof row.questions === "string") {
    try {
      const parsed = JSON.parse(row.questions);
      if (Array.isArray(parsed)) questions = parsed;
    } catch {
      questions = [];
    }
  } else if (Array.isArray(row.questions)) {
    questions = row.questions;
  }

  return {
    id: String(row.id ?? ""),
    user_id: String(row.user_id ?? ""),
    title: String(row.title ?? "Untitled Form"),
    description: row.description ?? null,
    slug: String(row.slug ?? ""),
    status: String(row.status ?? "draft"),
    theme: String(row.theme ?? "minimal"),
    questions,
    thank_you_message: String(row.thank_you_message ?? "Thank you for your response!"),
    created_at: String(row.created_at ?? ""),
    updated_at: String(row.updated_at ?? ""),
  };
}

function parseResponseRow(row) {
  let answers = {};
  if (typeof row.answers === "string") {
    try {
      const parsed = JSON.parse(row.answers);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        answers = parsed;
      }
    } catch {
      answers = {};
    }
  } else if (row.answers && typeof row.answers === "object" && !Array.isArray(row.answers)) {
    answers = row.answers;
  }

  return {
    id: String(row.id ?? ""),
    form_id: String(row.form_id ?? ""),
    answers,
    submitted_at: String(row.submitted_at ?? ""),
  };
}

async function resolveOwnerUserId(db, defaultUserId) {
  const configured = asNonEmptyStr(defaultUserId);
  if (configured) return configured;

  const rows = await d1Query(db, "SELECT id FROM users ORDER BY created_at ASC LIMIT 1");
  if (rows.length > 0 && asNonEmptyStr(rows[0].id)) {
    return String(rows[0].id);
  }

  const now = nowIso();
  const id = "mcp-system";
  await d1Execute(
    db,
    "INSERT OR IGNORE INTO users (id, email, full_name, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
    [id, "mcp@coachmax.training", "OpenForm MCP", now, now]
  );
  return id;
}

async function getResponseCounts(db, formIds) {
  const counts = {};
  if (!formIds.length) return counts;
  const placeholders = formIds.map(() => "?").join(", ");
  const sql = `SELECT form_id, COUNT(*) AS cnt FROM responses WHERE form_id IN (${placeholders}) GROUP BY form_id`;
  const rows = await d1Query(db, sql, formIds);
  for (const row of rows) {
    counts[String(row.form_id)] = Number(row.cnt ?? 0);
  }
  return counts;
}

async function listForms(db, status, search) {
  const clauses = [];
  const params = [];

  if (status) {
    clauses.push("status = ?");
    params.push(status);
  }
  const searchTrimmed = asNonEmptyStr(search);
  if (searchTrimmed) {
    const pat = `%${searchTrimmed.toLowerCase()}%`;
    clauses.push(
      "(LOWER(title) LIKE ? OR LOWER(COALESCE(description, '')) LIKE ? OR LOWER(slug) LIKE ?)"
    );
    params.push(pat, pat, pat);
  }

  const whereClause = clauses.length ? `WHERE ${clauses.join(" AND ")}` : "";
  const sql = `SELECT * FROM forms ${whereClause} ORDER BY updated_at DESC`;
  const rows = await d1Query(db, sql, params);
  return rows.map(parseFormRow);
}

async function findForm(db, id, slug) {
  const idTrimmed = asNonEmptyStr(id);
  if (idTrimmed) {
    const rows = await d1Query(db, "SELECT * FROM forms WHERE id = ? LIMIT 1", [idTrimmed]);
    if (rows.length > 0) return parseFormRow(rows[0]);
  }
  const slugTrimmed = asNonEmptyStr(slug);
  if (slugTrimmed) {
    const rows = await d1Query(db, "SELECT * FROM forms WHERE slug = ? LIMIT 1", [slugTrimmed]);
    if (rows.length > 0) return parseFormRow(rows[0]);
  }
  return null;
}

async function requireForm(db, args) {
  const id = asRawStr(args.id);
  const formId = asRawStr(args.form_id);
  const slug = asRawStr(args.slug);
  const lookupId = id ?? formId;

  if (!asNonEmptyStr(lookupId) && !asNonEmptyStr(slug)) {
    throw new Error("Provide either id/form_id or slug");
  }
  const form = await findForm(db, lookupId, slug);
  if (!form) {
    throw new Error(`Form not found: ${lookupId ?? slug ?? ""}`);
  }
  return form;
}

async function ensureUniqueSlug(db, userId, baseSlug, excludeFormId = null) {
  let candidate = slugify(baseSlug);
  for (let i = 0; i < 20; i++) {
    const existing = excludeFormId
      ? await d1Query(
          db,
          "SELECT id FROM forms WHERE user_id = ? AND slug = ? AND id != ? LIMIT 1",
          [userId, candidate, excludeFormId]
        )
      : await d1Query(db, "SELECT id FROM forms WHERE user_id = ? AND slug = ? LIMIT 1", [
          userId,
          candidate,
        ]);
    if (existing.length === 0) return candidate;
    const prefix = slugify(baseSlug).slice(0, 39);
    const rand = crypto.randomUUID().slice(0, 6);
    candidate = `${prefix}-${rand}`;
  }
  const prefix = slugify(baseSlug).slice(0, 35);
  return `${prefix}-${Date.now()}`;
}

async function createFormRecord(db, defaultUserId, params) {
  const userId = await resolveOwnerUserId(db, defaultUserId);
  const id = crypto.randomUUID();
  const baseSlug = params.slug ?? params.title;
  const slug = await ensureUniqueSlug(db, userId, baseSlug, null);
  const now = nowIso();
  const questionsJson = JSON.stringify(params.questions);

  await d1Execute(
    db,
    "INSERT INTO forms (id, user_id, title, description, slug, status, theme, questions, thank_you_message, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    [
      id,
      userId,
      params.title,
      params.description ?? null,
      slug,
      params.status,
      params.theme,
      questionsJson,
      params.thank_you_message,
      now,
      now,
    ]
  );

  return {
    id,
    user_id: userId,
    title: params.title,
    description: params.description ?? null,
    slug,
    status: params.status,
    theme: params.theme,
    questions: params.questions,
    thank_you_message: params.thank_you_message,
    created_at: now,
    updated_at: now,
  };
}

async function updateFormRecord(db, existing, updates) {
  const nextTitle = updates.title !== undefined ? updates.title : existing.title;
  const nextDescription =
    updates.description !== undefined ? updates.description : existing.description;
  const nextSlug =
    updates.slug !== undefined ? slugify(updates.slug) : existing.slug;
  const nextStatus = updates.status !== undefined ? updates.status : existing.status;
  const nextTheme = updates.theme !== undefined ? updates.theme : existing.theme;
  const nextQuestions =
    updates.questions !== undefined ? updates.questions : existing.questions;
  const nextThankYou =
    updates.thank_you_message !== undefined
      ? updates.thank_you_message
      : existing.thank_you_message;
  const now = nowIso();
  const questionsJson = JSON.stringify(nextQuestions);

  try {
    await d1Execute(
      db,
      "UPDATE forms SET title = ?, description = ?, slug = ?, status = ?, theme = ?, questions = ?, thank_you_message = ?, updated_at = ? WHERE id = ?",
      [
        nextTitle,
        nextDescription ?? null,
        nextSlug,
        nextStatus,
        nextTheme,
        questionsJson,
        nextThankYou,
        now,
        existing.id,
      ]
    );
  } catch (err) {
    const msg = String(err?.message ?? err);
    if (msg.includes("UNIQUE constraint failed")) {
      throw new Error(`Slug "${nextSlug}" is already in use by another form`);
    }
    throw err;
  }

  return {
    id: existing.id,
    user_id: existing.user_id,
    title: nextTitle,
    description: nextDescription ?? null,
    slug: nextSlug,
    status: nextStatus,
    theme: nextTheme,
    questions: nextQuestions,
    thank_you_message: nextThankYou,
    created_at: existing.created_at,
    updated_at: now,
  };
}

async function deleteFormRecord(db, id) {
  const changes = await d1Execute(db, "DELETE FROM forms WHERE id = ?", [id]);
  return changes > 0;
}

async function listResponses(db, formId, opts = {}) {
  const clauses = ["form_id = ?"];
  const params = [formId];

  if (opts.since) {
    clauses.push("submitted_at >= ?");
    params.push(opts.since);
  }
  if (opts.until) {
    clauses.push("submitted_at <= ?");
    params.push(opts.until);
  }

  const whereClause = clauses.join(" AND ");
  const countRows = await d1Query(
    db,
    `SELECT COUNT(*) AS cnt FROM responses WHERE ${whereClause}`,
    params
  );
  const total = Number(countRows[0]?.cnt ?? 0);

  const limit = Math.min(Math.max(opts.limit ?? 100, 1), 1000);
  const offset = Math.max(opts.offset ?? 0, 0);

  const rows = await d1Query(
    db,
    `SELECT * FROM responses WHERE ${whereClause} ORDER BY submitted_at DESC LIMIT ? OFFSET ?`,
    [...params, limit, offset]
  );

  return { responses: rows.map(parseResponseRow), total };
}

async function getResponseById(db, id) {
  const rows = await d1Query(db, "SELECT * FROM responses WHERE id = ? LIMIT 1", [id]);
  if (rows.length === 0) return null;
  return parseResponseRow(rows[0]);
}

async function insertResponse(db, formId, answers) {
  const id = crypto.randomUUID();
  const now = nowIso();
  const answersJson = JSON.stringify(answers);
  await d1Execute(
    db,
    "INSERT INTO responses (id, form_id, answers, submitted_at) VALUES (?, ?, ?, ?)",
    [id, formId, answersJson, now]
  );
  return { id, form_id: formId, answers, submitted_at: now };
}

async function deleteResponseRecord(db, id) {
  const changes = await d1Execute(db, "DELETE FROM responses WHERE id = ?", [id]);
  return changes > 0;
}

// ---------------------------------------------------------------------------
// R2 Storage Layer
// ---------------------------------------------------------------------------

function normalizeR2Object(obj) {
  let uploaded = obj.uploaded;
  if (uploaded instanceof Date) {
    uploaded = uploaded.toISOString();
  } else if (typeof uploaded !== "string") {
    uploaded = uploaded ? String(uploaded) : nowIso();
  }
  return {
    key: String(obj.key),
    size: Number(obj.size ?? 0),
    uploaded,
    etag: obj.etag ?? obj.httpEtag ?? null,
    content_type: obj.httpMetadata?.contentType ?? obj.content_type ?? null,
  };
}

async function r2List(bucket, prefix, limit, cursor) {
  if (!bucket) throw new Error("R2 binding (env.BUCKET) is not configured");
  const opts = { limit: Math.min(Math.max(limit ?? 100, 1), 1000) };
  if (prefix) opts.prefix = prefix;
  if (cursor) opts.cursor = cursor;
  const listed = await bucket.list(opts);
  return {
    objects: (listed?.objects ?? []).map(normalizeR2Object),
    truncated: Boolean(listed?.truncated),
    cursor: listed?.cursor ?? null,
  };
}

async function r2Delete(bucket, key) {
  if (!bucket) throw new Error("R2 binding (env.BUCKET) is not configured");
  await bucket.delete(key);
}

// ---------------------------------------------------------------------------
// Formatting & Analytics
// ---------------------------------------------------------------------------

function formatFormSummaryRow(form, responseCount, baseUrl) {
  return {
    id: form.id,
    title: form.title,
    slug: form.slug,
    status: form.status,
    theme: form.theme,
    question_count: form.questions.length,
    response_count: responseCount,
    public_url: publicFormUrl(baseUrl, form.slug),
    created_at: form.created_at,
    updated_at: form.updated_at,
  };
}

function formatFullForm(form, responseCount, baseUrl) {
  return {
    id: form.id,
    user_id: form.user_id,
    title: form.title,
    description: form.description,
    slug: form.slug,
    status: form.status,
    theme: form.theme,
    questions: form.questions,
    thank_you_message: form.thank_you_message,
    public_url: publicFormUrl(baseUrl, form.slug),
    response_count: responseCount,
    created_at: form.created_at,
    updated_at: form.updated_at,
  };
}

function resolveResponseLabels(form, response) {
  const byId = new Map(form.questions.map((q) => [q.id, q.title]));
  const labeledAnswers = {};
  for (const [key, val] of Object.entries(response.answers)) {
    const label = byId.get(key) ?? key;
    labeledAnswers[label] = val;
  }
  return {
    id: response.id,
    form_id: response.form_id,
    submitted_at: response.submitted_at,
    answers: response.answers,
    labeled_answers: labeledAnswers,
  };
}

function buildFormSummary(form, responses) {
  const total = responses.length;
  const latestSubmittedAt = total > 0 ? responses[0].submitted_at : null;
  const oldestSubmittedAt = total > 0 ? responses[total - 1].submitted_at : null;

  const questionSummaries = form.questions.map((q) => {
    let answered = 0;
    const optionCounts = {};
    const numericValues = [];

    for (const r of responses) {
      const val = r.answers[q.id];
      if (val === undefined || val === null) continue;
      if (typeof val === "string" && val.trim() === "") continue;
      if (Array.isArray(val) && val.length === 0) continue;

      answered += 1;

      if (q.type === "dropdown" || q.type === "checkboxes" || q.type === "yes_no") {
        if (Array.isArray(val)) {
          for (const item of val) {
            const key = valueToJsString(item);
            optionCounts[key] = (optionCounts[key] ?? 0) + 1;
          }
        } else {
          const key = valueToJsString(val);
          optionCounts[key] = (optionCounts[key] ?? 0) + 1;
        }
      } else if (q.type === "rating" || q.type === "opinion_scale" || q.type === "number") {
        const num = parseNumericAnswer(val);
        if (num !== null) {
          numericValues.push(num);
          if (q.type === "rating" || q.type === "opinion_scale") {
            const key = formatJsNumber(num);
            optionCounts[key] = (optionCounts[key] ?? 0) + 1;
          }
        }
      }
    }

    const answerRate = total > 0 ? Math.round((answered / total) * 1000) / 10 : 0;

    const summary = {
      id: q.id,
      title: q.title,
      type: q.type,
      required: q.required,
      answered_count: answered,
      answer_rate: answerRate,
    };

    if (Object.keys(optionCounts).length > 0) {
      summary.option_counts = optionCounts;
    }

    if (numericValues.length > 0) {
      const sum = numericValues.reduce((acc, n) => acc + n, 0);
      const avg = Math.round((sum / numericValues.length) * 100) / 100;
      const min = Math.min(...numericValues);
      const max = Math.max(...numericValues);
      summary.numeric = { average: avg, min, max };
    }

    return summary;
  });

  return {
    form_id: form.id,
    title: form.title,
    slug: form.slug,
    status: form.status,
    total_responses: total,
    latest_submitted_at: latestSubmittedAt,
    oldest_submitted_at: oldestSubmittedAt,
    questions: questionSummaries,
  };
}

function escapeCsvCell(value) {
  if (value === undefined || value === null) return "";
  let s;
  if (Array.isArray(value)) {
    s = value.map(valueToJsString).join("; ");
  } else if (typeof value === "object") {
    s = JSON.stringify(value);
  } else {
    s = String(value);
  }
  if (s.includes(",") || s.includes('"') || s.includes("\n") || s.includes("\r")) {
    return `"${s.replace(/"/g, '""')}"`;
  }
  return s;
}

function buildResponsesCsv(form, responses) {
  const headers = ["response_id", "submitted_at", ...form.questions.map((q) => q.title)];
  const lines = [headers.map((h) => escapeCsvCell(h)).join(",")];
  for (const r of responses) {
    const cells = [
      escapeCsvCell(r.id),
      escapeCsvCell(r.submitted_at),
      ...form.questions.map((q) => escapeCsvCell(r.answers[q.id])),
    ];
    lines.push(cells.join(","));
  }
  return lines.join("\n");
}

async function computeStats(env) {
  const db = env.DB;
  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);

  const statusRows = await d1Query(db, "SELECT status, COUNT(*) AS cnt FROM forms GROUP BY status");
  const respRows = await d1Query(db, "SELECT COUNT(*) AS cnt FROM responses");
  const fileList = await r2List(env.BUCKET, null, 1000, null);
  const forms = await listForms(db, null, null);

  const byStatus = { draft: 0, published: 0, closed: 0 };
  let totalForms = 0;
  for (const row of statusRows) {
    const cnt = Number(row.cnt ?? 0);
    totalForms += cnt;
    const status = asRawStr(row.status);
    if (status && status in byStatus) {
      byStatus[status] = cnt;
    }
  }

  const totalResponses = Number(respRows[0]?.cnt ?? 0);
  const top = forms.slice(0, 5);
  const topIds = top.map((f) => f.id);
  const counts = await getResponseCounts(db, topIds);
  const recentForms = top.map((f) => formatFormSummaryRow(f, counts[f.id] ?? 0, baseUrl));

  return {
    openform_url: baseUrl,
    total_forms: totalForms,
    forms_by_status: byStatus,
    total_responses: totalResponses,
    uploaded_files_count: fileList.objects.length,
    uploaded_files_truncated: fileList.truncated,
    recent_forms: recentForms,
  };
}

// ---------------------------------------------------------------------------
// Tool Definitions (19 tools matching src/mcp.rs)
// ---------------------------------------------------------------------------

function questionSchema() {
  return {
    type: "object",
    required: ["type", "title"],
    properties: {
      id: { type: "string", description: "Optional question UUID (auto-generated if omitted)" },
      type: { type: "string", enum: QUESTION_TYPES },
      title: { type: "string", description: "Question label shown to respondents" },
      description: { type: "string", description: "Optional helper text" },
      required: { type: "boolean", default: false },
      options: {
        type: "array",
        items: { type: "string" },
        description: "Required for dropdown and checkboxes",
      },
      minValue: { type: "number", description: "Minimum value for rating/opinion_scale/number" },
      maxValue: { type: "number", description: "Maximum value for rating/opinion_scale/number" },
      allowedFileTypes: { type: "array", items: { type: "string" } },
      maxFileSize: { type: "number", description: "Max file size in MB for file_upload" },
      placeholder: { type: "string" },
    },
  };
}

export function toolDefinitions() {
  const qSchema = questionSchema();
  return [
    {
      name: "get_stats",
      description:
        "Get overall OpenForm workspace stats: form counts by status, total responses, uploaded file count, and recent forms.",
      inputSchema: { type: "object", properties: {} },
    },
    {
      name: "list_forms",
      description:
        "List all forms with response counts and public URLs. Supports filtering by status and search query.",
      inputSchema: {
        type: "object",
        properties: {
          status: { type: "string", enum: FORM_STATUSES },
          search: {
            type: "string",
            description: "Case-insensitive substring match against title, description, or slug",
          },
        },
      },
    },
    {
      name: "get_form",
      description:
        "Get full details of a form (including all questions, theme, status, response count, and public URL) by id or slug.",
      inputSchema: {
        type: "object",
        properties: {
          id: { type: "string", description: "Form UUID" },
          slug: { type: "string", description: "Form URL slug" },
        },
      },
    },
    {
      name: "create_form",
      description:
        "Create a new form with optional questions, theme, slug, and status. Returns the created form and its public URL.",
      inputSchema: {
        type: "object",
        required: ["title"],
        properties: {
          title: { type: "string" },
          description: { type: "string" },
          slug: { type: "string", description: "URL slug (auto-generated from title if omitted)" },
          status: { type: "string", enum: FORM_STATUSES, default: "draft" },
          theme: { type: "string", enum: THEME_PRESETS, default: "minimal" },
          questions: { type: "array", items: qSchema },
          thank_you_message: { type: "string" },
        },
      },
    },
    {
      name: "update_form",
      description:
        "Update an existing form metadata and/or replace its questions array. Identify the form by id or slug.",
      inputSchema: {
        type: "object",
        properties: {
          id: { type: "string" },
          slug: { type: "string", description: "Current form slug (used for lookup if id not provided)" },
          title: { type: "string" },
          description: { type: ["string", "null"] },
          new_slug: { type: "string", description: "New URL slug to assign" },
          status: { type: "string", enum: FORM_STATUSES },
          theme: { type: "string", enum: THEME_PRESETS },
          questions: { type: "array", items: qSchema },
          thank_you_message: { type: "string" },
        },
      },
    },
    {
      name: "set_form_status",
      description: "Publish, unpublish (draft), or close a form.",
      inputSchema: {
        type: "object",
        required: ["status"],
        properties: {
          id: { type: "string" },
          slug: { type: "string" },
          status: { type: "string", enum: FORM_STATUSES },
        },
      },
    },
    {
      name: "add_question",
      description: "Add a single question to an existing form at the end or at a specific 0-based index.",
      inputSchema: {
        type: "object",
        required: ["question"],
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
          index: { type: "integer", description: "Optional 0-based insertion index (defaults to end)" },
          question: qSchema,
        },
      },
    },
    {
      name: "update_question",
      description: "Update fields of a single question inside a form by question_id.",
      inputSchema: {
        type: "object",
        required: ["question_id"],
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
          question_id: { type: "string" },
          type: { type: "string", enum: QUESTION_TYPES },
          title: { type: "string" },
          description: { type: ["string", "null"] },
          required: { type: "boolean" },
          options: { type: "array", items: { type: "string" } },
          minValue: { type: "number" },
          maxValue: { type: "number" },
          allowedFileTypes: { type: "array", items: { type: "string" } },
          maxFileSize: { type: "number" },
          placeholder: { type: ["string", "null"] },
        },
      },
    },
    {
      name: "delete_question",
      description: "Remove a question from a form by question_id.",
      inputSchema: {
        type: "object",
        required: ["question_id"],
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
          question_id: { type: "string" },
        },
      },
    },
    {
      name: "duplicate_form",
      description:
        "Clone an existing form into a new draft form with fresh question IDs and a unique slug.",
      inputSchema: {
        type: "object",
        properties: {
          id: { type: "string" },
          slug: { type: "string" },
          title: { type: "string", description: 'Optional title for the copy (defaults to "<title> (Copy)")' },
          new_slug: { type: "string", description: "Optional slug for the copy" },
        },
      },
    },
    {
      name: "delete_form",
      description:
        "Permanently delete a form and all of its responses (and optionally its R2 uploads).",
      inputSchema: {
        type: "object",
        properties: {
          id: { type: "string" },
          slug: { type: "string" },
          delete_files: {
            type: "boolean",
            default: false,
            description: "Also delete uploaded files under uploads/<form_id>/ in R2",
          },
        },
      },
    },
    {
      name: "list_responses",
      description:
        "List submitted responses for a form with pagination, optional date filters, and resolved question labels.",
      inputSchema: {
        type: "object",
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
          limit: { type: "integer", default: 50, maximum: 1000 },
          offset: { type: "integer", default: 0 },
          since: { type: "string", description: "ISO-8601 lower bound on submitted_at" },
          until: { type: "string", description: "ISO-8601 upper bound on submitted_at" },
          resolve_labels: {
            type: "boolean",
            default: true,
            description: "Include labeled_answers keyed by question title",
          },
        },
      },
    },
    {
      name: "get_response",
      description: "Get a single response by id, with resolved question titles.",
      inputSchema: {
        type: "object",
        required: ["id"],
        properties: {
          id: { type: "string" },
        },
      },
    },
    {
      name: "get_form_summary",
      description:
        "Get aggregated analytics for a form: response counts, answer rates, option counts, and numeric averages.",
      inputSchema: {
        type: "object",
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
        },
      },
    },
    {
      name: "export_responses_csv",
      description: "Export all responses for a form as CSV text with question titles as headers.",
      inputSchema: {
        type: "object",
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
        },
      },
    },
    {
      name: "submit_response",
      description:
        "Submit a response to a published form. Keys in answers must match question IDs (or exact question titles).",
      inputSchema: {
        type: "object",
        required: ["answers"],
        properties: {
          form_id: { type: "string" },
          slug: { type: "string" },
          answers: { type: "object", additionalProperties: true },
        },
      },
    },
    {
      name: "delete_response",
      description: "Delete a single response by id.",
      inputSchema: {
        type: "object",
        required: ["id"],
        properties: {
          id: { type: "string" },
        },
      },
    },
    {
      name: "list_files",
      description:
        "List uploaded files stored in R2 (openform-uploads), optionally filtered by form_id or prefix.",
      inputSchema: {
        type: "object",
        properties: {
          form_id: { type: "string" },
          prefix: { type: "string" },
          limit: { type: "integer", default: 100, maximum: 1000 },
          cursor: { type: "string" },
        },
      },
    },
    {
      name: "delete_file",
      description: "Delete an uploaded file from R2 by object key.",
      inputSchema: {
        type: "object",
        required: ["key"],
        properties: {
          key: { type: "string" },
        },
      },
    },
  ];
}

// ---------------------------------------------------------------------------
// Tool Execution
// ---------------------------------------------------------------------------

export async function callTool(env, name, args = {}) {
  const db = env.DB;
  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);
  const defaultUserId = env.DEFAULT_USER_ID;

  switch (name) {
    case "get_stats": {
      return await computeStats(env);
    }

    case "list_forms": {
      const status = asRawStr(args.status);
      if (status !== null && !FORM_STATUSES.includes(status)) {
        throw new Error(`Invalid status "${status}". Allowed: ${FORM_STATUSES.join(", ")}`);
      }
      const search = asRawStr(args.search);
      const forms = await listForms(db, status, search);
      const ids = forms.map((f) => f.id);
      const counts = await getResponseCounts(db, ids);
      const rows = forms.map((f) => formatFormSummaryRow(f, counts[f.id] ?? 0, baseUrl));
      return { total: rows.length, forms: rows };
    }

    case "get_form": {
      const form = await requireForm(db, args);
      const counts = await getResponseCounts(db, [form.id]);
      return formatFullForm(form, counts[form.id] ?? 0, baseUrl);
    }

    case "create_form": {
      const title = asNonEmptyStr(args.title);
      if (!title) throw new Error("title must be a non-empty string");

      const status = asRawStr(args.status) ?? "draft";
      if (!FORM_STATUSES.includes(status)) {
        throw new Error(`Invalid status "${status}". Allowed: ${FORM_STATUSES.join(", ")}`);
      }

      const theme = asRawStr(args.theme) ?? "minimal";
      if (!THEME_PRESETS.includes(theme)) {
        throw new Error(`Invalid theme "${theme}". Allowed: ${THEME_PRESETS.join(", ")}`);
      }

      const questions = args.questions !== undefined ? validateQuestions(args.questions) : [];
      const description = asRawStr(args.description);
      const slug = asNonEmptyStr(args.slug);
      const thankYou = asRawStr(args.thank_you_message) ?? "Thank you for your response!";

      const created = await createFormRecord(db, defaultUserId, {
        title,
        description,
        slug,
        status,
        theme,
        questions,
        thank_you_message: thankYou,
      });

      return formatFullForm(created, 0, baseUrl);
    }

    case "update_form": {
      const existing = await requireForm(db, args);
      const updates = {};

      if (args.title !== undefined) {
        const t = asNonEmptyStr(args.title);
        if (!t) throw new Error("title cannot be empty");
        updates.title = t;
      }
      if ("description" in args) {
        updates.description = args.description === null ? null : String(args.description);
      }
      if (args.new_slug !== undefined) {
        const s = asNonEmptyStr(args.new_slug);
        if (!s) throw new Error("new_slug cannot be empty");
        updates.slug = s;
      }
      if (args.status !== undefined) {
        const st = asRawStr(args.status) ?? "";
        if (!FORM_STATUSES.includes(st)) {
          throw new Error(`Invalid status "${st}". Allowed: ${FORM_STATUSES.join(", ")}`);
        }
        updates.status = st;
      }
      if (args.theme !== undefined) {
        const th = asRawStr(args.theme) ?? "";
        if (!THEME_PRESETS.includes(th)) {
          throw new Error(`Invalid theme "${th}". Allowed: ${THEME_PRESETS.join(", ")}`);
        }
        updates.theme = th;
      }
      if (args.thank_you_message !== undefined) {
        updates.thank_you_message = asRawStr(args.thank_you_message) ?? "Thank you for your response!";
      }
      if (args.questions !== undefined) {
        updates.questions = validateQuestions(args.questions);
      }

      const updated = await updateFormRecord(db, existing, updates);
      const counts = await getResponseCounts(db, [updated.id]);
      return formatFullForm(updated, counts[updated.id] ?? 0, baseUrl);
    }

    case "set_form_status": {
      const status = asRawStr(args.status) ?? "";
      if (!FORM_STATUSES.includes(status)) {
        throw new Error(`Invalid status "${status}". Allowed: ${FORM_STATUSES.join(", ")}`);
      }
      const existing = await requireForm(db, args);
      const updated = await updateFormRecord(db, existing, { status });
      return {
        id: updated.id,
        slug: updated.slug,
        status: updated.status,
        public_url: publicFormUrl(baseUrl, updated.slug),
        updated_at: updated.updated_at,
      };
    }

    case "add_question": {
      const existing = await requireForm(db, args);
      if (args.question === undefined) throw new Error("question is required");
      const q = validateQuestion(args.question, existing.questions.length);

      const nextQuestions = [...existing.questions];
      const index = asInt(args.index);
      if (index !== null && index <= nextQuestions.length) {
        nextQuestions.splice(index, 0, q);
      } else {
        nextQuestions.push(q);
      }

      const updated = await updateFormRecord(db, existing, { questions: nextQuestions });
      return {
        form_id: updated.id,
        added_question: q,
        questions: updated.questions,
        updated_at: updated.updated_at,
      };
    }

    case "update_question": {
      const existing = await requireForm(db, args);
      const qid = asRawStr(args.question_id);
      if (!qid) throw new Error("question_id is required");

      const idx = existing.questions.findIndex((q) => q.id === qid);
      if (idx === -1) {
        throw new Error(`Question "${qid}" not found on form "${existing.id}"`);
      }

      const mergeFields = [
        "type",
        "title",
        "description",
        "required",
        "options",
        "minValue",
        "maxValue",
        "allowedFileTypes",
        "maxFileSize",
        "placeholder",
      ];
      const merged = { ...existing.questions[idx] };
      for (const field of mergeFields) {
        if (field in args) {
          if (args[field] === null) {
            delete merged[field];
          } else {
            merged[field] = args[field];
          }
        }
      }

      const validated = validateQuestion(merged, idx);
      const nextQuestions = [...existing.questions];
      nextQuestions[idx] = validated;

      const updated = await updateFormRecord(db, existing, { questions: nextQuestions });
      return {
        form_id: updated.id,
        updated_question: validated,
        updated_at: updated.updated_at,
      };
    }

    case "delete_question": {
      const existing = await requireForm(db, args);
      const qid = asRawStr(args.question_id);
      if (!qid) throw new Error("question_id is required");

      const nextQuestions = existing.questions.filter((q) => q.id !== qid);
      if (nextQuestions.length === existing.questions.length) {
        throw new Error(`Question "${qid}" not found on form "${existing.id}"`);
      }

      const updated = await updateFormRecord(db, existing, { questions: nextQuestions });
      return {
        form_id: updated.id,
        deleted_question_id: qid,
        remaining_questions: updated.questions.length,
        updated_at: updated.updated_at,
      };
    }

    case "duplicate_form": {
      const source = await requireForm(db, args);
      const title = asNonEmptyStr(args.title) ?? `${source.title} (Copy)`;
      const slug = asNonEmptyStr(args.new_slug) ?? `${source.slug}-copy`;
      const clonedQuestions = source.questions.map((q) => ({
        ...q,
        id: crypto.randomUUID(),
      }));

      const created = await createFormRecord(db, defaultUserId, {
        title,
        description: source.description,
        slug,
        status: "draft",
        theme: source.theme,
        questions: clonedQuestions,
        thank_you_message: source.thank_you_message,
      });

      return formatFullForm(created, 0, baseUrl);
    }

    case "delete_form": {
      const existing = await requireForm(db, args);
      let deletedFiles = 0;
      if (args.delete_files === true) {
        const prefix = `uploads/${existing.id}/`;
        let cursor = null;
        while (true) {
          const page = await r2List(env.BUCKET, prefix, 1000, cursor);
          if (page.objects.length > 0) {
            const keys = page.objects.map((o) => o.key);
            await r2Delete(env.BUCKET, keys);
            deletedFiles += keys.length;
          }
          if (page.truncated && page.cursor) {
            cursor = page.cursor;
          } else {
            break;
          }
        }
      }
      const deleted = await deleteFormRecord(db, existing.id);
      return {
        deleted,
        id: existing.id,
        slug: existing.slug,
        deleted_files: deletedFiles,
      };
    }

    case "list_responses": {
      const form = await requireForm(db, args);
      const limit = asInt(args.limit) ?? 50;
      const offset = asInt(args.offset) ?? 0;
      const resolveLabels = args.resolve_labels !== undefined ? Boolean(args.resolve_labels) : true;
      const { responses, total } = await listResponses(db, form.id, {
        limit,
        offset,
        since: asRawStr(args.since),
        until: asRawStr(args.until),
      });
      const formatted = resolveLabels
        ? responses.map((r) => resolveResponseLabels(form, r))
        : responses;
      return {
        form_id: form.id,
        total,
        limit,
        offset,
        responses: formatted,
      };
    }

    case "get_response": {
      const id = asRawStr(args.id);
      if (!id) throw new Error("id is required");
      const resp = await getResponseById(db, id);
      if (!resp) throw new Error(`Response not found: ${id}`);
      const form = await findForm(db, resp.form_id, null);
      return form ? resolveResponseLabels(form, resp) : resp;
    }

    case "get_form_summary": {
      const form = await requireForm(db, args);
      const { responses } = await listResponses(db, form.id, { limit: 1000, offset: 0 });
      return buildFormSummary(form, responses);
    }

    case "export_responses_csv": {
      const form = await requireForm(db, args);
      const { responses } = await listResponses(db, form.id, { limit: 1000, offset: 0 });
      const csv = buildResponsesCsv(form, responses);
      return {
        form_id: form.id,
        slug: form.slug,
        row_count: responses.length,
        csv,
      };
    }

    case "submit_response": {
      const form = await requireForm(db, args);
      if (form.status !== "published") {
        throw new Error(`Form "${form.slug}" is "${form.status}" and not accepting responses`);
      }
      if (!args.answers || typeof args.answers !== "object" || Array.isArray(args.answers)) {
        throw new Error("answers must be an object");
      }

      const titleToId = new Map(form.questions.map((q) => [q.title.toLowerCase(), q.id]));
      const normalized = {};
      for (const [k, v] of Object.entries(args.answers)) {
        const mappedKey = titleToId.get(k.toLowerCase()) ?? k;
        normalized[mappedKey] = v;
      }

      const missing = form.questions
        .filter((q) => {
          if (!q.required) return false;
          const val = normalized[q.id];
          if (val === undefined || val === null) return true;
          if (typeof val === "string" && val.length === 0) return true;
          if (Array.isArray(val) && val.length === 0) return true;
          return false;
        })
        .map((q) => q.title);

      if (missing.length > 0) {
        throw new Error(`Missing required answers: ${missing.join(", ")}`);
      }

      const saved = await insertResponse(db, form.id, normalized);
      return resolveResponseLabels(form, saved);
    }

    case "delete_response": {
      const id = asRawStr(args.id);
      if (!id) throw new Error("id is required");
      const deleted = await deleteResponseRecord(db, id);
      return { deleted, id };
    }

    case "list_files": {
      const formId = asRawStr(args.form_id);
      const prefix = asRawStr(args.prefix) ?? (formId ? `uploads/${formId}/` : null);
      const limit = Math.min(Math.max(asInt(args.limit) ?? 100, 1), 1000);
      const cursor = asRawStr(args.cursor);
      const listed = await r2List(env.BUCKET, prefix, limit, cursor);
      const files = listed.objects.map((o) => ({
        key: o.key,
        size: o.size,
        uploaded: o.uploaded,
        etag: o.etag,
        content_type: o.content_type,
        url: `${baseUrl}/api/files/${o.key}`,
      }));
      return {
        files,
        truncated: listed.truncated,
        cursor: listed.cursor,
      };
    }

    case "delete_file": {
      const key = asRawStr(args.key);
      if (!key) throw new Error("key is required");
      await r2Delete(env.BUCKET, key);
      return { deleted: true, key };
    }

    default:
      throw new Error(`Unknown tool: ${name}`);
  }
}

// ---------------------------------------------------------------------------
// Resources
// ---------------------------------------------------------------------------

export async function readResource(env, uri) {
  const db = env.DB;
  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);

  if (uri === "openform://stats") {
    const stats = await computeStats(env);
    return ["application/json", JSON.stringify(stats, null, 2)];
  }

  if (uri === "openform://forms") {
    const forms = await listForms(db, null, null);
    const counts = await getResponseCounts(db, forms.map((f) => f.id));
    const rows = forms.map((f) => formatFormSummaryRow(f, counts[f.id] ?? 0, baseUrl));
    return ["application/json", JSON.stringify(rows, null, 2)];
  }

  if (uri.startsWith("openform://forms/")) {
    const rest = uri.slice("openform://forms/".length);
    const parts = rest.split("/").filter(Boolean);
    const rawRef = parts[0] ?? "";
    let decoded;
    try {
      decoded = decodeURIComponent(rawRef);
    } catch {
      decoded = rawRef;
    }

    const form = await findForm(db, decoded, decoded);
    if (!form) {
      throw new Error(`Form not found: ${decoded}`);
    }

    if (parts.length === 1) {
      const counts = await getResponseCounts(db, [form.id]);
      const full = formatFullForm(form, counts[form.id] ?? 0, baseUrl);
      return ["application/json", JSON.stringify(full, null, 2)];
    }

    if (parts.length === 2 && parts[1] === "responses") {
      const { responses, total } = await listResponses(db, form.id, { limit: 200, offset: 0 });
      const labeled = responses.map((r) => resolveResponseLabels(form, r));
      return ["application/json", JSON.stringify({ total, responses: labeled }, null, 2)];
    }

    if (parts.length === 2 && parts[1] === "summary") {
      const { responses } = await listResponses(db, form.id, { limit: 1000, offset: 0 });
      const summary = buildFormSummary(form, responses);
      return ["application/json", JSON.stringify(summary, null, 2)];
    }
  }

  throw new Error(`Unknown resource URI: ${uri}`);
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 Handler
// ---------------------------------------------------------------------------

async function handleSingle(env, req) {
  if (!req || typeof req !== "object" || Array.isArray(req)) {
    return {
      jsonrpc: "2.0",
      id: null,
      error: { code: -32600, message: "Invalid Request" },
    };
  }

  const method = typeof req.method === "string" ? req.method : "";
  const params =
    req.params && typeof req.params === "object" && !Array.isArray(req.params) ? req.params : {};
  const hasId = Object.prototype.hasOwnProperty.call(req, "id");
  const id = hasId ? req.id : null;

  if (!hasId || method.startsWith("notifications/")) {
    return null;
  }

  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);

  try {
    let result;
    switch (method) {
      case "initialize": {
        const requested = asRawStr(params.protocolVersion);
        const negotiated =
          requested && SUPPORTED_VERSIONS.includes(requested) ? requested : PROTOCOL_VERSION;
        result = {
          protocolVersion: negotiated,
          capabilities: {
            tools: { listChanged: false },
            resources: { listChanged: false },
          },
          serverInfo: {
            name: SERVER_NAME,
            version: SERVER_VERSION,
          },
          instructions: `MCP server for OpenForm (${baseUrl}). Manage forms, questions, responses, summaries, CSV exports, and uploaded files.`,
        };
        break;
      }

      case "ping": {
        result = {};
        break;
      }

      case "tools/list": {
        result = { tools: toolDefinitions() };
        break;
      }

      case "tools/call": {
        const toolName = asRawStr(params.name) ?? "";
        const toolArgs =
          params.arguments && typeof params.arguments === "object" && !Array.isArray(params.arguments)
            ? params.arguments
            : {};
        try {
          const data = await callTool(env, toolName, toolArgs);
          const text = JSON.stringify(data, null, 2) ?? "null";
          result = {
            content: [{ type: "text", text }],
            isError: false,
          };
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          result = {
            content: [{ type: "text", text: `Error: ${msg}` }],
            isError: true,
          };
        }
        break;
      }

      case "resources/list": {
        result = {
          resources: [
            {
              uri: "openform://stats",
              name: "OpenForm Stats",
              description: "Workspace form, response, and upload statistics",
              mimeType: "application/json",
            },
            {
              uri: "openform://forms",
              name: "OpenForm Forms",
              description: "All forms with response counts and public URLs",
              mimeType: "application/json",
            },
          ],
        };
        break;
      }

      case "resources/templates/list": {
        result = {
          resourceTemplates: [
            {
              uriTemplate: "openform://forms/{id}",
              name: "Form Details",
              description: "Full form definition (accepts form UUID or slug)",
              mimeType: "application/json",
            },
            {
              uriTemplate: "openform://forms/{id}/responses",
              name: "Form Responses",
              description: "Submitted responses for a form with resolved question labels",
              mimeType: "application/json",
            },
            {
              uriTemplate: "openform://forms/{id}/summary",
              name: "Form Summary",
              description: "Aggregated analytics for a form",
              mimeType: "application/json",
            },
          ],
        };
        break;
      }

      case "resources/read": {
        const uri = asRawStr(params.uri);
        if (!uri) {
          return {
            jsonrpc: "2.0",
            id,
            error: { code: -32602, message: "Missing params.uri" },
          };
        }
        try {
          const [mimeType, text] = await readResource(env, uri);
          result = {
            contents: [{ uri, mimeType, text }],
          };
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          return {
            jsonrpc: "2.0",
            id,
            error: { code: -32603, message: msg },
          };
        }
        break;
      }

      default:
        return {
          jsonrpc: "2.0",
          id,
          error: { code: -32601, message: `Method not found: ${method}` },
        };
    }

    return { jsonrpc: "2.0", id, result };
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    return {
      jsonrpc: "2.0",
      id,
      error: { code: -32603, message: msg },
    };
  }
}

export async function handleJsonRpc(env, rawBody) {
  let parsed;
  try {
    parsed = JSON.parse(rawBody);
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    return JSON.stringify({
      jsonrpc: "2.0",
      id: null,
      error: { code: -32700, message: `Parse error: ${msg}` },
    });
  }

  if (Array.isArray(parsed)) {
    const out = [];
    for (const item of parsed) {
      const res = await handleSingle(env, item);
      if (res !== null) out.push(res);
    }
    if (out.length === 0) return null;
    return JSON.stringify(out);
  }

  if (!parsed || typeof parsed !== "object") {
    return JSON.stringify({
      jsonrpc: "2.0",
      id: null,
      error: { code: -32600, message: "Invalid Request" },
    });
  }

  const res = await handleSingle(env, parsed);
  return res === null ? null : JSON.stringify(res);
}

// ---------------------------------------------------------------------------
// HTTP Auth & Worker Fetch Handler
// ---------------------------------------------------------------------------

function checkAuth(request, env) {
  const expected = asNonEmptyStr(env?.MCP_TOKEN);
  if (!expected) return null;

  const authHeader = request.headers.get("authorization");
  if (authHeader) {
    const lower = authHeader.toLowerCase();
    if (lower.startsWith("bearer ")) {
      const token = authHeader.slice(7).trim();
      if (constantTimeEqual(token, expected)) return null;
    }
  }

  const apiKeyHeader = request.headers.get("x-api-key");
  if (apiKeyHeader && constantTimeEqual(apiKeyHeader.trim(), expected)) {
    return null;
  }

  return new Response(
    JSON.stringify({
      jsonrpc: "2.0",
      id: null,
      error: {
        code: -32001,
        message: "Unauthorized: valid Bearer token or X-API-Key header required",
      },
    }),
    {
      status: 401,
      headers: {
        "content-type": "application/json",
        "www-authenticate": "Bearer",
      },
    }
  );
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const { pathname } = url;
    const method = request.method.toUpperCase();

    if (pathname === "/health" && method === "GET") {
      return new Response(
        JSON.stringify({
          status: "ok",
          server: SERVER_NAME,
          version: SERVER_VERSION,
        }),
        {
          status: 200,
          headers: { "content-type": "application/json" },
        }
      );
    }

    if (pathname === "/mcp") {
      const authError = checkAuth(request, env);
      if (authError) return authError;

      if (method === "POST") {
        const body = await request.text();
        const respJson = await handleJsonRpc(env, body);
        if (respJson === null) {
          return new Response(null, { status: 202 });
        }
        return new Response(respJson, {
          status: 200,
          headers: { "content-type": "application/json" },
        });
      }

      if (method === "GET") {
        return new Response(
          JSON.stringify({
            error: "Method Not Allowed: send JSON-RPC requests via POST /mcp",
          }),
          {
            status: 405,
            headers: {
              "content-type": "application/json",
              allow: "POST, DELETE",
            },
          }
        );
      }

      if (method === "DELETE") {
        return new Response(null, { status: 200 });
      }

      return new Response(JSON.stringify({ error: "Method Not Allowed" }), {
        status: 405,
        headers: {
          "content-type": "application/json",
          allow: "POST, DELETE",
        },
      });
    }

    return new Response(JSON.stringify({ error: "Not Found" }), {
      status: 404,
      headers: { "content-type": "application/json" },
    });
  },
};

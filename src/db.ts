import {
  FORM_STATUSES,
  QUESTION_TYPES,
  THEME_PRESETS,
  type Env,
  type Form,
  type FormResponse,
  type FormStatus,
  type Json,
  type QuestionConfig,
  type QuestionType,
  type ThemePreset,
} from './types.ts';

interface RawFormRow {
  id: string;
  user_id: string;
  title: string;
  description: string | null;
  slug: string;
  status: FormStatus;
  theme: ThemePreset;
  questions: string;
  thank_you_message: string;
  created_at: string;
  updated_at: string;
}

interface RawResponseRow {
  id: string;
  form_id: string;
  answers: string;
  submitted_at: string;
}

export function normalizeBaseUrl(url?: string): string {
  const raw = (url ?? 'https://forms.coachmax.training').trim();
  return raw.replace(/\/+$/, '');
}

export function publicFormUrl(baseUrl: string, slug: string): string {
  return `${baseUrl}/f/${encodeURIComponent(slug)}`;
}

export function slugify(input: string): string {
  const cleaned = input
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48);
  return cleaned || `form-${crypto.randomUUID().slice(0, 8)}`;
}

export function isValidStatus(v: unknown): v is FormStatus {
  return typeof v === 'string' && (FORM_STATUSES as readonly string[]).includes(v);
}

export function isValidTheme(v: unknown): v is ThemePreset {
  return typeof v === 'string' && (THEME_PRESETS as readonly string[]).includes(v);
}

export function isValidQuestionType(v: unknown): v is QuestionType {
  return typeof v === 'string' && (QUESTION_TYPES as readonly string[]).includes(v);
}

export function validateQuestion(raw: unknown, index?: number): QuestionConfig {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new Error(`Question${index !== undefined ? ` #${index + 1}` : ''} must be an object`);
  }
  const obj = raw as Record<string, unknown>;
  if (!isValidQuestionType(obj.type)) {
    throw new Error(
      `Invalid question type "${String(obj.type)}". Allowed: ${QUESTION_TYPES.join(', ')}`
    );
  }
  const title = typeof obj.title === 'string' ? obj.title.trim() : '';
  if (!title) {
    throw new Error(`Question${index !== undefined ? ` #${index + 1}` : ''} requires a non-empty title`);
  }
  const id =
    typeof obj.id === 'string' && obj.id.trim().length > 0
      ? obj.id.trim()
      : crypto.randomUUID();
  const q: QuestionConfig = {
    id,
    type: obj.type,
    title,
    required: Boolean(obj.required ?? false),
  };
  if (typeof obj.description === 'string' && obj.description.length > 0) {
    q.description = obj.description;
  }
  if (Array.isArray(obj.options)) {
    q.options = obj.options.map((o) => String(o));
  } else if (obj.type === 'dropdown' || obj.type === 'checkboxes') {
    throw new Error(`Question "${title}" of type "${obj.type}" requires an options array`);
  }
  if (typeof obj.minValue === 'number' && Number.isFinite(obj.minValue)) {
    q.minValue = obj.minValue;
  }
  if (typeof obj.maxValue === 'number' && Number.isFinite(obj.maxValue)) {
    q.maxValue = obj.maxValue;
  }
  if (Array.isArray(obj.allowedFileTypes)) {
    q.allowedFileTypes = obj.allowedFileTypes.map((t) => String(t));
  }
  if (typeof obj.maxFileSize === 'number' && Number.isFinite(obj.maxFileSize)) {
    q.maxFileSize = obj.maxFileSize;
  }
  if (typeof obj.placeholder === 'string' && obj.placeholder.length > 0) {
    q.placeholder = obj.placeholder;
  }
  return q;
}

export function validateQuestions(raw: unknown): QuestionConfig[] {
  if (!Array.isArray(raw)) {
    throw new Error('questions must be an array');
  }
  return raw.map((q, i) => validateQuestion(q, i));
}

function parseForm(row: RawFormRow): Form {
  let questions: QuestionConfig[] = [];
  try {
    questions = JSON.parse(row.questions) as QuestionConfig[];
  } catch {
    questions = [];
  }
  return { ...row, questions };
}

function parseResponse(row: RawResponseRow): FormResponse {
  let answers: Record<string, Json> = {};
  try {
    answers = JSON.parse(row.answers) as Record<string, Json>;
  } catch {
    answers = {};
  }
  return { ...row, answers };
}

export async function resolveOwnerUserId(env: Env): Promise<string> {
  if (env.DEFAULT_USER_ID?.trim()) {
    const existing = await env.DB.prepare('SELECT id FROM users WHERE id = ? LIMIT 1')
      .bind(env.DEFAULT_USER_ID.trim())
      .first<{ id: string }>();
    if (existing) return existing.id;
  }

  const first = await env.DB.prepare(
    'SELECT id FROM users ORDER BY created_at ASC LIMIT 1'
  ).first<{ id: string }>();
  if (first) return first.id;

  const id = 'mcp-system';
  const now = new Date().toISOString();
  await env.DB.prepare(
    `INSERT OR IGNORE INTO users (id, email, full_name, created_at, updated_at)
     VALUES (?, ?, ?, ?, ?)`
  )
    .bind(id, 'mcp@coachmax.training', 'OpenForm MCP', now, now)
    .run();
  return id;
}

export async function getResponseCounts(
  db: D1Database,
  formIds: string[]
): Promise<Map<string, number>> {
  const counts = new Map<string, number>();
  if (formIds.length === 0) return counts;
  const placeholders = formIds.map(() => '?').join(', ');
  const { results } = await db
    .prepare(
      `SELECT form_id, COUNT(*) AS count FROM responses WHERE form_id IN (${placeholders}) GROUP BY form_id`
    )
    .bind(...formIds)
    .all<{ form_id: string; count: number }>();
  for (const row of results) {
    counts.set(row.form_id, Number(row.count));
  }
  return counts;
}

export async function listForms(
  db: D1Database,
  opts?: { status?: FormStatus; search?: string }
): Promise<Form[]> {
  const clauses: string[] = [];
  const params: unknown[] = [];

  if (opts?.status) {
    clauses.push('status = ?');
    params.push(opts.status);
  }
  if (opts?.search?.trim()) {
    const pattern = `%${opts.search.trim().toLowerCase()}%`;
    clauses.push(
      '(LOWER(title) LIKE ? OR LOWER(COALESCE(description, \'\')) LIKE ? OR LOWER(slug) LIKE ?)'
    );
    params.push(pattern, pattern, pattern);
  }

  const where = clauses.length > 0 ? `WHERE ${clauses.join(' AND ')}` : '';
  const { results } = await db
    .prepare(`SELECT * FROM forms ${where} ORDER BY updated_at DESC`)
    .bind(...params)
    .all<RawFormRow>();
  return results.map(parseForm);
}

export async function findForm(
  db: D1Database,
  ref: { id?: string; slug?: string }
): Promise<Form | null> {
  if (ref.id?.trim()) {
    const row = await db
      .prepare('SELECT * FROM forms WHERE id = ? LIMIT 1')
      .bind(ref.id.trim())
      .first<RawFormRow>();
    if (row) return parseForm(row);
  }
  if (ref.slug?.trim()) {
    const row = await db
      .prepare('SELECT * FROM forms WHERE slug = ? LIMIT 1')
      .bind(ref.slug.trim())
      .first<RawFormRow>();
    if (row) return parseForm(row);
  }
  return null;
}

export async function ensureUniqueSlug(
  db: D1Database,
  userId: string,
  baseSlug: string,
  excludeFormId?: string
): Promise<string> {
  let candidate = slugify(baseSlug);
  for (let attempt = 0; attempt < 10; attempt++) {
    const row = excludeFormId
      ? await db
          .prepare('SELECT id FROM forms WHERE user_id = ? AND slug = ? AND id != ? LIMIT 1')
          .bind(userId, candidate, excludeFormId)
          .first<{ id: string }>()
      : await db
          .prepare('SELECT id FROM forms WHERE user_id = ? AND slug = ? LIMIT 1')
          .bind(userId, candidate)
          .first<{ id: string }>();
    if (!row) return candidate;
    candidate = `${slugify(baseSlug).slice(0, 39)}-${crypto.randomUUID().slice(0, 6)}`;
  }
  return `${slugify(baseSlug).slice(0, 35)}-${Date.now().toString(36)}`;
}

export async function createFormRecord(
  env: Env,
  params: {
    title: string;
    description?: string | null;
    slug?: string;
    status?: FormStatus;
    theme?: ThemePreset;
    questions?: QuestionConfig[];
    thank_you_message?: string;
  }
): Promise<Form> {
  const userId = await resolveOwnerUserId(env);
  const id = crypto.randomUUID();
  const slug = await ensureUniqueSlug(env.DB, userId, params.slug ?? params.title);
  const status: FormStatus = params.status ?? 'draft';
  const theme: ThemePreset = params.theme ?? 'minimal';
  const questions = params.questions ?? [];
  const description = params.description ?? null;
  const thankYouMessage = params.thank_you_message ?? 'Thank you for your response!';
  const now = new Date().toISOString();

  await env.DB.prepare(
    `INSERT INTO forms (id, user_id, title, description, slug, status, theme, questions, thank_you_message, created_at, updated_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`
  )
    .bind(
      id,
      userId,
      params.title,
      description,
      slug,
      status,
      theme,
      JSON.stringify(questions),
      thankYouMessage,
      now,
      now
    )
    .run();

  return {
    id,
    user_id: userId,
    title: params.title,
    description,
    slug,
    status,
    theme,
    questions,
    thank_you_message: thankYouMessage,
    created_at: now,
    updated_at: now,
  };
}

export async function updateFormRecord(
  db: D1Database,
  existing: Form,
  updates: {
    title?: string;
    description?: string | null;
    slug?: string;
    status?: FormStatus;
    theme?: ThemePreset;
    questions?: QuestionConfig[];
    thank_you_message?: string;
  }
): Promise<Form> {
  const nextTitle = updates.title !== undefined ? updates.title : existing.title;
  const nextDescription =
    updates.description !== undefined ? updates.description : existing.description;
  const nextSlug = updates.slug !== undefined ? slugify(updates.slug) : existing.slug;
  const nextStatus = updates.status !== undefined ? updates.status : existing.status;
  const nextTheme = updates.theme !== undefined ? updates.theme : existing.theme;
  const nextQuestions = updates.questions !== undefined ? updates.questions : existing.questions;
  const nextThankYou =
    updates.thank_you_message !== undefined
      ? updates.thank_you_message
      : existing.thank_you_message;
  const now = new Date().toISOString();

  try {
    await db
      .prepare(
        `UPDATE forms
         SET title = ?, description = ?, slug = ?, status = ?, theme = ?, questions = ?, thank_you_message = ?, updated_at = ?
         WHERE id = ?`
      )
      .bind(
        nextTitle,
        nextDescription,
        nextSlug,
        nextStatus,
        nextTheme,
        JSON.stringify(nextQuestions),
        nextThankYou,
        now,
        existing.id
      )
      .run();
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    if (msg.includes('UNIQUE constraint failed')) {
      throw new Error(`Slug "${nextSlug}" is already in use by another form`);
    }
    throw err;
  }

  return {
    ...existing,
    title: nextTitle,
    description: nextDescription,
    slug: nextSlug,
    status: nextStatus,
    theme: nextTheme,
    questions: nextQuestions,
    thank_you_message: nextThankYou,
    updated_at: now,
  };
}

export async function deleteFormRecord(db: D1Database, formId: string): Promise<boolean> {
  const res = await db.prepare('DELETE FROM forms WHERE id = ?').bind(formId).run();
  return (res.meta?.changes ?? 0) > 0;
}

export async function listResponses(
  db: D1Database,
  formId: string,
  opts?: { limit?: number; offset?: number; since?: string; until?: string }
): Promise<{ responses: FormResponse[]; total: number }> {
  const clauses = ['form_id = ?'];
  const params: unknown[] = [formId];

  if (opts?.since) {
    clauses.push('submitted_at >= ?');
    params.push(opts.since);
  }
  if (opts?.until) {
    clauses.push('submitted_at <= ?');
    params.push(opts.until);
  }

  const where = clauses.join(' AND ');
  const countRow = await db
    .prepare(`SELECT COUNT(*) AS count FROM responses WHERE ${where}`)
    .bind(...params)
    .first<{ count: number }>();
  const total = Number(countRow?.count ?? 0);

  const limit = Math.min(Math.max(opts?.limit ?? 100, 1), 1000);
  const offset = Math.max(opts?.offset ?? 0, 0);

  const { results } = await db
    .prepare(
      `SELECT * FROM responses WHERE ${where} ORDER BY submitted_at DESC LIMIT ? OFFSET ?`
    )
    .bind(...params, limit, offset)
    .all<RawResponseRow>();

  return { responses: results.map(parseResponse), total };
}

export async function getResponseById(
  db: D1Database,
  responseId: string
): Promise<FormResponse | null> {
  const row = await db
    .prepare('SELECT * FROM responses WHERE id = ? LIMIT 1')
    .bind(responseId)
    .first<RawResponseRow>();
  return row ? parseResponse(row) : null;
}

export async function insertResponse(
  db: D1Database,
  formId: string,
  answers: Record<string, Json>
): Promise<FormResponse> {
  const id = crypto.randomUUID();
  const now = new Date().toISOString();
  await db
    .prepare('INSERT INTO responses (id, form_id, answers, submitted_at) VALUES (?, ?, ?, ?)')
    .bind(id, formId, JSON.stringify(answers), now)
    .run();
  return { id, form_id: formId, answers, submitted_at: now };
}

export async function deleteResponseRecord(
  db: D1Database,
  responseId: string
): Promise<boolean> {
  const res = await db.prepare('DELETE FROM responses WHERE id = ?').bind(responseId).run();
  return (res.meta?.changes ?? 0) > 0;
}

export function resolveResponseLabels(
  form: Form,
  response: FormResponse
): Record<string, unknown> {
  const labeled: Record<string, Json> = {};
  const byId = new Map(form.questions.map((q) => [q.id, q]));
  for (const [key, value] of Object.entries(response.answers)) {
    const q = byId.get(key);
    const label = q ? `${q.title} (${key})` : key;
    labeled[label] = value;
  }
  return {
    id: response.id,
    form_id: response.form_id,
    submitted_at: response.submitted_at,
    answers: response.answers,
    labeled_answers: labeled,
  };
}

export function buildFormSummary(form: Form, responses: FormResponse[]): Record<string, unknown> {
  const total = responses.length;
  const latestSubmittedAt = responses[0]?.submitted_at ?? null;
  const oldestSubmittedAt = responses[responses.length - 1]?.submitted_at ?? null;

  const questionSummaries = form.questions.map((q) => {
    let answered = 0;
    const optionCounts: Record<string, number> = {};
    const numericValues: number[] = [];

    for (const r of responses) {
      const val = r.answers[q.id];
      if (val === undefined || val === null || val === '') continue;
      if (Array.isArray(val) && val.length === 0) continue;
      answered++;

      if (q.type === 'dropdown' || q.type === 'yes_no') {
        const key = String(val);
        optionCounts[key] = (optionCounts[key] ?? 0) + 1;
      } else if (q.type === 'checkboxes' && Array.isArray(val)) {
        for (const item of val) {
          const key = String(item);
          optionCounts[key] = (optionCounts[key] ?? 0) + 1;
        }
      } else if (q.type === 'rating' || q.type === 'opinion_scale' || q.type === 'number') {
        const num = typeof val === 'number' ? val : Number(val);
        if (Number.isFinite(num)) {
          numericValues.push(num);
          if (q.type === 'rating' || q.type === 'opinion_scale') {
            const key = String(num);
            optionCounts[key] = (optionCounts[key] ?? 0) + 1;
          }
        }
      }
    }

    const summary: Record<string, unknown> = {
      id: q.id,
      title: q.title,
      type: q.type,
      required: q.required,
      answered_count: answered,
      answer_rate: total > 0 ? Math.round((answered / total) * 1000) / 10 : 0,
    };

    if (Object.keys(optionCounts).length > 0) {
      summary.counts = optionCounts;
    }
    if (numericValues.length > 0) {
      const sum = numericValues.reduce((a, b) => a + b, 0);
      summary.average = Math.round((sum / numericValues.length) * 100) / 100;
      summary.min = Math.min(...numericValues);
      summary.max = Math.max(...numericValues);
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

function escapeCsvCell(value: unknown): string {
  if (value === null || value === undefined) return '';
  const str = Array.isArray(value)
    ? value.map((v) => String(v)).join('; ')
    : typeof value === 'object'
      ? JSON.stringify(value)
      : String(value);
  if (/[",\r\n]/.test(str)) {
    return `"${str.replace(/"/g, '""')}"`;
  }
  return str;
}

export function buildResponsesCsv(form: Form, responses: FormResponse[]): string {
  const headers = ['response_id', 'submitted_at', ...form.questions.map((q) => q.title)];
  const lines = [headers.map(escapeCsvCell).join(',')];
  for (const r of responses) {
    const row = [
      r.id,
      r.submitted_at,
      ...form.questions.map((q) => r.answers[q.id] ?? ''),
    ];
    lines.push(row.map(escapeCsvCell).join(','));
  }
  return lines.join('\n');
}

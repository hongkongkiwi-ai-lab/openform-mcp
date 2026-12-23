import {
  buildFormSummary,
  buildResponsesCsv,
  createFormRecord,
  deleteFormRecord,
  deleteResponseRecord,
  findForm,
  getResponseById,
  getResponseCounts,
  insertResponse,
  isValidStatus,
  isValidTheme,
  listForms,
  listResponses,
  normalizeBaseUrl,
  publicFormUrl,
  resolveResponseLabels,
  updateFormRecord,
  validateQuestion,
  validateQuestions,
} from './db.ts';
import {
  FORM_STATUSES,
  QUESTION_TYPES,
  THEME_PRESETS,
  type Env,
  type Form,
  type FormStatus,
  type Json,
  type QuestionConfig,
  type ThemePreset,
} from './types.ts';

const PROTOCOL_VERSION = '2025-06-18';
const SUPPORTED_VERSIONS = new Set(['2025-06-18', '2025-03-26', '2024-11-05']);
const SERVER_VERSION = '0.1.0';

interface JsonRpcRequest {
  jsonrpc?: string;
  id?: string | number | null;
  method?: string;
  params?: Record<string, unknown>;
}

const QUESTION_SCHEMA = {
  type: 'object',
  required: ['type', 'title'],
  properties: {
    id: { type: 'string', description: 'Optional question UUID (auto-generated if omitted)' },
    type: { type: 'string', enum: [...QUESTION_TYPES] },
    title: { type: 'string' },
    description: { type: 'string' },
    required: { type: 'boolean', default: false },
    options: {
      type: 'array',
      items: { type: 'string' },
      description: 'Required for dropdown and checkboxes',
    },
    minValue: { type: 'number', description: 'Minimum value for rating/opinion_scale/number' },
    maxValue: { type: 'number', description: 'Maximum value for rating/opinion_scale/number' },
    allowedFileTypes: { type: 'array', items: { type: 'string' } },
    maxFileSize: { type: 'number', description: 'Max file size in MB for file_upload' },
    placeholder: { type: 'string' },
  },
};

function toolDefinitions() {
  return [
    {
      name: 'get_stats',
      description: 'Get OpenForm workspace statistics: form counts by status, total responses, and uploaded file count.',
      inputSchema: { type: 'object', properties: {} },
    },
    {
      name: 'list_forms',
      description: 'List forms with response counts and public URLs. Supports filtering by status and search query.',
      inputSchema: {
        type: 'object',
        properties: {
          status: { type: 'string', enum: [...FORM_STATUSES] },
          search: { type: 'string', description: 'Case-insensitive substring match against title, description, or slug' },
        },
      },
    },
    {
      name: 'get_form',
      description: 'Get full details of a form (including all questions, theme, status, response count, and public URL) by id or slug.',
      inputSchema: {
        type: 'object',
        properties: {
          id: { type: 'string', description: 'Form UUID' },
          slug: { type: 'string', description: 'Form URL slug' },
        },
      },
    },
    {
      name: 'create_form',
      description: 'Create a new form with optional questions, theme, slug, and status.',
      inputSchema: {
        type: 'object',
        required: ['title'],
        properties: {
          title: { type: 'string' },
          description: { type: 'string' },
          slug: { type: 'string', description: 'URL slug (auto-generated from title if omitted)' },
          status: { type: 'string', enum: [...FORM_STATUSES], default: 'draft' },
          theme: { type: 'string', enum: [...THEME_PRESETS], default: 'minimal' },
          thank_you_message: { type: 'string' },
          questions: { type: 'array', items: QUESTION_SCHEMA },
        },
      },
    },
    {
      name: 'update_form',
      description: 'Update an existing form metadata and/or replace its questions array. Identify the form by id or slug.',
      inputSchema: {
        type: 'object',
        properties: {
          id: { type: 'string' },
          slug: { type: 'string', description: 'Lookup slug if id is not provided' },
          new_slug: { type: 'string', description: 'New URL slug to assign' },
          title: { type: 'string' },
          description: { type: ['string', 'null'] },
          status: { type: 'string', enum: [...FORM_STATUSES] },
          theme: { type: 'string', enum: [...THEME_PRESETS] },
          thank_you_message: { type: 'string' },
          questions: { type: 'array', items: QUESTION_SCHEMA },
        },
      },
    },
    {
      name: 'set_form_status',
      description: 'Publish, unpublish (draft), or close a form.',
      inputSchema: {
        type: 'object',
        required: ['status'],
        properties: {
          id: { type: 'string' },
          slug: { type: 'string' },
          status: { type: 'string', enum: [...FORM_STATUSES] },
        },
      },
    },
    {
      name: 'add_question',
      description: 'Add a single question to an existing form at the end or at a specific 0-based index.',
      inputSchema: {
        type: 'object',
        required: ['question'],
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
          index: { type: 'integer', description: 'Optional 0-based insertion index (defaults to end)' },
          question: QUESTION_SCHEMA,
        },
      },
    },
    {
      name: 'update_question',
      description: 'Update a single question on a form by question_id.',
      inputSchema: {
        type: 'object',
        required: ['question_id'],
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
          question_id: { type: 'string' },
          type: { type: 'string', enum: [...QUESTION_TYPES] },
          title: { type: 'string' },
          description: { type: ['string', 'null'] },
          required: { type: 'boolean' },
          options: { type: 'array', items: { type: 'string' } },
          minValue: { type: 'number' },
          maxValue: { type: 'number' },
          allowedFileTypes: { type: 'array', items: { type: 'string' } },
          maxFileSize: { type: 'number' },
          placeholder: { type: ['string', 'null'] },
        },
      },
    },
    {
      name: 'delete_question',
      description: 'Remove a question from a form by question_id.',
      inputSchema: {
        type: 'object',
        required: ['question_id'],
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
          question_id: { type: 'string' },
        },
      },
    },
    {
      name: 'duplicate_form',
      description: 'Clone an existing form as a new draft form with fresh question IDs and a unique slug.',
      inputSchema: {
        type: 'object',
        properties: {
          id: { type: 'string' },
          slug: { type: 'string' },
          title: { type: 'string', description: 'Optional title for the copy (defaults to "<title> (Copy)")' },
          new_slug: { type: 'string', description: 'Optional slug for the copy' },
        },
      },
    },
    {
      name: 'delete_form',
      description: 'Permanently delete a form and all of its responses (and optionally its R2 uploads).',
      inputSchema: {
        type: 'object',
        properties: {
          id: { type: 'string' },
          slug: { type: 'string' },
          delete_files: { type: 'boolean', default: false, description: 'Also delete uploaded files under uploads/<form_id>/ in R2' },
        },
      },
    },
    {
      name: 'list_responses',
      description: 'List submitted responses for a form with pagination, optional date filters, and resolved question labels.',
      inputSchema: {
        type: 'object',
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
          limit: { type: 'integer', default: 50, maximum: 1000 },
          offset: { type: 'integer', default: 0 },
          since: { type: 'string', description: 'ISO-8601 lower bound on submitted_at' },
          until: { type: 'string', description: 'ISO-8601 upper bound on submitted_at' },
          resolve_labels: { type: 'boolean', default: true, description: 'Include labeled_answers keyed by question title' },
        },
      },
    },
    {
      name: 'get_response',
      description: 'Get a single response by id, with resolved question titles.',
      inputSchema: {
        type: 'object',
        required: ['id'],
        properties: {
          id: { type: 'string', description: 'Response UUID' },
        },
      },
    },
    {
      name: 'get_form_summary',
      description: 'Get aggregated analytics for a form: response counts, answer rates, option counts, and numeric averages.',
      inputSchema: {
        type: 'object',
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
        },
      },
    },
    {
      name: 'export_responses_csv',
      description: 'Export all responses for a form as CSV text with question titles as headers.',
      inputSchema: {
        type: 'object',
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
        },
      },
    },
    {
      name: 'submit_response',
      description: 'Submit a response to a published form. Keys in answers must match question IDs (or exact question titles).',
      inputSchema: {
        type: 'object',
        required: ['answers'],
        properties: {
          form_id: { type: 'string' },
          slug: { type: 'string' },
          answers: { type: 'object', additionalProperties: true },
        },
      },
    },
    {
      name: 'delete_response',
      description: 'Delete a single response by id.',
      inputSchema: {
        type: 'object',
        required: ['id'],
        properties: {
          id: { type: 'string' },
        },
      },
    },
    {
      name: 'list_files',
      description: 'List uploaded files stored in R2 (openform-uploads), optionally filtered by form_id or prefix.',
      inputSchema: {
        type: 'object',
        properties: {
          form_id: { type: 'string' },
          prefix: { type: 'string' },
          limit: { type: 'integer', default: 100, maximum: 1000 },
          cursor: { type: 'string' },
        },
      },
    },
    {
      name: 'delete_file',
      description: 'Delete an uploaded file from R2 by object key.',
      inputSchema: {
        type: 'object',
        required: ['key'],
        properties: {
          key: { type: 'string' },
        },
      },
    },
  ];
}

function asStr(v: unknown): string | undefined {
  return typeof v === 'string' && v.trim().length > 0 ? v.trim() : undefined;
}

function asNum(v: unknown): number | undefined {
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

function formatFormSummaryRow(form: Form, count: number, baseUrl: string) {
  return {
    id: form.id,
    title: form.title,
    description: form.description,
    slug: form.slug,
    status: form.status,
    theme: form.theme,
    question_count: form.questions.length,
    response_count: count,
    public_url: publicFormUrl(baseUrl, form.slug),
    created_at: form.created_at,
    updated_at: form.updated_at,
  };
}

function formatFullForm(form: Form, count: number, baseUrl: string) {
  return {
    ...form,
    response_count: count,
    public_url: publicFormUrl(baseUrl, form.slug),
  };
}

async function requireForm(env: Env, args: Record<string, unknown>): Promise<Form> {
  const id = asStr(args.form_id) ?? asStr(args.id);
  const slug = asStr(args.slug);
  if (!id && !slug) {
    throw new Error('Provide either id/form_id or slug');
  }
  const form = await findForm(env.DB, { id, slug });
  if (!form) {
    throw new Error(`Form not found (${id ? `id=${id}` : `slug=${slug}`})`);
  }
  return form;
}

async function computeStats(env: Env) {
  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);
  const [statusRows, respCount, recentForms, r2List] = await Promise.all([
    env.DB.prepare('SELECT status, COUNT(*) AS count FROM forms GROUP BY status').all<{
      status: FormStatus;
      count: number;
    }>(),
    env.DB.prepare('SELECT COUNT(*) AS count FROM responses').first<{ count: number }>(),
    listForms(env.DB),
    env.UPLOADS.list({ limit: 1000 }),
  ]);

  const byStatus: Record<FormStatus, number> = { draft: 0, published: 0, closed: 0 };
  let totalForms = 0;
  for (const row of statusRows.results) {
    if (row.status in byStatus) {
      byStatus[row.status] = Number(row.count);
      totalForms += Number(row.count);
    }
  }

  const top = recentForms.slice(0, 5);
  const counts = await getResponseCounts(
    env.DB,
    top.map((f) => f.id)
  );

  return {
    openform_url: baseUrl,
    total_forms: totalForms,
    forms_by_status: byStatus,
    total_responses: Number(respCount?.count ?? 0),
    uploaded_files_count: r2List.objects.length,
    uploaded_files_truncated: r2List.truncated,
    recent_forms: top.map((f) => formatFormSummaryRow(f, counts.get(f.id) ?? 0, baseUrl)),
  };
}

async function callTool(
  env: Env,
  name: string,
  args: Record<string, unknown>
): Promise<unknown> {
  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);

  switch (name) {
    case 'get_stats':
      return computeStats(env);

    case 'list_forms': {
      const statusArg = asStr(args.status);
      if (statusArg && !isValidStatus(statusArg)) {
        throw new Error(`Invalid status "${statusArg}". Allowed: ${FORM_STATUSES.join(', ')}`);
      }
      const forms = await listForms(env.DB, {
        status: statusArg as FormStatus | undefined,
        search: asStr(args.search),
      });
      const counts = await getResponseCounts(
        env.DB,
        forms.map((f) => f.id)
      );
      return {
        total: forms.length,
        forms: forms.map((f) => formatFormSummaryRow(f, counts.get(f.id) ?? 0, baseUrl)),
      };
    }

    case 'get_form': {
      const form = await requireForm(env, args);
      const counts = await getResponseCounts(env.DB, [form.id]);
      return formatFullForm(form, counts.get(form.id) ?? 0, baseUrl);
    }

    case 'create_form': {
      const title = asStr(args.title);
      if (!title) throw new Error('title is required');
      const statusArg = asStr(args.status);
      if (statusArg && !isValidStatus(statusArg)) {
        throw new Error(`Invalid status "${statusArg}". Allowed: ${FORM_STATUSES.join(', ')}`);
      }
      const themeArg = asStr(args.theme);
      if (themeArg && !isValidTheme(themeArg)) {
        throw new Error(`Invalid theme "${themeArg}". Allowed: ${THEME_PRESETS.join(', ')}`);
      }
      const questions =
        args.questions !== undefined ? validateQuestions(args.questions) : [];
      const created = await createFormRecord(env, {
        title,
        description: typeof args.description === 'string' ? args.description : null,
        slug: asStr(args.slug),
        status: (statusArg as FormStatus | undefined) ?? 'draft',
        theme: (themeArg as ThemePreset | undefined) ?? 'minimal',
        questions,
        thank_you_message: asStr(args.thank_you_message),
      });
      return formatFullForm(created, 0, baseUrl);
    }

    case 'update_form': {
      const existing = await requireForm(env, args);
      const updates: Parameters<typeof updateFormRecord>[2] = {};
      if (args.title !== undefined) {
        const title = asStr(args.title);
        if (!title) throw new Error('title cannot be empty');
        updates.title = title;
      }
      if (args.description !== undefined) {
        updates.description = args.description === null ? null : String(args.description);
      }
      if (args.new_slug !== undefined) {
        const s = asStr(args.new_slug);
        if (!s) throw new Error('new_slug cannot be empty');
        updates.slug = s;
      }
      if (args.status !== undefined) {
        if (!isValidStatus(args.status)) {
          throw new Error(`Invalid status "${String(args.status)}"`);
        }
        updates.status = args.status;
      }
      if (args.theme !== undefined) {
        if (!isValidTheme(args.theme)) {
          throw new Error(`Invalid theme "${String(args.theme)}"`);
        }
        updates.theme = args.theme;
      }
      if (args.thank_you_message !== undefined) {
        updates.thank_you_message = String(args.thank_you_message);
      }
      if (args.questions !== undefined) {
        updates.questions = validateQuestions(args.questions);
      }
      const updated = await updateFormRecord(env.DB, existing, updates);
      const counts = await getResponseCounts(env.DB, [updated.id]);
      return formatFullForm(updated, counts.get(updated.id) ?? 0, baseUrl);
    }

    case 'set_form_status': {
      const existing = await requireForm(env, args);
      if (!isValidStatus(args.status)) {
        throw new Error(`Invalid status "${String(args.status)}". Allowed: ${FORM_STATUSES.join(', ')}`);
      }
      const updated = await updateFormRecord(env.DB, existing, { status: args.status });
      return {
        id: updated.id,
        slug: updated.slug,
        status: updated.status,
        public_url: publicFormUrl(baseUrl, updated.slug),
        updated_at: updated.updated_at,
      };
    }

    case 'add_question': {
      const existing = await requireForm(env, args);
      const q = validateQuestion(args.question);
      const next = [...existing.questions];
      const idx = asNum(args.index);
      if (idx !== undefined && idx >= 0 && idx <= next.length) {
        next.splice(Math.floor(idx), 0, q);
      } else {
        next.push(q);
      }
      const updated = await updateFormRecord(env.DB, existing, { questions: next });
      return {
        form_id: updated.id,
        added_question: q,
        total_questions: updated.questions.length,
      };
    }

    case 'update_question': {
      const existing = await requireForm(env, args);
      const qid = asStr(args.question_id);
      if (!qid) throw new Error('question_id is required');
      const idx = existing.questions.findIndex((q) => q.id === qid);
      if (idx === -1) throw new Error(`Question "${qid}" not found on form "${existing.id}"`);

      const current = existing.questions[idx];
      const merged: Record<string, unknown> = { ...current };
      for (const field of [
        'type',
        'title',
        'description',
        'required',
        'options',
        'minValue',
        'maxValue',
        'allowedFileTypes',
        'maxFileSize',
        'placeholder',
      ] as const) {
        if (args[field] !== undefined) {
          if (args[field] === null) {
            delete merged[field];
          } else {
            merged[field] = args[field];
          }
        }
      }
      const validated = validateQuestion(merged);
      const next = [...existing.questions];
      next[idx] = validated;
      await updateFormRecord(env.DB, existing, { questions: next });
      return { form_id: existing.id, question: validated };
    }

    case 'delete_question': {
      const existing = await requireForm(env, args);
      const qid = asStr(args.question_id);
      if (!qid) throw new Error('question_id is required');
      const next = existing.questions.filter((q) => q.id !== qid);
      if (next.length === existing.questions.length) {
        throw new Error(`Question "${qid}" not found on form "${existing.id}"`);
      }
      await updateFormRecord(env.DB, existing, { questions: next });
      return {
        form_id: existing.id,
        deleted_question_id: qid,
        remaining_questions: next.length,
      };
    }

    case 'duplicate_form': {
      const source = await requireForm(env, args);
      const title = asStr(args.title) ?? `${source.title} (Copy)`;
      const clonedQuestions: QuestionConfig[] = source.questions.map((q) => ({
        ...q,
        id: crypto.randomUUID(),
      }));
      const created = await createFormRecord(env, {
        title,
        description: source.description,
        slug: asStr(args.new_slug) ?? `${source.slug}-copy`,
        status: 'draft',
        theme: source.theme,
        questions: clonedQuestions,
        thank_you_message: source.thank_you_message,
      });
      return formatFullForm(created, 0, baseUrl);
    }

    case 'delete_form': {
      const existing = await requireForm(env, args);
      let deletedFiles = 0;
      if (args.delete_files === true) {
        let cursor: string | undefined;
        do {
          const list = await env.UPLOADS.list({
            prefix: `uploads/${existing.id}/`,
            cursor,
          });
          if (list.objects.length > 0) {
            await env.UPLOADS.delete(list.objects.map((o) => o.key));
            deletedFiles += list.objects.length;
          }
          cursor = list.truncated ? list.cursor : undefined;
        } while (cursor);
      }
      const deleted = await deleteFormRecord(env.DB, existing.id);
      return {
        deleted,
        form_id: existing.id,
        slug: existing.slug,
        deleted_files: deletedFiles,
      };
    }

    case 'list_responses': {
      const form = await requireForm(env, args);
      const limit = asNum(args.limit) ?? 50;
      const offset = asNum(args.offset) ?? 0;
      const resolveLabels = args.resolve_labels !== false;
      const { responses, total } = await listResponses(env.DB, form.id, {
        limit,
        offset,
        since: asStr(args.since),
        until: asStr(args.until),
      });
      return {
        form_id: form.id,
        form_title: form.title,
        total,
        limit,
        offset,
        responses: resolveLabels
          ? responses.map((r) => resolveResponseLabels(form, r))
          : responses,
      };
    }

    case 'get_response': {
      const id = asStr(args.id);
      if (!id) throw new Error('id is required');
      const resp = await getResponseById(env.DB, id);
      if (!resp) throw new Error(`Response "${id}" not found`);
      const form = await findForm(env.DB, { id: resp.form_id });
      return form ? resolveResponseLabels(form, resp) : resp;
    }

    case 'get_form_summary': {
      const form = await requireForm(env, args);
      const { responses } = await listResponses(env.DB, form.id, { limit: 1000, offset: 0 });
      return buildFormSummary(form, responses);
    }

    case 'export_responses_csv': {
      const form = await requireForm(env, args);
      const { responses } = await listResponses(env.DB, form.id, { limit: 1000, offset: 0 });
      return {
        form_id: form.id,
        slug: form.slug,
        row_count: responses.length,
        csv: buildResponsesCsv(form, responses),
      };
    }

    case 'submit_response': {
      const form = await requireForm(env, args);
      if (form.status !== 'published') {
        throw new Error(`Form "${form.slug}" is "${form.status}" and not accepting responses`);
      }
      if (!args.answers || typeof args.answers !== 'object' || Array.isArray(args.answers)) {
        throw new Error('answers must be an object');
      }
      const rawAnswers = args.answers as Record<string, Json>;
      const titleToId = new Map(form.questions.map((q) => [q.title.toLowerCase(), q.id]));
      const normalized: Record<string, Json> = {};
      for (const [k, v] of Object.entries(rawAnswers)) {
        const mappedId = titleToId.get(k.toLowerCase());
        normalized[mappedId ?? k] = v;
      }
      const missing = form.questions
        .filter((q) => {
          if (!q.required) return false;
          const v = normalized[q.id];
          return (
            v === undefined ||
            v === null ||
            v === '' ||
            (Array.isArray(v) && v.length === 0)
          );
        })
        .map((q) => q.title);
      if (missing.length > 0) {
        throw new Error(`Missing required answers: ${missing.join(', ')}`);
      }
      const saved = await insertResponse(env.DB, form.id, normalized);
      return resolveResponseLabels(form, saved);
    }

    case 'delete_response': {
      const id = asStr(args.id);
      if (!id) throw new Error('id is required');
      const deleted = await deleteResponseRecord(env.DB, id);
      return { deleted, response_id: id };
    }

    case 'list_files': {
      const formId = asStr(args.form_id);
      const prefix = asStr(args.prefix) ?? (formId ? `uploads/${formId}/` : undefined);
      const limit = Math.min(Math.max(asNum(args.limit) ?? 100, 1), 1000);
      const cursor = asStr(args.cursor);
      const listed = await env.UPLOADS.list({ prefix, limit, cursor });
      return {
        files: listed.objects.map((o) => ({
          key: o.key,
          size: o.size,
          uploaded: o.uploaded.toISOString(),
          etag: o.etag,
          content_type: o.httpMetadata?.contentType ?? null,
          url: `${baseUrl}/api/files/${o.key}`,
        })),
        truncated: listed.truncated,
        cursor: listed.truncated ? listed.cursor : null,
      };
    }

    case 'delete_file': {
      const key = asStr(args.key);
      if (!key) throw new Error('key is required');
      await env.UPLOADS.delete(key);
      return { deleted: true, key };
    }

    default:
      throw new Error(`Unknown tool: ${name}`);
  }
}

async function readResource(env: Env, uri: string): Promise<{ mimeType: string; text: string }> {
  const baseUrl = normalizeBaseUrl(env.OPENFORM_URL);
  if (uri === 'openform://stats') {
    return {
      mimeType: 'application/json',
      text: JSON.stringify(await computeStats(env), null, 2),
    };
  }
  if (uri === 'openform://forms') {
    const forms = await listForms(env.DB);
    const counts = await getResponseCounts(
      env.DB,
      forms.map((f) => f.id)
    );
    return {
      mimeType: 'application/json',
      text: JSON.stringify(
        forms.map((f) => formatFormSummaryRow(f, counts.get(f.id) ?? 0, baseUrl)),
        null,
        2
      ),
    };
  }

  const prefix = 'openform://forms/';
  if (uri.startsWith(prefix)) {
    const rest = uri.slice(prefix.length);
    const parts = rest.split('/').filter(Boolean);
    const ref = decodeURIComponent(parts[0] ?? '');
    const form = await findForm(env.DB, { id: ref, slug: ref });
    if (!form) {
      throw new Error(`Form not found: ${ref}`);
    }
    if (parts.length === 1) {
      const counts = await getResponseCounts(env.DB, [form.id]);
      return {
        mimeType: 'application/json',
        text: JSON.stringify(formatFullForm(form, counts.get(form.id) ?? 0, baseUrl), null, 2),
      };
    }
    if (parts[1] === 'responses') {
      const { responses, total } = await listResponses(env.DB, form.id, { limit: 200 });
      return {
        mimeType: 'application/json',
        text: JSON.stringify(
          {
            form_id: form.id,
            total,
            responses: responses.map((r) => resolveResponseLabels(form, r)),
          },
          null,
          2
        ),
      };
    }
    if (parts[1] === 'summary') {
      const { responses } = await listResponses(env.DB, form.id, { limit: 1000 });
      return {
        mimeType: 'application/json',
        text: JSON.stringify(buildFormSummary(form, responses), null, 2),
      };
    }
  }

  throw new Error(`Unknown resource URI: ${uri}`);
}

async function handleSingle(env: Env, req: JsonRpcRequest): Promise<unknown | null> {
  const method = typeof req.method === 'string' ? req.method : '';
  const params =
    req.params && typeof req.params === 'object' && !Array.isArray(req.params)
      ? req.params
      : {};

  const isNotification = req.id === undefined || method.startsWith('notifications/');
  if (isNotification) return null;
  const id = req.id ?? null;

  try {
    let result: unknown;
    switch (method) {
      case 'initialize': {
        const requested = asStr(params.protocolVersion) ?? PROTOCOL_VERSION;
        const version = SUPPORTED_VERSIONS.has(requested) ? requested : PROTOCOL_VERSION;
        result = {
          protocolVersion: version,
          capabilities: {
            tools: { listChanged: false },
            resources: { listChanged: false },
          },
          serverInfo: {
            name: 'openform-mcp',
            version: SERVER_VERSION,
          },
          instructions: `MCP server for OpenForm at ${normalizeBaseUrl(env.OPENFORM_URL)}. Manage forms, questions, responses, summaries, CSV exports, and uploaded files.`,
        };
        break;
      }
      case 'ping':
        result = {};
        break;
      case 'tools/list':
        result = { tools: toolDefinitions() };
        break;
      case 'tools/call': {
        const toolName = asStr(params.name) ?? '';
        const toolArgs =
          params.arguments &&
          typeof params.arguments === 'object' &&
          !Array.isArray(params.arguments)
            ? (params.arguments as Record<string, unknown>)
            : {};
        try {
          const data = await callTool(env, toolName, toolArgs);
          result = {
            content: [{ type: 'text', text: JSON.stringify(data, null, 2) }],
            isError: false,
          };
        } catch (err) {
          result = {
            content: [
              { type: 'text', text: err instanceof Error ? err.message : String(err) },
            ],
            isError: true,
          };
        }
        break;
      }
      case 'resources/list':
        result = {
          resources: [
            {
              uri: 'openform://stats',
              name: 'OpenForm Stats',
              description: 'Form, response, and upload statistics',
              mimeType: 'application/json',
            },
            {
              uri: 'openform://forms',
              name: 'OpenForm Forms',
              description: 'All forms with response counts and public URLs',
              mimeType: 'application/json',
            },
          ],
        };
        break;
      case 'resources/templates/list':
        result = {
          resourceTemplates: [
            {
              uriTemplate: 'openform://forms/{id}',
              name: 'Form Details',
              description: 'Full form definition (accepts form UUID or slug)',
              mimeType: 'application/json',
            },
            {
              uriTemplate: 'openform://forms/{id}/responses',
              name: 'Form Responses',
              description: 'Submitted responses for a form with resolved question labels',
              mimeType: 'application/json',
            },
            {
              uriTemplate: 'openform://forms/{id}/summary',
              name: 'Form Summary',
              description: 'Aggregated analytics for a form',
              mimeType: 'application/json',
            },
          ],
        };
        break;
      case 'resources/read': {
        const uri = asStr(params.uri);
        if (!uri) {
          return {
            jsonrpc: '2.0',
            id,
            error: { code: -32602, message: 'Missing params.uri' },
          };
        }
        const { mimeType, text } = await readResource(env, uri);
        result = { contents: [{ uri, mimeType, text }] };
        break;
      }
      default:
        return {
          jsonrpc: '2.0',
          id,
          error: { code: -32601, message: `Method not found: ${method}` },
        };
    }
    return { jsonrpc: '2.0', id, result };
  } catch (err) {
    return {
      jsonrpc: '2.0',
      id,
      error: {
        code: -32603,
        message: err instanceof Error ? err.message : String(err),
      },
    };
  }
}

export async function handleJsonRpc(env: Env, raw: string): Promise<string | null> {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch (err) {
    return JSON.stringify({
      jsonrpc: '2.0',
      id: null,
      error: {
        code: -32700,
        message: `Parse error: ${err instanceof Error ? err.message : String(err)}`,
      },
    });
  }

  if (Array.isArray(parsed)) {
    const out: unknown[] = [];
    for (const item of parsed) {
      if (item && typeof item === 'object') {
        const res = await handleSingle(env, item as JsonRpcRequest);
        if (res !== null) out.push(res);
      }
    }
    return out.length === 0 ? null : JSON.stringify(out);
  }

  if (!parsed || typeof parsed !== 'object') {
    return JSON.stringify({
      jsonrpc: '2.0',
      id: null,
      error: { code: -32600, message: 'Invalid Request' },
    });
  }

  const res = await handleSingle(env, parsed as JsonRpcRequest);
  return res === null ? null : JSON.stringify(res);
}

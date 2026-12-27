use std::collections::HashMap;
use std::sync::Arc;
#[cfg(feature = "native")]
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use percent_encoding::percent_decode_str;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::db::{
    build_form_summary, build_responses_csv, create_form_record, delete_form_record,
    delete_response_record, find_form, get_response_by_id, get_response_counts, insert_response,
    is_valid_status, is_valid_theme, list_forms, list_responses, normalize_base_url,
    public_form_url, resolve_response_labels, update_form_record, validate_question,
    validate_questions, CreateFormParams, ListResponsesOpts, UpdateFormParams,
};
use crate::storage::{Database, Uploads};
use crate::types::{Form, QuestionConfig, FORM_STATUSES, QUESTION_TYPES, THEME_PRESETS};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
pub const SERVER_NAME: &str = "openform-mcp";
pub const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct AppContext {
    pub db: Arc<dyn Database>,
    pub uploads: Arc<dyn Uploads>,
    pub openform_url: String,
    pub default_user_id: Option<String>,
}

impl AppContext {
    pub fn new(
        db: Arc<dyn Database>,
        uploads: Arc<dyn Uploads>,
        openform_url: Option<&str>,
        default_user_id: Option<String>,
    ) -> Self {
        Self {
            db,
            uploads,
            openform_url: normalize_base_url(openform_url),
            default_user_id,
        }
    }
}

fn question_schema() -> Value {
    json!({
        "type": "object",
        "required": ["type", "title"],
        "properties": {
            "id": { "type": "string", "description": "Optional question UUID (auto-generated if omitted)" },
            "type": { "type": "string", "enum": QUESTION_TYPES },
            "title": { "type": "string" },
            "description": { "type": "string" },
            "required": { "type": "boolean", "default": false },
            "options": { "type": "array", "items": { "type": "string" }, "description": "Required for dropdown and checkboxes" },
            "minValue": { "type": "number", "description": "Minimum value for rating/opinion_scale/number" },
            "maxValue": { "type": "number", "description": "Maximum value for rating/opinion_scale/number" },
            "allowedFileTypes": { "type": "array", "items": { "type": "string" } },
            "maxFileSize": { "type": "number", "description": "Max file size in MB for file_upload" },
            "placeholder": { "type": "string" }
        }
    })
}

pub fn tool_definitions() -> Value {
    let q_schema = question_schema();
    let ro = json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    });
    let create = json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": false,
        "openWorldHint": false
    });
    let update = json!({
        "readOnlyHint": false,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    });
    let destructive = json!({
        "readOnlyHint": false,
        "destructiveHint": true,
        "idempotentHint": true,
        "openWorldHint": false
    });
    json!([
        {
            "name": "get_stats",
            "description": "Get workspace-wide OpenForm statistics: form counts by status, total responses, uploaded file count, and recent forms.",
            "annotations": ro,
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_forms",
            "description": "List all forms with response counts and public URLs. Supports filtering by status and search query.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": FORM_STATUSES },
                    "search": { "type": "string", "description": "Case-insensitive substring match against title, description, or slug" }
                }
            }
        },
        {
            "name": "get_form",
            "description": "Get full details of a form (including all questions, theme, status, response count, and public URL) by id or slug.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Form UUID" },
                    "slug": { "type": "string", "description": "Form URL slug" }
                }
            }
        },
        {
            "name": "create_form",
            "description": "Create a new form with optional questions, theme, slug, and status.",
            "annotations": create,
            "inputSchema": {
                "type": "object",
                "required": ["title"],
                "properties": {
                    "title": { "type": "string" },
                    "description": { "type": "string" },
                    "slug": { "type": "string", "description": "URL slug (auto-generated from title if omitted)" },
                    "status": { "type": "string", "enum": FORM_STATUSES, "default": "draft" },
                    "theme": { "type": "string", "enum": THEME_PRESETS, "default": "minimal" },
                    "thank_you_message": { "type": "string" },
                    "questions": { "type": "array", "items": q_schema }
                }
            }
        },
        {
            "name": "update_form",
            "description": "Update an existing form metadata and/or replace its questions array. Identify the form by id or slug.",
            "annotations": update,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "slug": { "type": "string", "description": "Lookup slug if id is not provided" },
                    "new_slug": { "type": "string", "description": "New URL slug to assign" },
                    "title": { "type": "string" },
                    "description": { "type": ["string", "null"] },
                    "status": { "type": "string", "enum": FORM_STATUSES },
                    "theme": { "type": "string", "enum": THEME_PRESETS },
                    "thank_you_message": { "type": "string" },
                    "questions": { "type": "array", "items": q_schema }
                }
            }
        },
        {
            "name": "set_form_status",
            "description": "Publish, unpublish (draft), or close a form.",
            "annotations": update,
            "inputSchema": {
                "type": "object",
                "required": ["status"],
                "properties": {
                    "id": { "type": "string" },
                    "slug": { "type": "string" },
                    "status": { "type": "string", "enum": FORM_STATUSES }
                }
            }
        },
        {
            "name": "add_question",
            "description": "Add a single question to an existing form at the end or at a specific 0-based index.",
            "annotations": create,
            "inputSchema": {
                "type": "object",
                "required": ["question"],
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" },
                    "index": { "type": "integer", "description": "Optional 0-based insertion index (defaults to end)" },
                    "question": q_schema
                }
            }
        },
        {
            "name": "update_question",
            "description": "Update fields of a single question inside a form by question_id.",
            "annotations": update,
            "inputSchema": {
                "type": "object",
                "required": ["question_id"],
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" },
                    "question_id": { "type": "string" },
                    "type": { "type": "string", "enum": QUESTION_TYPES },
                    "title": { "type": "string" },
                    "description": { "type": ["string", "null"] },
                    "required": { "type": "boolean" },
                    "options": { "type": "array", "items": { "type": "string" } },
                    "minValue": { "type": "number" },
                    "maxValue": { "type": "number" },
                    "allowedFileTypes": { "type": "array", "items": { "type": "string" } },
                    "maxFileSize": { "type": "number" },
                    "placeholder": { "type": ["string", "null"] }
                }
            }
        },
        {
            "name": "delete_question",
            "description": "Remove a question from a form by question_id.",
            "annotations": destructive,
            "inputSchema": {
                "type": "object",
                "required": ["question_id"],
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" },
                    "question_id": { "type": "string" }
                }
            }
        },
        {
            "name": "duplicate_form",
            "description": "Clone an existing form into a new draft form with fresh question IDs and a unique slug.",
            "annotations": create,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "slug": { "type": "string" },
                    "title": { "type": "string", "description": "Optional title for the copy (defaults to \"<title> (Copy)\")" },
                    "new_slug": { "type": "string", "description": "Optional slug for the copy" }
                }
            }
        },
        {
            "name": "delete_form",
            "description": "Permanently delete a form and all of its responses (and optionally its R2 uploads).",
            "annotations": destructive,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "slug": { "type": "string" },
                    "delete_files": { "type": "boolean", "default": false, "description": "Also delete uploaded files under uploads/<form_id>/ in R2" }
                }
            }
        },
        {
            "name": "list_responses",
            "description": "List submitted responses for a form with pagination, optional date filters, and resolved question labels.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" },
                    "limit": { "type": "integer", "default": 50, "maximum": 1000 },
                    "offset": { "type": "integer", "default": 0 },
                    "since": { "type": "string", "description": "ISO-8601 lower bound on submitted_at" },
                    "until": { "type": "string", "description": "ISO-8601 upper bound on submitted_at" },
                    "resolve_labels": { "type": "boolean", "default": true, "description": "Include labeled_answers keyed by question title" }
                }
            }
        },
        {
            "name": "get_response",
            "description": "Get a single response by id, with resolved question titles.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string", "description": "Response UUID" }
                }
            }
        },
        {
            "name": "get_form_summary",
            "description": "Get aggregated analytics for a form: response counts, answer rates, option counts, and numeric averages.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" }
                }
            }
        },
        {
            "name": "export_responses_csv",
            "description": "Export all responses for a form as CSV text with question titles as headers.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" }
                }
            }
        },
        {
            "name": "submit_response",
            "description": "Submit a response to a published form. Keys in answers must match question IDs (or exact question titles).",
            "annotations": create,
            "inputSchema": {
                "type": "object",
                "required": ["answers"],
                "properties": {
                    "form_id": { "type": "string" },
                    "slug": { "type": "string" },
                    "answers": { "type": "object", "additionalProperties": true }
                }
            }
        },
        {
            "name": "delete_response",
            "description": "Delete a single response by id.",
            "annotations": destructive,
            "inputSchema": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "string" }
                }
            }
        },
        {
            "name": "list_files",
            "description": "List uploaded files stored in R2 (openform-uploads), optionally filtered by form_id or prefix.",
            "annotations": ro,
            "inputSchema": {
                "type": "object",
                "properties": {
                    "form_id": { "type": "string" },
                    "prefix": { "type": "string" },
                    "limit": { "type": "integer", "default": 100, "maximum": 1000 },
                    "cursor": { "type": "string" }
                }
            }
        },
        {
            "name": "delete_file",
            "description": "Delete an uploaded file from R2 by object key.",
            "annotations": destructive,
            "inputSchema": {
                "type": "object",
                "required": ["key"],
                "properties": {
                    "key": { "type": "string" }
                }
            }
        }
    ])
}

fn as_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn as_usize(v: Option<&Value>) -> Option<usize> {
    v.and_then(|val| {
        val.as_u64()
            .map(|n| n as usize)
            .or_else(|| val.as_i64().filter(|&n| n >= 0).map(|n| n as usize))
            .or_else(|| {
                val.as_f64()
                    .filter(|f| f.is_finite() && *f >= 0.0)
                    .map(|f| f.floor() as usize)
            })
    })
}

fn format_form_summary_row(form: &Form, count: u64, base_url: &str) -> Value {
    json!({
        "id": form.id,
        "title": form.title,
        "description": form.description,
        "slug": form.slug,
        "status": form.status,
        "theme": form.theme,
        "question_count": form.questions.len(),
        "response_count": count,
        "public_url": public_form_url(base_url, &form.slug),
        "created_at": form.created_at,
        "updated_at": form.updated_at,
    })
}

fn format_full_form(form: &Form, count: u64, base_url: &str) -> Value {
    json!({
        "id": form.id,
        "user_id": form.user_id,
        "title": form.title,
        "description": form.description,
        "slug": form.slug,
        "status": form.status,
        "theme": form.theme,
        "questions": form.questions,
        "thank_you_message": form.thank_you_message,
        "created_at": form.created_at,
        "updated_at": form.updated_at,
        "response_count": count,
        "public_url": public_form_url(base_url, &form.slug),
    })
}

async fn require_form(ctx: &AppContext, args: &Map<String, Value>) -> Result<Form, String> {
    let id = as_str(args.get("form_id")).or_else(|| as_str(args.get("id")));
    let slug = as_str(args.get("slug"));
    if id.is_none() && slug.is_none() {
        return Err("Provide either id/form_id or slug".to_string());
    }
    let found = find_form(ctx.db.as_ref(), id, slug).await?;
    found.ok_or_else(|| {
        let target = id.or(slug).unwrap_or("");
        format!("Form not found: {target}")
    })
}

async fn compute_stats(ctx: &AppContext) -> Result<Value, String> {
    #[cfg(feature = "native")]
    let (status_rows, total_resp_rows, forms, file_list) = tokio::try_join!(
        ctx.db.query(
            "SELECT status, COUNT(*) AS count FROM forms GROUP BY status",
            &[]
        ),
        ctx.db.query("SELECT COUNT(*) AS count FROM responses", &[]),
        list_forms(ctx.db.as_ref(), None, None),
        ctx.uploads.list(None, 1000, None),
    )?;
    #[cfg(not(feature = "native"))]
    let (status_rows, total_resp_rows, forms, file_list) = (
        ctx.db
            .query(
                "SELECT status, COUNT(*) AS count FROM forms GROUP BY status",
                &[],
            )
            .await?,
        ctx.db
            .query("SELECT COUNT(*) AS count FROM responses", &[])
            .await?,
        list_forms(ctx.db.as_ref(), None, None).await?,
        ctx.uploads.list(None, 1000, None).await?,
    );

    let mut by_status: HashMap<String, u64> = HashMap::from([
        ("draft".to_string(), 0),
        ("published".to_string(), 0),
        ("closed".to_string(), 0),
    ]);
    let mut total_forms: u64 = 0;
    for row in status_rows {
        if let Some(st) = row.get("status").and_then(Value::as_str) {
            let cnt = row
                .get("count")
                .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|i| i.max(0) as u64)))
                .unwrap_or(0);
            if let Some(slot) = by_status.get_mut(st) {
                *slot = cnt;
            }
            total_forms += cnt;
        }
    }

    let total_responses = total_resp_rows
        .first()
        .and_then(|r| r.get("count"))
        .and_then(|v| v.as_u64().or_else(|| v.as_i64().map(|i| i.max(0) as u64)))
        .unwrap_or(0);

    let top = &forms[..forms.len().min(5)];
    let top_ids: Vec<String> = top.iter().map(|f| f.id.clone()).collect();
    let counts = get_response_counts(ctx.db.as_ref(), &top_ids).await?;
    let recent_forms: Vec<Value> = top
        .iter()
        .map(|f| format_form_summary_row(f, *counts.get(&f.id).unwrap_or(&0), &ctx.openform_url))
        .collect();

    Ok(json!({
        "openform_url": ctx.openform_url,
        "total_forms": total_forms,
        "forms_by_status": {
            "draft": by_status["draft"],
            "published": by_status["published"],
            "closed": by_status["closed"],
        },
        "total_responses": total_responses,
        "uploaded_files_count": file_list.objects.len(),
        "uploaded_files_truncated": file_list.truncated,
        "recent_forms": recent_forms,
    }))
}

pub async fn call_tool(
    ctx: &AppContext,
    name: &str,
    args: &Map<String, Value>,
) -> Result<Value, String> {
    let base_url = &ctx.openform_url;

    match name {
        "get_stats" => compute_stats(ctx).await,

        "list_forms" => {
            let status_arg = as_str(args.get("status"));
            if let Some(st) = status_arg {
                if !is_valid_status(st) {
                    return Err(format!(
                        "Invalid status \"{st}\". Allowed: {}",
                        FORM_STATUSES.join(", ")
                    ));
                }
            }
            let search = as_str(args.get("search"));
            let forms = list_forms(ctx.db.as_ref(), status_arg, search).await?;
            let ids: Vec<String> = forms.iter().map(|f| f.id.clone()).collect();
            let counts = get_response_counts(ctx.db.as_ref(), &ids).await?;
            let rows: Vec<Value> = forms
                .iter()
                .map(|f| format_form_summary_row(f, *counts.get(&f.id).unwrap_or(&0), base_url))
                .collect();
            Ok(json!({
                "total": forms.len(),
                "forms": rows,
            }))
        }

        "get_form" => {
            let form = require_form(ctx, args).await?;
            let counts =
                get_response_counts(ctx.db.as_ref(), std::slice::from_ref(&form.id)).await?;
            Ok(format_full_form(
                &form,
                *counts.get(&form.id).unwrap_or(&0),
                base_url,
            ))
        }

        "create_form" => {
            let title = as_str(args.get("title")).ok_or_else(|| "title is required".to_string())?;
            let status_arg = as_str(args.get("status"));
            if let Some(st) = status_arg {
                if !is_valid_status(st) {
                    return Err(format!(
                        "Invalid status \"{st}\". Allowed: {}",
                        FORM_STATUSES.join(", ")
                    ));
                }
            }
            let theme_arg = as_str(args.get("theme"));
            if let Some(th) = theme_arg {
                if !is_valid_theme(th) {
                    return Err(format!(
                        "Invalid theme \"{th}\". Allowed: {}",
                        THEME_PRESETS.join(", ")
                    ));
                }
            }
            let questions = match args.get("questions") {
                Some(v) if !v.is_null() => validate_questions(v)?,
                _ => Vec::new(),
            };
            let description = args
                .get("description")
                .and_then(Value::as_str)
                .map(String::from);
            let created = create_form_record(
                ctx.db.as_ref(),
                ctx.default_user_id.as_deref(),
                CreateFormParams {
                    title: title.to_string(),
                    description,
                    slug: as_str(args.get("slug")).map(String::from),
                    status: status_arg.unwrap_or("draft").to_string(),
                    theme: theme_arg.unwrap_or("minimal").to_string(),
                    questions,
                    thank_you_message: as_str(args.get("thank_you_message"))
                        .unwrap_or("Thank you for your response!")
                        .to_string(),
                },
            )
            .await?;
            Ok(format_full_form(&created, 0, base_url))
        }

        "update_form" => {
            let existing = require_form(ctx, args).await?;
            let mut updates = UpdateFormParams::default();

            if args.contains_key("title") {
                let t =
                    as_str(args.get("title")).ok_or_else(|| "title cannot be empty".to_string())?;
                updates.title = Some(t.to_string());
            }
            if let Some(desc_val) = args.get("description") {
                if desc_val.is_null() {
                    updates.description = Some(None);
                } else {
                    let s = match desc_val {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    updates.description = Some(Some(s));
                }
            }
            if args.contains_key("new_slug") {
                let s = as_str(args.get("new_slug"))
                    .ok_or_else(|| "new_slug cannot be empty".to_string())?;
                updates.slug = Some(s.to_string());
            }
            if let Some(st_val) = args.get("status") {
                let st = st_val.as_str().unwrap_or("");
                if !is_valid_status(st) {
                    return Err(format!(
                        "Invalid status \"{st}\". Allowed: {}",
                        FORM_STATUSES.join(", ")
                    ));
                }
                updates.status = Some(st.to_string());
            }
            if let Some(th_val) = args.get("theme") {
                let th = th_val.as_str().unwrap_or("");
                if !is_valid_theme(th) {
                    return Err(format!(
                        "Invalid theme \"{th}\". Allowed: {}",
                        THEME_PRESETS.join(", ")
                    ));
                }
                updates.theme = Some(th.to_string());
            }
            if args.contains_key("thank_you_message") {
                updates.thank_you_message = Some(
                    as_str(args.get("thank_you_message"))
                        .unwrap_or("Thank you for your response!")
                        .to_string(),
                );
            }
            if let Some(q_val) = args.get("questions") {
                updates.questions = Some(validate_questions(q_val)?);
            }

            let updated = update_form_record(ctx.db.as_ref(), &existing, updates).await?;
            let counts =
                get_response_counts(ctx.db.as_ref(), std::slice::from_ref(&updated.id)).await?;
            Ok(format_full_form(
                &updated,
                *counts.get(&updated.id).unwrap_or(&0),
                base_url,
            ))
        }

        "set_form_status" => {
            let existing = require_form(ctx, args).await?;
            let st = args.get("status").and_then(Value::as_str).unwrap_or("");
            if !is_valid_status(st) {
                return Err(format!(
                    "Invalid status \"{st}\". Allowed: {}",
                    FORM_STATUSES.join(", ")
                ));
            }
            let updated = update_form_record(
                ctx.db.as_ref(),
                &existing,
                UpdateFormParams {
                    status: Some(st.to_string()),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({
                "id": updated.id,
                "slug": updated.slug,
                "status": updated.status,
                "public_url": public_form_url(base_url, &updated.slug),
                "updated_at": updated.updated_at,
            }))
        }

        "add_question" => {
            let existing = require_form(ctx, args).await?;
            let raw_q = args.get("question").unwrap_or(&Value::Null);
            let q = validate_question(raw_q, None)?;
            let mut next = existing.questions.clone();
            if let Some(idx) = as_usize(args.get("index")) {
                if idx <= next.len() {
                    next.insert(idx, q.clone());
                } else {
                    next.push(q.clone());
                }
            } else {
                next.push(q.clone());
            }
            let updated = update_form_record(
                ctx.db.as_ref(),
                &existing,
                UpdateFormParams {
                    questions: Some(next),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({
                "form_id": updated.id,
                "added_question": q,
                "total_questions": updated.questions.len(),
                "updated_at": updated.updated_at,
            }))
        }

        "update_question" => {
            let existing = require_form(ctx, args).await?;
            let qid = as_str(args.get("question_id"))
                .ok_or_else(|| "question_id is required".to_string())?;
            let idx = existing
                .questions
                .iter()
                .position(|q| q.id == qid)
                .ok_or_else(|| {
                    format!("Question \"{qid}\" not found on form \"{}\"", existing.id)
                })?;

            let mut merged = serde_json::to_value(&existing.questions[idx])
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();

            const MERGE_FIELDS: &[&str] = &[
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
            for field in MERGE_FIELDS {
                if let Some(val) = args.get(*field) {
                    if val.is_null() {
                        merged.remove(*field);
                    } else {
                        merged.insert((*field).to_string(), val.clone());
                    }
                }
            }

            let validated = validate_question(&Value::Object(merged), None)?;
            let mut next = existing.questions.clone();
            next[idx] = validated.clone();
            let updated = update_form_record(
                ctx.db.as_ref(),
                &existing,
                UpdateFormParams {
                    questions: Some(next),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({
                "form_id": updated.id,
                "updated_question": validated,
                "updated_at": updated.updated_at,
            }))
        }

        "delete_question" => {
            let existing = require_form(ctx, args).await?;
            let qid = as_str(args.get("question_id"))
                .ok_or_else(|| "question_id is required".to_string())?;
            let next: Vec<QuestionConfig> = existing
                .questions
                .iter()
                .filter(|q| q.id != qid)
                .cloned()
                .collect();
            if next.len() == existing.questions.len() {
                return Err(format!(
                    "Question \"{qid}\" not found on form \"{}\"",
                    existing.id
                ));
            }
            let updated = update_form_record(
                ctx.db.as_ref(),
                &existing,
                UpdateFormParams {
                    questions: Some(next),
                    ..Default::default()
                },
            )
            .await?;
            Ok(json!({
                "form_id": updated.id,
                "deleted_question_id": qid,
                "remaining_questions": updated.questions.len(),
                "updated_at": updated.updated_at,
            }))
        }

        "duplicate_form" => {
            let source = require_form(ctx, args).await?;
            let title = as_str(args.get("title"))
                .map(String::from)
                .unwrap_or_else(|| format!("{} (Copy)", source.title));
            let slug = as_str(args.get("new_slug"))
                .map(String::from)
                .unwrap_or_else(|| format!("{}-copy", source.slug));
            let cloned_questions: Vec<QuestionConfig> = source
                .questions
                .iter()
                .cloned()
                .map(|mut q| {
                    q.id = Uuid::new_v4().to_string();
                    q
                })
                .collect();
            let created = create_form_record(
                ctx.db.as_ref(),
                ctx.default_user_id.as_deref(),
                CreateFormParams {
                    title,
                    description: source.description,
                    slug: Some(slug),
                    status: "draft".to_string(),
                    theme: source.theme,
                    questions: cloned_questions,
                    thank_you_message: source.thank_you_message,
                },
            )
            .await?;
            Ok(format_full_form(&created, 0, base_url))
        }

        "delete_form" => {
            let existing = require_form(ctx, args).await?;
            let mut deleted_files: usize = 0;
            if args.get("delete_files").and_then(Value::as_bool) == Some(true) {
                let prefix = format!("uploads/{}/", existing.id);
                let mut cursor: Option<String> = None;
                loop {
                    let page = ctx
                        .uploads
                        .list(Some(&prefix), 1000, cursor.as_deref())
                        .await?;
                    if !page.objects.is_empty() {
                        let keys: Vec<String> =
                            page.objects.iter().map(|o| o.key.clone()).collect();
                        deleted_files += ctx.uploads.delete_many(&keys).await?;
                    }
                    if page.truncated && page.cursor.is_some() {
                        cursor = page.cursor;
                    } else {
                        break;
                    }
                }
            }
            let deleted = delete_form_record(ctx.db.as_ref(), &existing.id).await?;
            Ok(json!({
                "deleted": deleted,
                "id": existing.id,
                "slug": existing.slug,
                "deleted_files": deleted_files,
            }))
        }

        "list_responses" => {
            let form = require_form(ctx, args).await?;
            let limit = as_usize(args.get("limit")).unwrap_or(50);
            let offset = as_usize(args.get("offset")).unwrap_or(0);
            let resolve_labels = args
                .get("resolve_labels")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let (responses, total) = list_responses(
                ctx.db.as_ref(),
                &form.id,
                ListResponsesOpts {
                    limit: Some(limit),
                    offset: Some(offset),
                    since: as_str(args.get("since")),
                    until: as_str(args.get("until")),
                },
            )
            .await?;
            let formatted: Vec<Value> = if resolve_labels {
                responses
                    .iter()
                    .map(|r| resolve_response_labels(&form, r))
                    .collect()
            } else {
                responses
                    .iter()
                    .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
                    .collect()
            };
            Ok(json!({
                "form_id": form.id,
                "total": total,
                "limit": limit,
                "offset": offset,
                "responses": formatted,
            }))
        }

        "get_response" => {
            let id = as_str(args.get("id")).ok_or_else(|| "id is required".to_string())?;
            let resp = get_response_by_id(ctx.db.as_ref(), id)
                .await?
                .ok_or_else(|| format!("Response not found: {id}"))?;
            let form = find_form(ctx.db.as_ref(), Some(&resp.form_id), None).await?;
            if let Some(f) = form {
                Ok(resolve_response_labels(&f, &resp))
            } else {
                Ok(serde_json::to_value(&resp).unwrap_or(Value::Null))
            }
        }

        "get_form_summary" => {
            let form = require_form(ctx, args).await?;
            let (responses, _) = list_responses(
                ctx.db.as_ref(),
                &form.id,
                ListResponsesOpts {
                    limit: Some(1000),
                    offset: Some(0),
                    since: None,
                    until: None,
                },
            )
            .await?;
            Ok(build_form_summary(&form, &responses))
        }

        "export_responses_csv" => {
            let form = require_form(ctx, args).await?;
            let (responses, _) = list_responses(
                ctx.db.as_ref(),
                &form.id,
                ListResponsesOpts {
                    limit: Some(1000),
                    offset: Some(0),
                    since: None,
                    until: None,
                },
            )
            .await?;
            let csv = build_responses_csv(&form, &responses);
            Ok(json!({
                "form_id": form.id,
                "slug": form.slug,
                "row_count": responses.len(),
                "csv": csv,
            }))
        }

        "submit_response" => {
            let form = require_form(ctx, args).await?;
            if form.status != "published" {
                return Err(format!(
                    "Form \"{}\" is \"{}\" and not accepting responses",
                    form.slug, form.status
                ));
            }
            let raw_answers = args
                .get("answers")
                .and_then(Value::as_object)
                .ok_or_else(|| "answers must be an object".to_string())?;

            let title_to_id: HashMap<String, String> = form
                .questions
                .iter()
                .map(|q| (q.title.to_ascii_lowercase(), q.id.clone()))
                .collect();

            let mut normalized = Map::new();
            for (k, v) in raw_answers {
                let mapped_key = title_to_id
                    .get(&k.to_ascii_lowercase())
                    .cloned()
                    .unwrap_or_else(|| k.clone());
                normalized.insert(mapped_key, v.clone());
            }

            let missing: Vec<String> = form
                .questions
                .iter()
                .filter(|q| {
                    if !q.required {
                        return false;
                    }
                    match normalized.get(&q.id) {
                        None => true,
                        Some(Value::Null) => true,
                        Some(Value::String(s)) if s.is_empty() => true,
                        Some(Value::Array(arr)) if arr.is_empty() => true,
                        _ => false,
                    }
                })
                .map(|q| q.title.clone())
                .collect();

            if !missing.is_empty() {
                return Err(format!("Missing required answers: {}", missing.join(", ")));
            }

            let saved = insert_response(ctx.db.as_ref(), &form.id, normalized).await?;
            Ok(resolve_response_labels(&form, &saved))
        }

        "delete_response" => {
            let id = as_str(args.get("id")).ok_or_else(|| "id is required".to_string())?;
            let deleted = delete_response_record(ctx.db.as_ref(), id).await?;
            Ok(json!({ "deleted": deleted, "id": id }))
        }

        "list_files" => {
            let form_id = as_str(args.get("form_id"));
            let prefix = as_str(args.get("prefix"))
                .map(String::from)
                .or_else(|| form_id.map(|fid| format!("uploads/{fid}/")));
            let limit = as_usize(args.get("limit")).unwrap_or(100).clamp(1, 1000);
            let cursor = as_str(args.get("cursor"));
            let listed = ctx.uploads.list(prefix.as_deref(), limit, cursor).await?;
            let files: Vec<Value> = listed
                .objects
                .into_iter()
                .map(|o| {
                    let url = format!("{base_url}/api/files/{}", o.key);
                    json!({
                        "key": o.key,
                        "size": o.size,
                        "uploaded": o.uploaded,
                        "etag": o.etag,
                        "content_type": o.content_type,
                        "url": url,
                    })
                })
                .collect();
            Ok(json!({
                "files": files,
                "truncated": listed.truncated,
                "cursor": listed.cursor,
            }))
        }

        "delete_file" => {
            let key = as_str(args.get("key")).ok_or_else(|| "key is required".to_string())?;
            ctx.uploads.delete(key).await?;
            Ok(json!({ "deleted": true, "key": key }))
        }

        other => Err(format!("Unknown tool: {other}")),
    }
}

pub async fn read_resource(ctx: &AppContext, uri: &str) -> Result<(String, String), String> {
    let base_url = &ctx.openform_url;

    if uri == "openform://stats" {
        let stats = compute_stats(ctx).await?;
        let text = serde_json::to_string_pretty(&stats)
            .map_err(|e| format!("Failed to serialize stats: {e}"))?;
        return Ok(("application/json".to_string(), text));
    }

    if uri == "openform://forms" {
        let forms = list_forms(ctx.db.as_ref(), None, None).await?;
        let ids: Vec<String> = forms.iter().map(|f| f.id.clone()).collect();
        let counts = get_response_counts(ctx.db.as_ref(), &ids).await?;
        let rows: Vec<Value> = forms
            .iter()
            .map(|f| format_form_summary_row(f, *counts.get(&f.id).unwrap_or(&0), base_url))
            .collect();
        let text = serde_json::to_string_pretty(&rows)
            .map_err(|e| format!("Failed to serialize forms: {e}"))?;
        return Ok(("application/json".to_string(), text));
    }

    if let Some(rest) = uri.strip_prefix("openform://forms/") {
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        let raw_ref = parts.first().copied().unwrap_or("");
        let decoded = percent_decode_str(raw_ref)
            .decode_utf8()
            .map(|cow| cow.into_owned())
            .unwrap_or_else(|_| raw_ref.to_string());

        let form = find_form(ctx.db.as_ref(), Some(&decoded), Some(&decoded))
            .await?
            .ok_or_else(|| format!("Form not found: {decoded}"))?;

        if parts.len() == 1 {
            let counts =
                get_response_counts(ctx.db.as_ref(), std::slice::from_ref(&form.id)).await?;
            let full = format_full_form(&form, *counts.get(&form.id).unwrap_or(&0), base_url);
            let text = serde_json::to_string_pretty(&full)
                .map_err(|e| format!("Failed to serialize form: {e}"))?;
            return Ok(("application/json".to_string(), text));
        }
        if parts.len() == 2 && parts[1] == "responses" {
            let (responses, total) = list_responses(
                ctx.db.as_ref(),
                &form.id,
                ListResponsesOpts {
                    limit: Some(200),
                    offset: Some(0),
                    since: None,
                    until: None,
                },
            )
            .await?;
            let labeled: Vec<Value> = responses
                .iter()
                .map(|r| resolve_response_labels(&form, r))
                .collect();
            let text = serde_json::to_string_pretty(&json!({
                "total": total,
                "responses": labeled,
            }))
            .map_err(|e| format!("Failed to serialize responses: {e}"))?;
            return Ok(("application/json".to_string(), text));
        }
        if parts.len() == 2 && parts[1] == "summary" {
            let (responses, _) = list_responses(
                ctx.db.as_ref(),
                &form.id,
                ListResponsesOpts {
                    limit: Some(1000),
                    offset: Some(0),
                    since: None,
                    until: None,
                },
            )
            .await?;
            let summary = build_form_summary(&form, &responses);
            let text = serde_json::to_string_pretty(&summary)
                .map_err(|e| format!("Failed to serialize summary: {e}"))?;
            return Ok(("application/json".to_string(), text));
        }
    }

    Err(format!("Unknown resource URI: {uri}"))
}

async fn handle_single(ctx: &AppContext, req: &Value) -> Option<Value> {
    let obj = match req.as_object() {
        Some(o) => o,
        None => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid Request" }
            }));
        }
    };

    let method = obj.get("method").and_then(Value::as_str).unwrap_or("");
    let params = obj
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let has_id = obj.contains_key("id");
    let id = obj.get("id").cloned().unwrap_or(Value::Null);

    let is_notification = !has_id || method.starts_with("notifications/");
    if is_notification {
        return None;
    }

    let result: Result<Value, (i64, String)> = match method {
        "initialize" => {
            let requested = as_str(params.get("protocolVersion"));
            let negotiated = match requested {
                Some(v) if SUPPORTED_VERSIONS.contains(&v) => v,
                _ => PROTOCOL_VERSION,
            };
            Ok(json!({
                "protocolVersion": negotiated,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false },
                },
                "serverInfo": {
                    "name": SERVER_NAME,
                    "version": SERVER_VERSION,
                },
                "instructions": format!(
                    "MCP server for OpenForm ({}). Manage forms, questions, responses, summaries, CSV exports, and uploaded files.",
                    ctx.openform_url
                ),
            }))
        }

        "ping" => Ok(json!({})),

        "tools/list" => Ok(json!({ "tools": tool_definitions() })),

        "tools/call" => {
            let tool_name = as_str(params.get("name")).unwrap_or("");
            let tool_args = params
                .get("arguments")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            match call_tool(ctx, tool_name, &tool_args).await {
                Ok(data) => {
                    let text =
                        serde_json::to_string_pretty(&data).unwrap_or_else(|_| "null".into());
                    Ok(json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false,
                    }))
                }
                Err(msg) => Ok(json!({
                    "content": [{ "type": "text", "text": format!("Error: {msg}") }],
                    "isError": true,
                })),
            }
        }

        "resources/list" => Ok(json!({
            "resources": [
                {
                    "uri": "openform://stats",
                    "name": "OpenForm Stats",
                    "description": "Workspace form, response, and upload statistics",
                    "mimeType": "application/json",
                },
                {
                    "uri": "openform://forms",
                    "name": "OpenForm Forms",
                    "description": "All forms with response counts and public URLs",
                    "mimeType": "application/json",
                },
            ]
        })),

        "resources/templates/list" => Ok(json!({
            "resourceTemplates": [
                {
                    "uriTemplate": "openform://forms/{id}",
                    "name": "Form Details",
                    "description": "Full form definition (accepts form UUID or slug)",
                    "mimeType": "application/json",
                },
                {
                    "uriTemplate": "openform://forms/{id}/responses",
                    "name": "Form Responses",
                    "description": "Submitted responses for a form with resolved question labels",
                    "mimeType": "application/json",
                },
                {
                    "uriTemplate": "openform://forms/{id}/summary",
                    "name": "Form Summary",
                    "description": "Aggregated analytics for a form",
                    "mimeType": "application/json",
                },
            ]
        })),

        "resources/read" => match as_str(params.get("uri")) {
            None => Err((-32602, "Missing params.uri".to_string())),
            Some(uri) => match read_resource(ctx, uri).await {
                Ok((mime_type, text)) => Ok(json!({
                    "contents": [{ "uri": uri, "mimeType": mime_type, "text": text }]
                })),
                Err(msg) => Err((-32603, msg)),
            },
        },

        other => Err((-32601, format!("Method not found: {other}"))),
    };

    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    })
}

pub async fn handle_json_rpc(ctx: &AppContext, raw: &str) -> Option<String> {
    let parsed: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") },
                })
                .to_string(),
            );
        }
    };

    if let Value::Array(items) = parsed {
        let mut out = Vec::new();
        for item in &items {
            if let Some(res) = handle_single(ctx, item).await {
                out.push(res);
            }
        }
        if out.is_empty() {
            return None;
        }
        return Some(Value::Array(out).to_string());
    }

    if !parsed.is_object() {
        return Some(
            json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32600, "message": "Invalid Request" },
            })
            .to_string(),
        );
    }

    handle_single(ctx, &parsed).await.map(|v| v.to_string())
}

/// Maximum size in bytes for a single newline-delimited stdio JSON-RPC request frame (2 MiB).
pub const MAX_STDIO_LINE_BYTES: usize = 2 * 1024 * 1024;

/// Serve newline-delimited JSON-RPC over an async reader/writer pair with a bounded line cap.
#[cfg(feature = "native")]
pub async fn serve_stdio<R, W>(ctx: &AppContext, reader: R, mut writer: W) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = AsyncReadExt::take(&mut reader, (MAX_STDIO_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|e| format!("stdio read error: {e}"))?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_STDIO_LINE_BYTES {
            let err = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32600,
                    "message": format!("Request line too large (max {MAX_STDIO_LINE_BYTES} bytes)"),
                }
            })
            .to_string();
            writer
                .write_all(err.as_bytes())
                .await
                .map_err(|e| format!("stdio write error: {e}"))?;
            writer
                .write_all(b"\n")
                .await
                .map_err(|e| format!("stdio write error: {e}"))?;
            writer
                .flush()
                .await
                .map_err(|e| format!("stdio flush error: {e}"))?;
            break;
        }
        let line = match std::str::from_utf8(&buf) {
            Ok(s) => s,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: invalid UTF-8: {e}"),
                    }
                })
                .to_string();
                writer
                    .write_all(err.as_bytes())
                    .await
                    .map_err(|e| format!("stdio write error: {e}"))?;
                writer
                    .write_all(b"\n")
                    .await
                    .map_err(|e| format!("stdio write error: {e}"))?;
                writer
                    .flush()
                    .await
                    .map_err(|e| format!("stdio flush error: {e}"))?;
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(response) = handle_json_rpc(ctx, trimmed).await {
            writer
                .write_all(response.as_bytes())
                .await
                .map_err(|e| format!("stdio write error: {e}"))?;
            writer
                .write_all(b"\n")
                .await
                .map_err(|e| format!("stdio write error: {e}"))?;
            writer
                .flush()
                .await
                .map_err(|e| format!("stdio flush error: {e}"))?;
        }
    }
    Ok(())
}

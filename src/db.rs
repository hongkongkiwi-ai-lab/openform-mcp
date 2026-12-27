use std::collections::{BTreeMap, HashMap};

use chrono::Utc;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::storage::Database;
use crate::types::{
    Form, FormResponse, QuestionConfig, FORM_STATUSES, QUESTION_TYPES, THEME_PRESETS,
};

pub const DEFAULT_OPENFORM_URL: &str = "https://forms.coachmax.training";

/// Matches JS `encodeURIComponent` unreserved set: A-Z a-z 0-9 - _ . ! ~ * ' ( )
const URI_COMPONENT_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

pub fn normalize_base_url(url: Option<&str>) -> String {
    let raw = url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_OPENFORM_URL);
    raw.trim_end_matches('/').to_string()
}

pub fn public_form_url(base_url: &str, slug: &str) -> String {
    let encoded = utf8_percent_encode(slug, URI_COMPONENT_ENCODE_SET);
    format!("{base_url}/f/{encoded}")
}

pub fn slugify(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let trimmed = lower.trim();
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let cleaned = out.trim_matches('-');
    let truncated: String = cleaned.chars().take(48).collect();
    if truncated.is_empty() {
        let short = &Uuid::new_v4().to_string()[..8];
        format!("form-{short}")
    } else {
        truncated
    }
}

pub fn is_valid_status(v: &str) -> bool {
    FORM_STATUSES.contains(&v)
}

pub fn is_valid_theme(v: &str) -> bool {
    THEME_PRESETS.contains(&v)
}

pub fn is_valid_question_type(v: &str) -> bool {
    QUESTION_TYPES.contains(&v)
}

fn value_to_js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

pub fn validate_question(raw: &Value, index: Option<usize>) -> Result<QuestionConfig, String> {
    let label = match index {
        Some(i) => format!("Question #{}", i + 1),
        None => "Question".to_string(),
    };
    let obj = raw
        .as_object()
        .ok_or_else(|| format!("{label} must be an object"))?;

    let q_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if !is_valid_question_type(q_type) {
        let shown = obj
            .get("type")
            .map(value_to_js_string)
            .unwrap_or_else(|| "undefined".to_string());
        return Err(format!(
            "Invalid question type \"{shown}\". Allowed: {}",
            QUESTION_TYPES.join(", ")
        ));
    }

    let title = obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if title.is_empty() {
        return Err(format!("{label} requires a non-empty title"));
    }

    let id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let required = obj.get("required").and_then(Value::as_bool).unwrap_or(false);

    let description = obj
        .get("description")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let options = obj.get("options").and_then(Value::as_array).map(|arr| {
        arr.iter()
            .map(|v| value_to_js_string(v).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    });

    if (q_type == "dropdown" || q_type == "checkboxes")
        && options.as_ref().map(|o| o.is_empty()).unwrap_or(true)
    {
        return Err(format!("{label} ({q_type}) requires an options array"));
    }

    let min_value = obj
        .get("minValue")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite());
    let max_value = obj
        .get("maxValue")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite());

    let allowed_file_types = obj
        .get("allowedFileTypes")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(value_to_js_string).collect::<Vec<_>>());

    let max_file_size = obj
        .get("maxFileSize")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite());

    let placeholder = obj
        .get("placeholder")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from);

    Ok(QuestionConfig {
        id,
        question_type: q_type.to_string(),
        title: title.to_string(),
        description,
        required,
        options,
        min_value,
        max_value,
        allowed_file_types,
        max_file_size,
        placeholder,
    })
}

pub fn validate_questions(raw: &Value) -> Result<Vec<QuestionConfig>, String> {
    let arr = raw
        .as_array()
        .ok_or_else(|| "questions must be an array".to_string())?;
    arr.iter()
        .enumerate()
        .map(|(i, q)| validate_question(q, Some(i)))
        .collect()
}

fn row_str(row: &Map<String, Value>, key: &str) -> String {
    row.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn row_opt_str(row: &Map<String, Value>, key: &str) -> Option<String> {
    row.get(key).and_then(Value::as_str).map(String::from)
}

fn row_u64(row: &Map<String, Value>, key: &str) -> u64 {
    row.get(key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().map(|i| i.max(0) as u64))
                .or_else(|| v.as_f64().map(|f| f.max(0.0) as u64))
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0)
}

pub fn parse_form_row(row: &Map<String, Value>) -> Form {
    let questions_str = row_str(row, "questions");
    let questions: Vec<QuestionConfig> =
        serde_json::from_str(&questions_str).unwrap_or_default();
    Form {
        id: row_str(row, "id"),
        user_id: row_str(row, "user_id"),
        title: row_str(row, "title"),
        description: row_opt_str(row, "description"),
        slug: row_str(row, "slug"),
        status: row_str(row, "status"),
        theme: row_str(row, "theme"),
        questions,
        thank_you_message: row_str(row, "thank_you_message"),
        created_at: row_str(row, "created_at"),
        updated_at: row_str(row, "updated_at"),
    }
}

pub fn parse_response_row(row: &Map<String, Value>) -> FormResponse {
    let answers_str = row_str(row, "answers");
    let answers: Map<String, Value> = serde_json::from_str(&answers_str).unwrap_or_default();
    FormResponse {
        id: row_str(row, "id"),
        form_id: row_str(row, "form_id"),
        answers,
        submitted_at: row_str(row, "submitted_at"),
    }
}

pub async fn resolve_owner_user_id(
    db: &dyn Database,
    default_user_id: Option<&str>,
) -> Result<String, String> {
    if let Some(uid) = default_user_id.map(str::trim).filter(|s| !s.is_empty()) {
        let rows = db
            .query(
                "SELECT id FROM users WHERE id = ? LIMIT 1",
                &[Value::String(uid.to_string())],
            )
            .await?;
        if let Some(first) = rows.first() {
            let id = row_str(first, "id");
            if !id.is_empty() {
                return Ok(id);
            }
        }
    }

    let rows = db
        .query("SELECT id FROM users ORDER BY created_at ASC LIMIT 1", &[])
        .await?;
    if let Some(first) = rows.first() {
        let id = row_str(first, "id");
        if !id.is_empty() {
            return Ok(id);
        }
    }

    let now = now_iso();
    let id = "mcp-system".to_string();
    db.execute(
        "INSERT OR IGNORE INTO users (id, email, full_name, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
        &[
            Value::String(id.clone()),
            Value::String("mcp@coachmax.training".to_string()),
            Value::String("OpenForm MCP".to_string()),
            Value::String(now.clone()),
            Value::String(now),
        ],
    )
    .await?;
    Ok(id)
}

pub async fn get_response_counts(
    db: &dyn Database,
    form_ids: &[String],
) -> Result<HashMap<String, u64>, String> {
    let mut counts = HashMap::new();
    if form_ids.is_empty() {
        return Ok(counts);
    }
    let placeholders = vec!["?"; form_ids.len()].join(", ");
    let sql = format!(
        "SELECT form_id, COUNT(*) AS count FROM responses WHERE form_id IN ({placeholders}) GROUP BY form_id"
    );
    let params: Vec<Value> = form_ids.iter().cloned().map(Value::String).collect();
    let rows = db.query(&sql, &params).await?;
    for row in rows {
        counts.insert(row_str(&row, "form_id"), row_u64(&row, "count"));
    }
    Ok(counts)
}

pub async fn list_forms(
    db: &dyn Database,
    status: Option<&str>,
    search: Option<&str>,
) -> Result<Vec<Form>, String> {
    let mut clauses: Vec<&str> = Vec::new();
    let mut params: Vec<Value> = Vec::new();

    if let Some(st) = status {
        clauses.push("status = ?");
        params.push(Value::String(st.to_string()));
    }
    if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
        clauses.push(
            "(LOWER(title) LIKE ? OR LOWER(COALESCE(description, '')) LIKE ? OR LOWER(slug) LIKE ?)",
        );
        let pat = format!("%{}%", q.to_ascii_lowercase());
        params.push(Value::String(pat.clone()));
        params.push(Value::String(pat.clone()));
        params.push(Value::String(pat));
    }

    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", clauses.join(" AND "))
    };
    let sql = format!("SELECT * FROM forms {where_clause} ORDER BY updated_at DESC");
    let rows = db.query(&sql, &params).await?;
    Ok(rows.iter().map(parse_form_row).collect())
}

pub async fn find_form(
    db: &dyn Database,
    id: Option<&str>,
    slug: Option<&str>,
) -> Result<Option<Form>, String> {
    if let Some(id_val) = id.map(str::trim).filter(|s| !s.is_empty()) {
        let rows = db
            .query(
                "SELECT * FROM forms WHERE id = ? LIMIT 1",
                &[Value::String(id_val.to_string())],
            )
            .await?;
        if let Some(row) = rows.first() {
            return Ok(Some(parse_form_row(row)));
        }
    }
    if let Some(slug_val) = slug.map(str::trim).filter(|s| !s.is_empty()) {
        let rows = db
            .query(
                "SELECT * FROM forms WHERE slug = ? LIMIT 1",
                &[Value::String(slug_val.to_string())],
            )
            .await?;
        if let Some(row) = rows.first() {
            return Ok(Some(parse_form_row(row)));
        }
    }
    Ok(None)
}

pub async fn ensure_unique_slug(
    db: &dyn Database,
    user_id: &str,
    base_slug: &str,
    exclude_form_id: Option<&str>,
) -> Result<String, String> {
    let mut candidate = slugify(base_slug);
    for _ in 0..20 {
        let existing = if let Some(excl) = exclude_form_id {
            db.query(
                "SELECT id FROM forms WHERE user_id = ? AND slug = ? AND id != ? LIMIT 1",
                &[
                    Value::String(user_id.to_string()),
                    Value::String(candidate.clone()),
                    Value::String(excl.to_string()),
                ],
            )
            .await?
        } else {
            db.query(
                "SELECT id FROM forms WHERE user_id = ? AND slug = ? LIMIT 1",
                &[
                    Value::String(user_id.to_string()),
                    Value::String(candidate.clone()),
                ],
            )
            .await?
        };
        if existing.is_empty() {
            return Ok(candidate);
        }
        let prefix: String = slugify(base_slug).chars().take(39).collect();
        let rand = &Uuid::new_v4().to_string()[..6];
        candidate = format!("{prefix}-{rand}");
    }
    let prefix: String = slugify(base_slug).chars().take(35).collect();
    let ts = Utc::now().timestamp_millis();
    Ok(format!("{prefix}-{ts}"))
}

pub struct CreateFormParams {
    pub title: String,
    pub description: Option<String>,
    pub slug: Option<String>,
    pub status: String,
    pub theme: String,
    pub questions: Vec<QuestionConfig>,
    pub thank_you_message: String,
}

pub async fn create_form_record(
    db: &dyn Database,
    default_user_id: Option<&str>,
    params: CreateFormParams,
) -> Result<Form, String> {
    let user_id = resolve_owner_user_id(db, default_user_id).await?;
    let id = Uuid::new_v4().to_string();
    let base_slug = params.slug.as_deref().unwrap_or(&params.title);
    let slug = ensure_unique_slug(db, &user_id, base_slug, None).await?;
    let now = now_iso();
    let questions_json = serde_json::to_string(&params.questions)
        .map_err(|e| format!("Failed to serialize questions: {e}"))?;

    db.execute(
        "INSERT INTO forms (id, user_id, title, description, slug, status, theme, questions, thank_you_message, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        &[
            Value::String(id.clone()),
            Value::String(user_id.clone()),
            Value::String(params.title.clone()),
            params.description.clone().map(Value::String).unwrap_or(Value::Null),
            Value::String(slug.clone()),
            Value::String(params.status.clone()),
            Value::String(params.theme.clone()),
            Value::String(questions_json),
            Value::String(params.thank_you_message.clone()),
            Value::String(now.clone()),
            Value::String(now.clone()),
        ],
    )
    .await?;

    Ok(Form {
        id,
        user_id,
        title: params.title,
        description: params.description,
        slug,
        status: params.status,
        theme: params.theme,
        questions: params.questions,
        thank_you_message: params.thank_you_message,
        created_at: now.clone(),
        updated_at: now,
    })
}

#[derive(Default)]
pub struct UpdateFormParams {
    pub title: Option<String>,
    /// `Some(None)` explicitly clears description to NULL; `None` keeps existing.
    pub description: Option<Option<String>>,
    pub slug: Option<String>,
    pub status: Option<String>,
    pub theme: Option<String>,
    pub questions: Option<Vec<QuestionConfig>>,
    pub thank_you_message: Option<String>,
}

pub async fn update_form_record(
    db: &dyn Database,
    existing: &Form,
    updates: UpdateFormParams,
) -> Result<Form, String> {
    let next_title = updates.title.unwrap_or_else(|| existing.title.clone());
    let next_description = match updates.description {
        Some(d) => d,
        None => existing.description.clone(),
    };
    let next_slug = match updates.slug {
        Some(s) => slugify(&s),
        None => existing.slug.clone(),
    };
    let next_status = updates.status.unwrap_or_else(|| existing.status.clone());
    let next_theme = updates.theme.unwrap_or_else(|| existing.theme.clone());
    let next_questions = updates
        .questions
        .unwrap_or_else(|| existing.questions.clone());
    let next_thank_you = updates
        .thank_you_message
        .unwrap_or_else(|| existing.thank_you_message.clone());
    let now = now_iso();
    let questions_json = serde_json::to_string(&next_questions)
        .map_err(|e| format!("Failed to serialize questions: {e}"))?;

    let res = db
        .execute(
            "UPDATE forms SET title = ?, description = ?, slug = ?, status = ?, theme = ?, questions = ?, thank_you_message = ?, updated_at = ? WHERE id = ?",
            &[
                Value::String(next_title.clone()),
                next_description.clone().map(Value::String).unwrap_or(Value::Null),
                Value::String(next_slug.clone()),
                Value::String(next_status.clone()),
                Value::String(next_theme.clone()),
                Value::String(questions_json),
                Value::String(next_thank_you.clone()),
                Value::String(now.clone()),
                Value::String(existing.id.clone()),
            ],
        )
        .await;

    if let Err(msg) = res {
        if msg.contains("UNIQUE constraint failed") {
            return Err(format!(
                "Slug \"{next_slug}\" is already in use by another form"
            ));
        }
        return Err(msg);
    }

    Ok(Form {
        id: existing.id.clone(),
        user_id: existing.user_id.clone(),
        title: next_title,
        description: next_description,
        slug: next_slug,
        status: next_status,
        theme: next_theme,
        questions: next_questions,
        thank_you_message: next_thank_you,
        created_at: existing.created_at.clone(),
        updated_at: now,
    })
}

pub async fn delete_form_record(db: &dyn Database, form_id: &str) -> Result<bool, String> {
    let changes = db
        .execute(
            "DELETE FROM forms WHERE id = ?",
            &[Value::String(form_id.to_string())],
        )
        .await?;
    Ok(changes > 0)
}

pub struct ListResponsesOpts<'a> {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    pub since: Option<&'a str>,
    pub until: Option<&'a str>,
}

pub async fn list_responses(
    db: &dyn Database,
    form_id: &str,
    opts: ListResponsesOpts<'_>,
) -> Result<(Vec<FormResponse>, u64), String> {
    let mut clauses = vec!["form_id = ?"];
    let mut params = vec![Value::String(form_id.to_string())];

    if let Some(since) = opts.since {
        clauses.push("submitted_at >= ?");
        params.push(Value::String(since.to_string()));
    }
    if let Some(until) = opts.until {
        clauses.push("submitted_at <= ?");
        params.push(Value::String(until.to_string()));
    }
    let where_clause = clauses.join(" AND ");

    let count_sql = format!("SELECT COUNT(*) AS count FROM responses WHERE {where_clause}");
    let count_rows = db.query(&count_sql, &params).await?;
    let total = count_rows
        .first()
        .map(|r| row_u64(r, "count"))
        .unwrap_or(0);

    let limit = opts.limit.unwrap_or(100).clamp(1, 1000) as i64;
    let offset = opts.offset.unwrap_or(0) as i64;

    let mut page_params = params;
    page_params.push(Value::Number(limit.into()));
    page_params.push(Value::Number(offset.into()));

    let sql = format!(
        "SELECT * FROM responses WHERE {where_clause} ORDER BY submitted_at DESC LIMIT ? OFFSET ?"
    );
    let rows = db.query(&sql, &page_params).await?;
    let responses = rows.iter().map(parse_response_row).collect();
    Ok((responses, total))
}

pub async fn get_response_by_id(
    db: &dyn Database,
    response_id: &str,
) -> Result<Option<FormResponse>, String> {
    let rows = db
        .query(
            "SELECT * FROM responses WHERE id = ? LIMIT 1",
            &[Value::String(response_id.to_string())],
        )
        .await?;
    Ok(rows.first().map(parse_response_row))
}

pub async fn insert_response(
    db: &dyn Database,
    form_id: &str,
    answers: Map<String, Value>,
) -> Result<FormResponse, String> {
    let id = Uuid::new_v4().to_string();
    let now = now_iso();
    let answers_json = serde_json::to_string(&answers)
        .map_err(|e| format!("Failed to serialize answers: {e}"))?;
    db.execute(
        "INSERT INTO responses (id, form_id, answers, submitted_at) VALUES (?, ?, ?, ?)",
        &[
            Value::String(id.clone()),
            Value::String(form_id.to_string()),
            Value::String(answers_json),
            Value::String(now.clone()),
        ],
    )
    .await?;
    Ok(FormResponse {
        id,
        form_id: form_id.to_string(),
        answers,
        submitted_at: now,
    })
}

pub async fn delete_response_record(
    db: &dyn Database,
    response_id: &str,
) -> Result<bool, String> {
    let changes = db
        .execute(
            "DELETE FROM responses WHERE id = ?",
            &[Value::String(response_id.to_string())],
        )
        .await?;
    Ok(changes > 0)
}

pub fn resolve_response_labels(form: &Form, response: &FormResponse) -> Value {
    let by_id: HashMap<&str, &QuestionConfig> = form
        .questions
        .iter()
        .map(|q| (q.id.as_str(), q))
        .collect();
    let mut labeled = Map::new();
    for (key, value) in &response.answers {
        let label = by_id
            .get(key.as_str())
            .map(|q| q.title.clone())
            .unwrap_or_else(|| key.clone());
        labeled.insert(label, value.clone());
    }
    json!({
        "id": response.id,
        "form_id": response.form_id,
        "submitted_at": response.submitted_at,
        "answers": response.answers,
        "labeled_answers": labeled,
    })
}

fn format_js_number_key(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn parse_numeric_answer(val: &Value) -> Option<f64> {
    match val {
        Value::Number(n) => n.as_f64().filter(|f| f.is_finite()),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<f64>().ok().filter(|f| f.is_finite())
            }
        }
        _ => None,
    }
}

pub fn build_form_summary(form: &Form, responses: &[FormResponse]) -> Value {
    let total = responses.len();
    let latest_submitted_at = responses.first().map(|r| r.submitted_at.clone());
    let oldest_submitted_at = responses.last().map(|r| r.submitted_at.clone());

    let question_summaries: Vec<Value> = form
        .questions
        .iter()
        .map(|q| {
            let mut answered: usize = 0;
            let mut option_counts: BTreeMap<String, u64> = BTreeMap::new();
            let mut numeric_values: Vec<f64> = Vec::new();

            for r in responses {
                let Some(val) = r.answers.get(&q.id) else {
                    continue;
                };
                match val {
                    Value::Null => continue,
                    Value::String(s) if s.is_empty() => continue,
                    Value::Array(arr) if arr.is_empty() => continue,
                    _ => {}
                }
                answered += 1;

                match q.question_type.as_str() {
                    "dropdown" | "yes_no" => {
                        let k = value_to_js_string(val);
                        *option_counts.entry(k).or_insert(0) += 1;
                    }
                    "checkboxes" => {
                        if let Some(arr) = val.as_array() {
                            for item in arr {
                                let k = value_to_js_string(item);
                                *option_counts.entry(k).or_insert(0) += 1;
                            }
                        }
                    }
                    "rating" | "opinion_scale" | "number" => {
                        if let Some(num) = parse_numeric_answer(val) {
                            numeric_values.push(num);
                            if q.question_type == "rating" || q.question_type == "opinion_scale" {
                                let k = format_js_number_key(num);
                                *option_counts.entry(k).or_insert(0) += 1;
                            }
                        }
                    }
                    _ => {}
                }
            }

            let answer_rate = if total > 0 {
                ((answered as f64 / total as f64) * 1000.0).round() / 10.0
            } else {
                0.0
            };

            let mut summary = Map::new();
            summary.insert("id".to_string(), json!(q.id));
            summary.insert("title".to_string(), json!(q.title));
            summary.insert("type".to_string(), json!(q.question_type));
            summary.insert("required".to_string(), json!(q.required));
            summary.insert("answered_count".to_string(), json!(answered));
            summary.insert("answer_rate".to_string(), json!(answer_rate));

            if !option_counts.is_empty() {
                summary.insert("option_counts".to_string(), json!(option_counts));
            }
            if !numeric_values.is_empty() {
                let sum: f64 = numeric_values.iter().sum();
                let avg = ((sum / numeric_values.len() as f64) * 100.0).round() / 100.0;
                let min = numeric_values
                    .iter()
                    .copied()
                    .fold(f64::INFINITY, f64::min);
                let max = numeric_values
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                summary.insert(
                    "numeric".to_string(),
                    json!({
                        "average": avg,
                        "min": min,
                        "max": max,
                    }),
                );
            }

            Value::Object(summary)
        })
        .collect();

    json!({
        "form_id": form.id,
        "title": form.title,
        "slug": form.slug,
        "status": form.status,
        "total_responses": total,
        "latest_submitted_at": latest_submitted_at,
        "oldest_submitted_at": oldest_submitted_at,
        "questions": question_summaries,
    })
}

pub fn escape_csv_cell(value: Option<&Value>) -> String {
    let Some(val) = value else {
        return String::new();
    };
    let s = match val {
        Value::Null => return String::new(),
        Value::Array(arr) => arr
            .iter()
            .map(value_to_js_string)
            .collect::<Vec<_>>()
            .join("; "),
        Value::Object(_) => serde_json::to_string(val).unwrap_or_default(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
    };
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

pub fn build_responses_csv(form: &Form, responses: &[FormResponse]) -> String {
    let mut headers: Vec<String> = Vec::with_capacity(2 + form.questions.len());
    headers.push("response_id".to_string());
    headers.push("submitted_at".to_string());
    for q in &form.questions {
        headers.push(q.title.clone());
    }

    let mut lines: Vec<String> = Vec::with_capacity(1 + responses.len());
    lines.push(
        headers
            .iter()
            .map(|h| escape_csv_cell(Some(&Value::String(h.clone()))))
            .collect::<Vec<_>>()
            .join(","),
    );

    for r in responses {
        let mut cells: Vec<String> = Vec::with_capacity(2 + form.questions.len());
        cells.push(escape_csv_cell(Some(&Value::String(r.id.clone()))));
        cells.push(escape_csv_cell(Some(&Value::String(r.submitted_at.clone()))));
        for q in &form.questions {
            cells.push(escape_csv_cell(r.answers.get(&q.id)));
        }
        lines.push(cells.join(","));
    }

    lines.join("\n")
}

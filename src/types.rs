use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const QUESTION_TYPES: &[&str] = &[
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

pub const FORM_STATUSES: &[&str] = &["draft", "published", "closed"];

pub const THEME_PRESETS: &[&str] = &[
    "midnight",
    "ocean",
    "sunset",
    "forest",
    "lavender",
    "minimal",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuestionConfig {
    pub id: String,
    #[serde(rename = "type")]
    pub question_type: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(rename = "minValue", skip_serializing_if = "Option::is_none")]
    pub min_value: Option<f64>,
    #[serde(rename = "maxValue", skip_serializing_if = "Option::is_none")]
    pub max_value: Option<f64>,
    #[serde(rename = "allowedFileTypes", skip_serializing_if = "Option::is_none")]
    pub allowed_file_types: Option<Vec<String>>,
    #[serde(rename = "maxFileSize", skip_serializing_if = "Option::is_none")]
    pub max_file_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Form {
    pub id: String,
    pub user_id: String,
    pub title: String,
    pub description: Option<String>,
    pub slug: String,
    pub status: String,
    pub theme: String,
    pub questions: Vec<QuestionConfig>,
    pub thank_you_message: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FormResponse {
    pub id: String,
    pub form_id: String,
    pub answers: Map<String, Value>,
    pub submitted_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileObject {
    pub key: String,
    pub size: u64,
    pub uploaded: String,
    pub etag: Option<String>,
    pub content_type: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileListResult {
    pub objects: Vec<FileObject>,
    pub truncated: bool,
    pub cursor: Option<String>,
}

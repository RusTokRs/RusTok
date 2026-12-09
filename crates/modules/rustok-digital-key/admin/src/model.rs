use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalDocument {
    pub id: String,
    pub transaction_number: String,
    pub document_id: Option<String>,
    pub posted_at: String,
    pub is_storno: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalPage {
    pub entries: Vec<JournalDocument>,
    pub next_before_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub field_key: String,
    pub field_type: String,
    pub label: BTreeMap<String, String>,
    pub is_active: bool,
    pub is_localized: bool,
    pub is_required: bool,
}

pub type FieldValues = BTreeMap<String, Value>;

#[derive(Clone)]
pub struct FieldDefinition {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub required: bool,
}

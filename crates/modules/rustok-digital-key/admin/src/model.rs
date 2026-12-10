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

#[derive(Clone, Debug, Deserialize)]
pub struct Unit {
    pub id: String,
    pub pool: String,
    pub source: String,
    pub location: String,
    pub received_at: i64,
    pub currency: String,
    pub unit_cost: String,
    pub issued_at: Option<i64>,
    pub sale: Option<UnitSale>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UnitSale {
    pub channel: Option<String>,
    pub store_id: String,
    pub order_id: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UnitsPage {
    pub units: Vec<Unit>,
    pub next_before_id: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct UnitFilter {
    pub pool: String,
    pub batch_id: Option<String>,
    pub cursors: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct ReceiptInput {
    pub id: uuid::Uuid,
    pub pool: String,
    pub source: String,
    pub location: String,
    pub currency: String,
    pub unit_cost: String,
}

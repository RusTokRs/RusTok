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
    pub initiated_by_user_id: Option<String>,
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

#[derive(Clone, Debug)]
pub struct JournalFocus {
    pub document_id: String,
    pub number: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockJournalBatch {
    pub receives: Vec<StockSourceLinks>,
    pub issues: Vec<StockSourceLinks>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockSourceLinks {
    pub document_id: String,
    pub entries: Vec<StockJournalEntry>,
    pub incomplete: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StockJournalEntry {
    pub id: String,
    pub transaction_number: String,
    pub is_storno: bool,
}

#[derive(Clone)]
pub struct FieldDefinition {
    pub key: String,
    pub label: String,
    pub kind: String,
    pub required: bool,
    pub localized: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Unit {
    pub id: String,
    pub batch_id: String,
    pub pool: String,
    pub source: String,
    pub location: String,
    pub received_at: i64,
    pub recorded_by: String,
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
    pub receipt_id: String,
    pub invoice_id: String,
    pub invoice_number: String,
    pub line_id: String,
    pub paid_at: Option<i64>,
    pub approved_by: String,
    pub delivery_started_at: Option<i64>,
    pub delivered_at: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UnitsPage {
    pub units: Vec<Unit>,
    pub next_before_id: Option<String>,
    #[serde(default)]
    pub can_reveal: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SaleOrder {
    pub id: String,
    pub invoice_number: String,
    pub order_id: String,
    pub sales_channel: Option<String>,
    pub received_at: i64,
    pub paid_at: Option<i64>,
    pub approved_at: Option<i64>,
    pub rejected_at: Option<i64>,
    pub delivery_started_at: Option<i64>,
    pub delivered_at: Option<i64>,
}

#[derive(Clone, serde::Serialize)]
pub struct OrderFilter {
    pub offset: u32,
    pub pending_only: bool,
    pub sales_channel: Option<String>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct UnitFilter {
    pub pool: String,
    pub batch_id: Option<String>,
    pub cursors: Vec<String>,
    pub sales_channel: String,
    pub issued_from_ms: Option<i64>,
    pub issued_until_ms: Option<i64>,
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub struct Workspace {
    pub can_reveal: bool,
    pub can_receive: bool,
    pub can_decide: bool,
    pub can_post: bool,
    pub can_read_journal: bool,
    pub can_read_fields: bool,
    pub can_create_fields: bool,
    pub can_edit_fields: bool,
}

#[derive(Clone, Deserialize)]
pub struct OrderDetails {
    #[serde(flatten)]
    pub order: SaleOrder,
    pub store_id: String,
    pub lines: Vec<OrderLine>,
}

#[derive(Clone, Deserialize)]
pub struct OrderLine {
    pub line_id: String,
    pub pool: String,
    pub quantity: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Approve,
    Reject,
}

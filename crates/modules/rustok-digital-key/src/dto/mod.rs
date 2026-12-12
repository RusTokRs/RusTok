use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::DigitalKeyError;

pub(crate) const MAX_KEYS: usize = 1000;
pub(crate) const MAX_INVOICE_KEYS: usize = 500;

pub(crate) fn label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportQuery {
    pub id: Uuid,
    pub format: ImportFormat,
    pub source: String,
    pub pool: String,
    pub location: String,
    pub currency: String,
    pub unit_cost: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ImportFormat {
    Csv,
    Xlsx,
    Xml,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Invoice {
    pub invoice_id: String,
    pub invoice_number: String,
    pub order_id: String,
    pub store_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid_at: Option<i64>,
    pub lines: Vec<InvoiceLine>,
}

impl Invoice {
    pub fn normalize(&mut self) -> Result<(), DigitalKeyError> {
        let references = [
            &self.invoice_id,
            &self.invoice_number,
            &self.order_id,
            &self.store_id,
        ];
        if !references.into_iter().all(|value| label(value))
            || self.lines.is_empty()
            || self.lines.len() > MAX_INVOICE_KEYS
        {
            return Err(DigitalKeyError::Invalid(
                "invalid invoice references or line count",
            ));
        }
        self.lines
            .sort_unstable_by(|a, b| a.line_id.cmp(&b.line_id));
        let mut total = 0;
        for line in &self.lines {
            if !label(&line.line_id) || !label(&line.pool) || !(1..=500).contains(&line.quantity) {
                return Err(DigitalKeyError::Invalid("invalid invoice line"));
            }
            total += line.quantity;
        }
        if total > MAX_INVOICE_KEYS as i32
            || self.lines.windows(2).any(|p| p[0].line_id == p[1].line_id)
        {
            return Err(DigitalKeyError::Invalid(
                "invoice has too many units or duplicate lines",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct InvoiceLine {
    pub line_id: String,
    pub pool: String,
    pub quantity: i32,
}

#[derive(Serialize)]
pub(crate) struct Receipt {
    pub id: Uuid,
}

#[derive(Serialize)]
pub(crate) struct ReceiptStatus {
    pub id: Uuid,
    pub issued: bool,
}

#[derive(Serialize)]
pub(crate) struct InvoiceView {
    pub id: Uuid,
    pub invoice_id: String,
    pub invoice_number: String,
    pub order_id: String,
    pub store_id: String,
    pub sales_channel: Option<String>,
    pub received_at: i64,
    pub paid_at: Option<i64>,
    pub approved_at: Option<i64>,
    pub rejected_at: Option<i64>,
    pub delivery_started_at: Option<i64>,
    pub delivered_at: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<InvoiceLine>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allocations: Vec<Allocation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InvoiceQuery {
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub pending_only: bool,
    pub sales_channel: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Allocation {
    pub line_id: String,
    pub batch_id: Uuid,
    pub issued_at: i64,
    pub quantity: i64,
    pub currency: String,
    pub unit_cost_minor: i64,
}

#[derive(Serialize)]
pub(crate) struct DisclosedKey {
    pub line_id: String,
    pub pool: String,
    pub product_key: String,
}

#[derive(Serialize)]
pub(crate) struct DisclosedUnit {
    pub id: Uuid,
    pub product_key: String,
}

#[derive(Serialize)]
pub(crate) struct StockRow {
    pub batch_id: Uuid,
    pub source: String,
    pub pool: String,
    pub location: String,
    pub received_at: i64,
    pub currency: String,
    pub unit_cost_minor: i64,
    pub received: i64,
    pub issued: i64,
    pub available: i64,
    pub issued_in_period: i64,
    pub received_in_period: i64,
    pub issued_cost_in_period_minor: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StockQuery {
    pub pool: String,
    pub from_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub offset: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnitsQuery {
    pub pool: Option<String>,
    pub batch_id: Option<Uuid>,
    pub before_id: Option<Uuid>,
    pub sales_channel: Option<String>,
    pub issued_from_ms: Option<i64>,
    pub issued_until_ms: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct UnitRow {
    pub id: Uuid,
    pub batch_id: Uuid,
    pub pool: String,
    pub source: String,
    pub location: String,
    pub received_at: i64,
    pub recorded_by: Uuid,
    pub currency: String,
    pub unit_cost: String,
    pub issued_at: Option<i64>,
    pub sale: Option<UnitSale>,
}

#[derive(Serialize)]
pub(crate) struct UnitSale {
    pub channel: Option<String>,
    pub store_id: String,
    pub order_id: String,
    pub receipt_id: Uuid,
    pub invoice_id: String,
    pub invoice_number: String,
    pub line_id: String,
    pub paid_at: Option<i64>,
    pub approved_by: Uuid,
    pub delivery_started_at: Option<i64>,
    pub delivered_at: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct UnitsPage {
    pub units: Vec<UnitRow>,
    pub next_before_id: Option<Uuid>,
}

#[derive(Serialize)]
pub(crate) struct InventoryPage {
    #[serde(flatten)]
    pub page: UnitsPage,
    pub can_reveal: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PoolReportQuery {
    pub from_ms: Option<i64>,
    pub until_ms: Option<i64>,
}

#[derive(Serialize)]
pub(crate) struct PoolReportRow {
    pub pool: String,
    pub received: i64,
    pub sold: i64,
    pub available: i64,
    pub updated_at_ms: Option<i64>,
}

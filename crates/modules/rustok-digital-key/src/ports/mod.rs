use std::collections::BTreeMap;

use rustok_api::{PortContext, PortError};
use serde::Deserialize;
use uuid::Uuid;

/// Immutable owner facts eligible for a tenant-configured posting rule.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockOperation {
    Receive,
    Issue,
}

impl StockOperation {
    pub fn operation_type(self) -> &'static str {
        match self {
            Self::Receive => "receive",
            Self::Issue => "issue",
        }
    }
}

/// Qualified local accounting dependency. Accounting owns rule and journal persistence.
#[async_trait::async_trait]
pub trait StockPostingPort: Send + Sync {
    async fn post(
        &self,
        context: PortContext,
        initiated_by: Uuid,
        operation: StockOperation,
        document_id: Uuid,
        amounts_by_currency: BTreeMap<String, i64>,
    ) -> Result<Uuid, PortError>;
}

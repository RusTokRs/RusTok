use serde::Deserialize;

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

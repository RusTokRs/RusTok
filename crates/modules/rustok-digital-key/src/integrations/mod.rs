use std::sync::Arc;

use sea_orm::DatabaseConnection;

use crate::ports::StockPostingPort;

/// Embedded composition of the selected Accounting provider.
#[derive(Clone)]
pub struct StockPostingPortFactory(pub fn(DatabaseConnection) -> Arc<dyn StockPostingPort>);

use std::sync::Arc;

use rustok_accounting_ports::AccountingDocumentPostingPort;
use sea_orm::DatabaseConnection;

/// Embedded composition of the selected Accounting provider.
#[derive(Clone)]
pub struct DocumentPostingProvider(
    pub fn(DatabaseConnection) -> Arc<dyn AccountingDocumentPostingPort>,
);

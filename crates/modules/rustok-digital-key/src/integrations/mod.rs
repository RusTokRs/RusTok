use std::sync::Arc;

use rustok_accounting_ports::AccountingDocumentPostingPort;
use sea_orm::DatabaseConnection;

/// Embedded composition of the selected Accounting provider.
#[derive(Clone)]
pub struct DocumentPostingProvider(
    pub fn(DatabaseConnection) -> Arc<dyn AccountingDocumentPostingPort>,
);

/// Register the owner worker only in a host whose composition selected both owners.
pub fn register_stock_posting_worker(extensions: &mut rustok_core::ModuleRuntimeExtensions) {
    extensions
        .get_or_insert_with::<rustok_runtime::ModuleWorkRegistrations, _>(Default::default)
        .register(Arc::new(
            crate::services::posting_queue::PostingWorkRegistration,
        ));
}

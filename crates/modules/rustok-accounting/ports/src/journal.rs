use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

use crate::journal_dto::{JournalTransactionResponse, PostJournalTransactionInput};

#[async_trait]
pub trait AccountingJournalPort: Send + Sync {
    /// Posts a balanced double-entry journal transaction.
    ///
    /// Validates that total debits equal total credits per currency.
    async fn post_transaction(
        &self,
        context: PortContext,
        input: PostJournalTransactionInput,
    ) -> Result<JournalTransactionResponse, PortError>;

    /// Creates an immutable reverse storno transaction for an existing transaction.
    async fn post_storno_reversal(
        &self,
        context: PortContext,
        original_transaction_id: Uuid,
        reason: Option<String>,
    ) -> Result<JournalTransactionResponse, PortError>;
}

/// Immutable journal read capability. Required for checking full storno semantics.
#[async_trait]
pub trait AccountingJournalReadPort: Send + Sync {
    async fn read_transaction(
        &self,
        context: PortContext,
        id: Uuid,
    ) -> Result<JournalTransactionResponse, PortError>;
}

/// Read and raw-journal command ports selected together at composition.
#[derive(Clone)]
pub struct AccountingJournalRuntime {
    read: std::sync::Arc<dyn AccountingJournalReadPort>,
    command: std::sync::Arc<dyn AccountingJournalPort>,
}
impl AccountingJournalRuntime {
    pub fn new(
        read: std::sync::Arc<dyn AccountingJournalReadPort>,
        command: std::sync::Arc<dyn AccountingJournalPort>,
    ) -> Self {
        Self { read, command }
    }
    pub fn read_port(&self) -> std::sync::Arc<dyn AccountingJournalReadPort> {
        self.read.clone()
    }
    pub fn command_port(&self) -> std::sync::Arc<dyn AccountingJournalPort> {
        self.command.clone()
    }
}

use uuid::Uuid;

/// The canonical aliases of an existing Channel reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelIdentity {
    pub id: Uuid,
    pub slug: String,
}

#[cfg(feature = "embedded-write")]
#[derive(Debug, thiserror::Error)]
pub enum ChannelWriteReferenceError {
    #[error("{0}")]
    InvalidReference(String),
    /// The caller must roll back and retry its entire transaction.
    #[error("{0}")]
    RetryTransaction(String),
    #[error("Channel write reference storage failed")]
    Storage(#[source] sea_orm::DbErr),
}

/// Co-located Channel participation in another owner's write transaction.
///
/// Only an authorized embedded caller may supply a transaction and its trusted
/// tenant. The provider must use that exact transaction and must not commit,
/// roll it back, or open a replacement transaction. Successful admission pins
/// the referenced identity until the caller's transaction ends. Unlike public
/// selection, inactive Channel references are valid for administrative writes.
/// An unscoped write does not call this port.
#[cfg(feature = "embedded-write")]
#[async_trait::async_trait]
pub trait ChannelWriteReferencePort: Send + Sync {
    async fn lock_channel_reference(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        selector: crate::ChannelSelection,
    ) -> Result<ChannelIdentity, ChannelWriteReferenceError>;
}

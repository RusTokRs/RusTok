use uuid::Uuid;

use crate::{ChannelIdentity, ChannelSelection};

/// The existing storage view of the caller, not a provider-selected database.
#[derive(Clone, Copy)]
pub enum ChannelReferenceConnection<'a> {
    Connection(&'a sea_orm::DatabaseConnection),
    Transaction(&'a sea_orm::DatabaseTransaction),
}

#[derive(Debug, thiserror::Error)]
pub enum ChannelReferenceReadError {
    #[error("{0}")]
    InvalidReference(String),
    #[error("Channel reference storage failed")]
    Storage(#[source] sea_orm::DbErr),
}

/// Resolves a persisted Channel reference for a trusted, authorized embedded
/// caller. Reuses the supplied connection or transaction and does not lock
/// the identity for writing. Inactive identities remain valid references.
/// This is not public channel admission. Missing, foreign and contradictory
/// references are errors, not unscoped reads.
#[async_trait::async_trait]
pub trait ChannelReferenceReadPort: Send + Sync {
    async fn read_channel_reference(
        &self,
        connection: ChannelReferenceConnection<'_>,
        tenant_id: Uuid,
        selector: ChannelSelection,
    ) -> Result<ChannelIdentity, ChannelReferenceReadError>;
}

use rustok_api::{PortContext, PortError};
use sea_orm::DatabaseTransaction;

use crate::{ChannelIndexIdentitySelector, ChannelIndexIdentitySnapshot};

/// Embedded identity read in the caller's existing PostgreSQL snapshot.
/// Requires the same service grant and deadline as `ChannelIndexIdentityReadPort`.
/// The provider never opens, commits, or rolls back the caller's transaction.
#[async_trait::async_trait]
pub trait ChannelIndexIdentityTransactionReadPort: Send + Sync {
    async fn read_index_identity_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        selector: ChannelIndexIdentitySelector,
    ) -> Result<ChannelIndexIdentitySnapshot, PortError>;
}

use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
use uuid::Uuid;

pub const CHANNEL_PUBLIC_MODULE_READ_CLAIM: &str = "channel:public_module:read";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelPublicModuleSelector {
    Id(Uuid),
    Slug(String),
    /// Match both trusted request selectors in one tenant-scoped observation.
    /// Unlike a standalone slug selector, this requires the exact stored slug.
    IdAndSlug {
        id: Uuid,
        slug: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadChannelPublicModule {
    pub channel: ChannelPublicModuleSelector,
    pub module_slug: String,
}

/// Channel-owned availability for a tenant-scoped public request. The
/// caller supplies an authenticated service context with the read claim and
/// deadline. Inactive channels and explicit denials produce `false`, as does
/// an unknown slug or mismatched ID/slug pair. An ID absent from the
/// caller's tenant produces a typed not-found error for the ID-only selector.
/// Storage and transport failures are typed errors.
#[async_trait]
pub trait ChannelPublicModuleReadPort: Send + Sync {
    async fn is_public_module_available(
        &self,
        context: PortContext,
        request: ReadChannelPublicModule,
    ) -> Result<bool, PortError>;
}

/// Embedded equivalent of the public module read in the caller's PostgreSQL
/// transaction. The caller must choose repeatable read when correlating this
/// decision with other owner facts. The provider never finishes the transaction.
#[cfg(feature = "embedded-read")]
#[async_trait]
pub trait ChannelPublicModuleTransactionReadPort: Send + Sync {
    async fn is_public_module_available_in(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        context: PortContext,
        request: ReadChannelPublicModule,
    ) -> Result<bool, PortError>;

    /// Resolve the current public slug by stable ID at or above a committed
    /// Channel revision. Only a proven disablement or retained deletion returns
    /// None; an absent or behind owner snapshot must be retried.
    async fn current_public_module_slug_in(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _context: PortContext,
        _channel_id: Uuid,
        _module_slug: &str,
        _minimum_revision: u64,
    ) -> Result<Option<String>, PortError> {
        Err(PortError::unavailable(
            "channel.public_module_revision_unavailable",
            "Revision-aware Channel admission is not configured",
        ))
    }
}

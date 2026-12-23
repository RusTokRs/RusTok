use async_trait::async_trait;
use rustok_api::{ChannelContext, PortContext, PortError};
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

#[derive(Clone, Copy, Debug)]
pub struct StorefrontModuleRequestChannel<'a> {
    pub tenant_id: Uuid,
    pub id: Option<Uuid>,
    pub slug: Option<&'a str>,
}

/// Intersects the tenant's effective module set with the resolved Channel's
/// bindings in one read snapshot. A binding can only remove candidates.
/// Denials match canonical module identities even if a candidate uses different
/// casing or surrounding whitespace; retained entries keep their original order.
/// A request without Channel selectors or context keeps its tenant-wide set;
/// partial, conflicting, foreign or inactive Channel contexts fail closed.
#[async_trait]
pub trait ChannelStorefrontModuleAdmissionPort: Send + Sync {
    async fn admit_storefront_modules(
        &self,
        context: PortContext,
        request: StorefrontModuleRequestChannel<'_>,
        selected: Option<&ChannelContext>,
        enabled: Vec<String>,
    ) -> Result<Vec<String>, PortError>;
}

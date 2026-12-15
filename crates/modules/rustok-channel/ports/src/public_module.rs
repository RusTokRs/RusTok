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

#[derive(Clone, Copy, Debug)]
pub struct StorefrontModuleRequestChannel<'a> {
    pub tenant_id: Uuid,
    pub id: Option<Uuid>,
    pub slug: Option<&'a str>,
}

/// Intersects the tenant's effective module set with the resolved Channel's
/// bindings in one read snapshot. A binding can only remove candidates.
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

use async_trait::async_trait;
use rustok_api::{ChannelContext, PortActorKind, PortContext, PortError, RequestContext};
use uuid::Uuid;

pub const CHANNEL_ACTIVE_SELECTION_CLAIM: &str = "channel:active_selection:read";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelSelection {
    Id(Uuid),
    Slug(String),
    IdAndSlug { id: Uuid, slug: String },
}

pub fn normalize_channel_selection_slug(raw: &str) -> Result<String, PortError> {
    let slug = raw.trim().to_ascii_lowercase();
    if slug.is_empty() || slug.contains('\0') || slug.chars().count() > 100 {
        return Err(PortError::validation(
            "channel.slug_invalid",
            "Channel selection requires a valid channel slug",
        ));
    }
    Ok(slug)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveChannelSelection {
    pub tenant_id: Uuid,
    pub id: Uuid,
    pub slug: String,
}

/// Resolve an explicit active channel in the given tenant. A pair must agree
/// after Channel slug normalization. A missing, inactive or foreign identity
/// is not found; it must never be reinterpreted as an unscoped request.
/// Requires a trusted service grant and a nonzero deadline up to 30 seconds.
#[async_trait]
pub trait ActiveChannelSelectionPort: Send + Sync {
    async fn resolve_active_selection(
        &self,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<ActiveChannelSelection, PortError>;
}

/// Exact active frontend identity in the caller's existing PostgreSQL snapshot.
/// Callers correlate with their domain data under repeatable read; no module
/// policy is requested or returned and the provider never finishes the transaction.
#[cfg(feature = "embedded-read")]
#[async_trait]
pub trait ChannelActiveIdentityTransactionReadPort: Send + Sync {
    async fn is_active_identity_in(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<bool, PortError>;

    /// Only a proved inactive channel or retained deletion yields None. An
    /// absent or behind revision is unavailable and must be retried.
    async fn current_active_channel_slug_in(
        &self,
        _transaction: &sea_orm::DatabaseTransaction,
        _context: PortContext,
        _channel_id: Uuid,
        _minimum_revision: u64,
    ) -> Result<Option<String>, PortError> {
        Err(PortError::unavailable(
            "channel.active_identity_revision_unavailable",
            "Revision-aware Channel identity is not configured",
        ))
    }
}

/// Resolve a public identity and independently verify the provider response.
/// Callers must bound the future by their own deadline. Missing/inactive
/// identities retain the provider's typed NotFound; no replacement is allowed.
pub async fn resolve_verified_active_selection(
    provider: &dyn ActiveChannelSelectionPort,
    context: PortContext,
    tenant_id: Uuid,
    selector: ChannelSelection,
) -> Result<ActiveChannelSelection, PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
    {
        return Err(PortError::forbidden(
            "channel.selection_forbidden",
            "Channel identity read is denied",
        ));
    }
    if context.deadline_ms.unwrap_or_default() > 30_000 {
        return Err(PortError::validation(
            "channel.selection_deadline_invalid",
            "Channel identity deadline exceeds 30 seconds",
        ));
    }
    let invalid = || {
        PortError::validation(
            "channel.selection_identity_invalid",
            "Invalid Channel identity",
        )
    };
    if tenant_id.is_nil() || context.tenant_id.parse::<Uuid>().ok() != Some(tenant_id) {
        return Err(invalid());
    }
    let (id, slug) = match &selector {
        ChannelSelection::Id(id) => (Some(*id), None),
        ChannelSelection::Slug(slug) => (None, Some(slug)),
        ChannelSelection::IdAndSlug { id, slug } => (Some(*id), Some(slug)),
    };
    if id.is_some_and(|id| id.is_nil())
        || slug.is_some_and(|slug| {
            !normalize_channel_selection_slug(slug).is_ok_and(|canonical| canonical == *slug)
        })
    {
        return Err(invalid());
    }
    let identity = provider
        .resolve_active_selection(context, selector.clone())
        .await?;
    if identity.tenant_id != tenant_id
        || identity.id.is_nil()
        || id.is_some_and(|id| id != identity.id)
        || slug.is_some_and(|slug| slug != &identity.slug)
        || !normalize_channel_selection_slug(&identity.slug)
            .is_ok_and(|canonical| canonical == identity.slug)
    {
        return Err(PortError::invariant_violation(
            "channel.selection_projection_invalid",
            "Channel owner returned a different or invalid identity",
        ));
    }
    Ok(identity)
}

/// Validate the host-resolved frontend connection. Channel is an identity
/// boundary only: module availability is never supplied to or returned by it.
/// An entirely unscoped request does not require a Channel provider.
pub async fn admit_frontend_channel(
    provider: Option<&dyn ActiveChannelSelectionPort>,
    context: PortContext,
    request: &RequestContext,
    selected: Option<&ChannelContext>,
) -> Result<(), PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
    {
        return Err(PortError::forbidden(
            "channel.frontend_forbidden",
            "Frontend Channel identity read is denied",
        ));
    }
    if context.deadline_ms.unwrap_or_default() > 30_000 {
        return Err(PortError::validation(
            "channel.frontend_invalid",
            "Frontend Channel identity deadline exceeds 30 seconds",
        ));
    }
    let mismatch = || {
        PortError::validation(
            "channel.frontend_mismatch",
            "Frontend Channel identity does not match the admitted request",
        )
    };
    let tenant_id = context.tenant_id.parse::<Uuid>().map_err(|_| mismatch())?;
    if tenant_id.is_nil() || tenant_id != request.tenant_id {
        return Err(mismatch());
    }
    let (id, slug) = match (
        request.channel_id,
        request.channel_slug.as_deref(),
        selected,
    ) {
        (None, None, None) => return Ok(()),
        (Some(id), Some(slug), Some(selected))
            if !id.is_nil()
                && selected.tenant_id == tenant_id
                && selected.id == id
                && selected.slug == slug
                && selected.is_active
                && selected.status == "active"
                && normalize_channel_selection_slug(slug)
                    .is_ok_and(|canonical| canonical == slug) =>
        {
            (id, slug)
        }
        _ => return Err(mismatch()),
    };
    let provider = provider.ok_or_else(|| {
        PortError::unavailable(
            "channel.frontend_provider_unavailable",
            "Frontend Channel identity is unavailable",
        )
    })?;
    let resolved = provider
        .resolve_active_selection(
            context,
            ChannelSelection::IdAndSlug {
                id,
                slug: slug.to_owned(),
            },
        )
        .await?;
    if resolved.tenant_id != tenant_id || resolved.id != id || resolved.slug != slug {
        return Err(PortError::invariant_violation(
            "channel.frontend_projection_invalid",
            "Channel owner returned a different frontend identity",
        ));
    }
    Ok(())
}

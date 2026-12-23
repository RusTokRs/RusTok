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

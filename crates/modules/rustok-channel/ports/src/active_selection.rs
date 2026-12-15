use async_trait::async_trait;
use rustok_api::{PortContext, PortError};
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

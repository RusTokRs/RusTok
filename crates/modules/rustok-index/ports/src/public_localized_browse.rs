use std::sync::Arc;

use async_trait::async_trait;
use thiserror::Error;
use uuid::Uuid;

use crate::{DomainError, LocaleKey, SchemaRef};

pub const MAX_QUERY_CURSOR_BYTES: usize = 64 * 1024;
const MAX_CURSOR_PAGE_SIZE: u32 = 500;

pub fn validate_cursor_window(first: u32, after: Option<&str>) -> Result<(), DomainError> {
    if first == 0 {
        Err(DomainError::EmptyPage)
    } else if first > MAX_CURSOR_PAGE_SIZE {
        Err(DomainError::PageTooLarge)
    } else if after.is_some_and(|cursor| cursor.len() > MAX_QUERY_CURSOR_BYTES) {
        Err(DomainError::CursorTooLarge)
    } else {
        Ok(())
    }
}

pub struct PublicLocalizedBrowseRequest {
    pub tenant_id: Uuid,
    pub schema: SchemaRef,
    pub locale: LocaleKey,
    pub first: u32,
    pub after: Option<String>,
}

pub struct PublicLocalizedTitle {
    pub id: Uuid,
    pub title: String,
}

#[derive(Default)]
pub struct PublicLocalizedBrowsePage {
    pub items: Vec<PublicLocalizedTitle>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Error)]
pub enum PublicLocalizedBrowseError {
    #[error(transparent)]
    InvalidPage(#[from] DomainError),
    #[error("Invalid continuation cursor")]
    InvalidCursor,
    #[error("Localized Index browse unavailable")]
    Unavailable,
}

/// Embedded host capability for a registered public localized projection.
/// The caller must pass the trusted tenant and exact locale after admitting
/// the public Channel. Index applies the selected owner freshness and
/// tenant-discovery predicate before paging. This is not a remote endpoint.
#[async_trait]
pub trait PublicLocalizedBrowsePort: Send + Sync {
    async fn browse(
        &self,
        request: PublicLocalizedBrowseRequest,
    ) -> Result<PublicLocalizedBrowsePage, PublicLocalizedBrowseError>;
}

pub type SharedPublicLocalizedBrowsePort = Arc<dyn PublicLocalizedBrowsePort>;

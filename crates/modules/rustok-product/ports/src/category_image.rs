//! Trusted host-selected Product category presentation operations.
//! Context is populated from authenticated transport facts, not browser inputs.

use async_trait::async_trait;
use rustok_api::{Permission, PortError};
use uuid::Uuid;

/// Only trusted host transports may construct this context. Product rechecks
/// tenant/actor identity, direct-user grant facts, effective permissions and
/// selected owner availability before any category or Media operation.
#[derive(Clone, Debug)]
pub struct CategoryImageAdminContext {
    pub tenant_id: Uuid,
    pub authenticated_tenant_id: Uuid,
    pub actor_id: Uuid,
    pub grant_type: String,
    pub client_id: Option<Uuid>,
    pub session_id: Uuid,
    pub permissions: Vec<Permission>,
    pub locale: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryImageSnapshot {
    pub category_id: Uuid,
    pub image_media_id: Option<Uuid>,
    pub revision: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct CategoryImageWrite {
    pub image_media_id: Option<Uuid>,
    pub expected_revision: i64,
}

pub fn category_image_unavailable() -> PortError {
    PortError::unavailable(
        "product.category_image_unavailable",
        "Category image management is unavailable",
    )
}

pub fn parse_category_image_revision(value: &str) -> Result<i64, PortError> {
    if value.bytes().all(|byte| byte.is_ascii_digit())
        && let Ok(revision) = value.parse::<i64>()
    {
        return Ok(revision);
    }
    Err(PortError::validation(
        "product.category_image_revision_invalid",
        "A valid presentation revision is required",
    ))
}

/// Selected Product category-image use case. The implementation owns admission,
/// exact Taxonomy CAS, and the selected Media authority. Revision is full-width;
/// browser adapters transmit it as a string, not a JavaScript number.
#[async_trait]
pub trait ProductCategoryImageAdminPort: Send + Sync {
    async fn read_category_image(
        &self,
        context: CategoryImageAdminContext,
        category_id: Uuid,
    ) -> Result<CategoryImageSnapshot, PortError>;

    async fn write_category_image(
        &self,
        context: CategoryImageAdminContext,
        category_id: Uuid,
        mutation: CategoryImageWrite,
    ) -> Result<CategoryImageSnapshot, PortError>;
}

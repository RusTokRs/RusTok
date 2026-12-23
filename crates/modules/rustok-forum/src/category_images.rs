//! Public category presentation uses Taxonomy's assigned Media identities.
//! Consumers must pass only category rows admitted by the Forum audience owner.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use rustok_api::{
    Action, AuthContext, HostRuntimeContext, PortActor, PortActorKind, PortContext, Resource,
};
use rustok_core::{PermissionScope, SecurityContext, events::TransactionalEventBus};
use rustok_media_ports::{MediaPublicImageAsset, MediaPublicImageProvider};
use uuid::Uuid;

use crate::{CategoryTreeNode, ForumError, ForumResult, ForumTaxonomyPort};
use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForumCategoryVisualSnapshot {
    pub category_id: Uuid,
    pub image_media_id: Option<Uuid>,
    pub cover_media_id: Option<Uuid>,
    pub revision: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct ForumCategoryVisualWrite {
    pub image_media_id: Option<Uuid>,
    pub cover_media_id: Option<Uuid>,
    pub expected_revision: i64,
}

/// A verified host caller and selected Media/Events capabilities. No client
/// can provide a provider, delivery URL, tenant or actor through the command.
pub struct ForumCategoryVisualScope {
    pub tenant_id: Uuid,
    pub security: SecurityContext,
    pub media: Option<MediaPublicImageProvider>,
    pub context: PortContext,
    pub events: Option<TransactionalEventBus>,
}

impl ForumCategoryVisualScope {
    pub async fn confirms_media(&self, tenant_id: Uuid, media_id: Uuid) -> bool {
        if tenant_id != self.tenant_id || media_id.is_nil() {
            return false;
        }
        let Some(provider) = self.media.as_ref() else {
            return false;
        };
        provider
            .port()
            .get_public_image_asset(self.context.clone(), media_id, None)
            .await
            .ok()
            .and_then(|asset| category_image_url(tenant_id, media_id, &asset))
            .is_some()
    }
}

pub struct ForumCategoryVisualService {
    db: DatabaseConnection,
    taxonomy: Arc<dyn ForumTaxonomyPort>,
}

impl ForumCategoryVisualService {
    pub fn new(db: DatabaseConnection, taxonomy: Arc<dyn ForumTaxonomyPort>) -> Self {
        Self { db, taxonomy }
    }

    async fn admit(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        auth: &AuthContext,
        action: Action,
    ) -> ForumResult<SecurityContext> {
        if tenant_id.is_nil()
            || auth.tenant_id != tenant_id
            || !auth.is_human_user_principal()
            || auth.user_id.is_nil()
            || category_id.is_nil()
        {
            return Err(ForumError::forbidden("Invalid category presentation scope"));
        }
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        if security.get_scope(Resource::ForumCategories, Action::Read) != PermissionScope::All
            || security.get_scope(Resource::Taxonomy, Action::Read) != PermissionScope::All
            || security.get_scope(Resource::ForumCategories, action) != PermissionScope::All
            || security.get_scope(Resource::Taxonomy, action) != PermissionScope::All
        {
            return Err(ForumError::forbidden(
                "Category presentation permission denied",
            ));
        }
        crate::entities::forum_category::Entity::find_by_id(category_id)
            .filter(crate::entities::forum_category::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
            .ok_or(ForumError::CategoryNotFound(category_id))?;
        Ok(security)
    }

    pub async fn read(
        &self,
        tenant_id: Uuid,
        category_id: Uuid,
        auth: &AuthContext,
    ) -> ForumResult<ForumCategoryVisualSnapshot> {
        let security = self
            .admit(tenant_id, category_id, auth, Action::Read)
            .await?;
        self.taxonomy
            .read_category_visuals(tenant_id, category_id, security)
            .await
    }

    pub async fn write(
        &self,
        scope: ForumCategoryVisualScope,
        category_id: Uuid,
        auth: &AuthContext,
        input: ForumCategoryVisualWrite,
    ) -> ForumResult<ForumCategoryVisualSnapshot> {
        let security = self
            .admit(scope.tenant_id, category_id, auth, Action::Update)
            .await?;
        if scope.security.user_id != security.user_id
            || Uuid::parse_str(&scope.context.tenant_id).ok() != Some(scope.tenant_id)
            || scope.context.actor.kind != PortActorKind::User
            || Uuid::parse_str(&scope.context.actor.id).ok() != Some(auth.user_id)
            || input.expected_revision < 0
            || input.image_media_id.is_some_and(|id| id.is_nil())
            || input.cover_media_id.is_some_and(|id| id.is_nil())
        {
            return Err(ForumError::Validation(
                "Invalid category image selection".into(),
            ));
        }
        // Use the freshly admitted permission snapshot rather than the caller's
        // copy. Taxonomy rechecks the exact module category and revision.
        let scope = ForumCategoryVisualScope { security, ..scope };
        self.taxonomy
            .write_category_visuals(scope, category_id, input)
            .await
    }
}

#[derive(Debug, Default)]
pub struct ForumCategoryImages {
    pub image_url: Option<String>,
    pub cover_url: Option<String>,
}

pub async fn resolve_tree_images_from_host(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    nodes: &[CategoryTreeNode],
) -> HashMap<Uuid, ForumCategoryImages> {
    resolve_tree_images(
        host.shared_get::<MediaPublicImageProvider>(),
        tenant_id,
        locale,
        channel,
        nodes,
    )
    .await
}

pub(crate) async fn resolve_tree_images(
    provider: Option<MediaPublicImageProvider>,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    nodes: &[CategoryTreeNode],
) -> HashMap<Uuid, ForumCategoryImages> {
    let mut assignments = Vec::new();
    let mut pending = nodes.iter().rev().collect::<Vec<_>>();
    while let Some(node) = pending.pop() {
        assignments.push((node.id, node.image_media_id, node.cover_media_id));
        pending.extend(node.children.iter().rev());
    }
    resolve_category_images(provider, tenant_id, locale, channel, assignments).await
}

/// Resolve each distinct asset only once per admitted category page. A slow
/// or unavailable Media provider must not prevent navigation through the tree.
pub(crate) async fn resolve_category_images(
    provider: Option<MediaPublicImageProvider>,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    assignments: Vec<(Uuid, Option<Uuid>, Option<Uuid>)>,
) -> HashMap<Uuid, ForumCategoryImages> {
    let Some(provider) = provider else {
        return HashMap::new();
    };
    let port = provider.port();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut urls: HashMap<Uuid, Option<String>> = HashMap::new();
    let mut result = HashMap::new();

    for (category_id, image_id, cover_id) in assignments {
        let mut images = ForumCategoryImages::default();
        for (id, slot) in [
            (image_id, &mut images.image_url),
            (cover_id, &mut images.cover_url),
        ] {
            let Some(id) = id.filter(|id| !id.is_nil()) else {
                continue;
            };
            if let Some(url) = urls.get(&id) {
                *slot = url.clone();
                continue;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                continue;
            };
            if remaining.as_millis() == 0 {
                continue;
            }
            let mut context = PortContext::new(
                tenant_id.to_string(),
                PortActor::service("forum-category-presentation"),
                locale,
                format!("forum-category-image-{}", Uuid::new_v4()),
            )
            .with_deadline(remaining);
            if let Some(channel) = channel {
                context = context.with_channel(channel.to_string());
            }
            let url = match port.get_public_image_asset(context, id, None).await {
                Ok(asset) => category_image_url(tenant_id, id, &asset),
                Err(error) => {
                    tracing::debug!(error_code = %error.code, "Forum category image unavailable");
                    None
                }
            };
            urls.insert(id, url.clone());
            *slot = url;
        }
        if images.image_url.is_some() || images.cover_url.is_some() {
            result.insert(category_id, images);
        }
    }
    result
}

fn category_image_url(
    tenant_id: Uuid,
    media_id: Uuid,
    image: &MediaPublicImageAsset,
) -> Option<String> {
    if image.asset.tenant_id != tenant_id
        || image.asset.id != media_id
        || !is_image_mime(&image.asset.mime_type)
    {
        return None;
    }
    let descriptor = image.descriptor.as_ref()?;
    if !descriptor.mime_type.as_deref().is_some_and(is_image_mime) {
        return None;
    }
    descriptor.normalized_public_url().map(str::to_owned)
}

fn is_image_mime(mime: &str) -> bool {
    mime.split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .starts_with("image/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_media_ports::{MediaImageDescriptor, MediaItem};

    #[test]
    fn forum_category_image_requires_matching_public_media() {
        let tenant = Uuid::new_v4();
        let media = Uuid::new_v4();
        let mut image = MediaPublicImageAsset {
            asset: MediaItem {
                id: media,
                tenant_id: tenant,
                owner_module: "taxonomy".into(),
                uploaded_by: None,
                filename: "category.png".into(),
                original_name: "category.png".into(),
                mime_type: "image/png".into(),
                size: 1,
                storage_path: "private/category.png".into(),
                storage_driver: "local".into(),
                public_url: String::new(),
                width: None,
                height: None,
                metadata: serde_json::json!({}),
                created_at: chrono::Utc::now(),
            },
            descriptor: MediaImageDescriptor::from_parts(
                "/api/media/public/category.png",
                None,
                None,
                None,
                Some("image/png".into()),
            ),
        };
        assert_eq!(
            category_image_url(tenant, media, &image).as_deref(),
            Some("/api/media/public/category.png")
        );
        assert!(category_image_url(Uuid::new_v4(), media, &image).is_none());
        assert!(category_image_url(tenant, Uuid::new_v4(), &image).is_none());
        image.descriptor.as_mut().unwrap().url = "private/category.png".into();
        assert!(category_image_url(tenant, media, &image).is_none());
        image.descriptor = None;
        assert!(category_image_url(tenant, media, &image).is_none());
    }
}

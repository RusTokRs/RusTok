//! Resolve optional topic thumbnails strictly after audience admission.
use std::collections::HashMap;

use rustok_api::HostRuntimeContext;
use rustok_media_ports::MediaPublicImageProvider;
use sea_orm::{ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use crate::category_images::resolve_category_images;
use crate::entities::forum_attachment_relation::{Column, Entity};

/// Only use the admitted listing's topic identifiers and effective locales.
/// Media unavailability must not turn an otherwise readable feed into an error.
pub async fn resolve_topic_covers_from_host(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    topics: Vec<(Uuid, String)>,
) -> HashMap<Uuid, String> {
    resolve_topic_covers(
        &host.db_clone(),
        host.shared_get::<MediaPublicImageProvider>(),
        tenant_id,
        locale,
        channel,
        topics,
    )
    .await
}

pub(crate) async fn resolve_topic_covers(
    db: &DatabaseConnection,
    provider: Option<MediaPublicImageProvider>,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    topics: Vec<(Uuid, String)>,
) -> HashMap<Uuid, String> {
    if provider.is_none() || topics.is_empty() {
        return HashMap::new();
    }
    let mut admitted = Condition::any();
    for (topic_id, effective_locale) in topics {
        admitted = admitted.add(
            Condition::all()
                .add(Column::TargetId.eq(topic_id))
                .add(Column::Locale.eq(effective_locale)),
        );
    }
    let rows = match Entity::find()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::TargetKind.eq("topic"))
        .filter(Column::IsTopicCover.eq(true))
        .filter(Column::Usage.eq("attachment"))
        .filter(admitted)
        .all(db)
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "Forum topic cover lookup unavailable");
            return HashMap::new();
        }
    };

    resolve_category_images(
        provider,
        tenant_id,
        locale,
        channel,
        rows.into_iter()
            .map(|row| (row.target_id, None, Some(row.media_id)))
            .collect(),
    )
    .await
    .into_iter()
    .filter_map(|(topic_id, images)| images.cover_url.map(|url| (topic_id, url)))
    .collect()
}

/// Resolve the exact Media ID from a committed, authorized cover receipt.
/// Unlike a second relation lookup this cannot display a concurrent replacement.
pub async fn resolve_topic_cover_image_from_host(
    host: &HostRuntimeContext,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    media_id: Option<Uuid>,
) -> Option<String> {
    resolve_topic_cover_image(
        host.shared_get::<MediaPublicImageProvider>(),
        tenant_id,
        locale,
        channel,
        media_id,
    )
    .await
}

pub(crate) async fn resolve_topic_cover_image(
    provider: Option<MediaPublicImageProvider>,
    tenant_id: Uuid,
    locale: &str,
    channel: Option<&str>,
    media_id: Option<Uuid>,
) -> Option<String> {
    let media_id = media_id?;
    resolve_category_images(
        provider,
        tenant_id,
        locale,
        channel,
        vec![(media_id, None, Some(media_id))],
    )
    .await
    .remove(&media_id)
    .and_then(|images| images.cover_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{PortContext, PortError};
    use rustok_media_ports::{
        MediaImageDescriptor, MediaItem, MediaPublicImageAsset, MediaPublicImageReadPort,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct CoverImages {
        tenant_id: Uuid,
        requested_id: Uuid,
        returned_id: Uuid,
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl MediaPublicImageReadPort for CoverImages {
        async fn get_public_image_asset(
            &self,
            context: PortContext,
            media_id: Uuid,
            _alt: Option<String>,
        ) -> Result<MediaPublicImageAsset, PortError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(context.tenant_id, self.tenant_id.to_string());
            assert_eq!(context.locale, "ru");
            assert_eq!(context.channel.as_deref(), Some("storefront"));
            assert_eq!(media_id, self.requested_id);
            Ok(MediaPublicImageAsset {
                asset: MediaItem {
                    id: self.returned_id,
                    tenant_id: self.tenant_id,
                    owner_module: "forum".into(),
                    uploaded_by: None,
                    filename: "cover.png".into(),
                    original_name: "cover.png".into(),
                    mime_type: "image/png".into(),
                    size: 1,
                    storage_path: "private/cover.png".into(),
                    storage_driver: "local".into(),
                    public_url: String::new(),
                    width: None,
                    height: None,
                    metadata: serde_json::json!({}),
                    created_at: chrono::Utc::now(),
                },
                descriptor: MediaImageDescriptor::from_parts(
                    "/api/media/public/cover.png",
                    None,
                    None,
                    None,
                    Some("image/png".into()),
                ),
            })
        }
    }

    #[tokio::test]
    async fn topic_cover_receipt_resolves_only_the_committed_media_id() {
        let tenant = Uuid::new_v4();
        let media = Uuid::new_v4();
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = |returned_id| {
            MediaPublicImageProvider::new(Arc::new(CoverImages {
                tenant_id: tenant,
                requested_id: media,
                returned_id,
                calls: calls.clone(),
            }))
        };

        let url = resolve_topic_cover_image(
            Some(provider(media)),
            tenant,
            "ru",
            Some("storefront"),
            Some(media),
        )
        .await;
        assert_eq!(url.as_deref(), Some("/api/media/public/cover.png"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let mismatched = resolve_topic_cover_image(
            Some(provider(Uuid::new_v4())),
            tenant,
            "ru",
            Some("storefront"),
            Some(media),
        )
        .await;
        assert!(mismatched.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let cleared = resolve_topic_cover_image(
            Some(provider(media)),
            tenant,
            "ru",
            Some("storefront"),
            None,
        )
        .await;
        assert!(cleared.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

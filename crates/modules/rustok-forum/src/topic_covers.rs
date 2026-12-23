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

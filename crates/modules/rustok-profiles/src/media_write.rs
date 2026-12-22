use crate::ProfileTaxonomyRuntime;
use chrono::Utc;
use rustok_api::Patch;
use rustok_core::events::TransactionalEventBus;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, Set,
    TransactionTrait,
};
use uuid::Uuid;

use crate::{
    ProfileError, ProfileMutationContext, ProfileRecord, ProfileResult, ProfileService, entities,
    profile_updated_event::publish_profile_updated_in_tx,
};

pub(crate) async fn update_profile_media_with_event(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    taxonomy: Option<&ProfileTaxonomyRuntime>,
    context: ProfileMutationContext<'_>,
    avatar_media_id: Patch<Uuid>,
    banner_media_id: Patch<Uuid>,
) -> ProfileResult<ProfileRecord> {
    if avatar_media_id.is_keep() && banner_media_id.is_keep() {
        return Err(ProfileError::Validation(
            "at least one profile media field must be supplied".to_string(),
        ));
    }
    let ProfileMutationContext {
        tenant_id,
        actor_id,
        user_id,
        tenant_default_locale,
    } = context;
    let txn = db.begin().await?;
    let profile = entities::profile::Entity::find_by_id(user_id)
        .filter(entities::profile::Column::TenantId.eq(tenant_id))
        .one(&txn)
        .await?
        .ok_or(ProfileError::ProfileNotFound(user_id))?;

    let mut active: entities::profile::ActiveModel = profile.into();
    // An omitted field stays Unchanged, so a concurrent write to the other
    // slot is never overwritten by a stale read of the profile.
    match avatar_media_id {
        Patch::Keep => {}
        Patch::Set(id) => active.avatar_media_id = Set(Some(id)),
        Patch::Clear => active.avatar_media_id = Set(None),
    }
    match banner_media_id {
        Patch::Keep => {}
        Patch::Set(id) => active.banner_media_id = Set(Some(id)),
        Patch::Clear => active.banner_media_id = Set(None),
    }
    active.updated_at = Set(Utc::now().into());
    let profile = active.update(&txn).await?;

    if let Err(error) =
        publish_profile_updated_in_tx(event_bus, &txn, tenant_id, actor_id, &profile).await
    {
        tracing::error!(
            tenant_id = %tenant_id,
            user_id = %profile.user_id,
            "Profile media event publication failed; rolling back owner write"
        );
        txn.rollback().await?;
        return Err(error);
    }
    txn.commit().await?;

    ProfileService::new(db.clone())
        .with_taxonomy_runtime(taxonomy.cloned())
        .get_profile(tenant_id, user_id, None, tenant_default_locale)
        .await
}

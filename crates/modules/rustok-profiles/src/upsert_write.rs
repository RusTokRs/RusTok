use crate::ProfileTaxonomyRuntime;
use rustok_api::StorageScope;
use rustok_core::events::TransactionalEventBus;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use crate::{
    ProfileBackfillRequest, ProfileBackfillResult, ProfileError, ProfileMutationContext,
    ProfileRecord, ProfileResult, ProfileStore, UpsertProfileInput,
    profile_updated_event::{
        publish_profile_updated_in_tx, publish_profile_updated_with_actor_in_tx,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExistingProfilePolicy {
    Update,
    Skip,
}

struct ProfileWriteOutcome {
    profile: ProfileRecord,
    created: bool,
}

struct ProfileWriteRequest<'a> {
    scope: StorageScope,
    actor_id: Option<Uuid>,
    user_id: Uuid,
    input: UpsertProfileInput,
    default_locale: Option<&'a str>,
    existing_policy: ExistingProfilePolicy,
}

pub(crate) async fn upsert_profile_with_event(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    taxonomy: Option<&ProfileTaxonomyRuntime>,
    context: ProfileMutationContext<'_>,
    input: UpsertProfileInput,
) -> ProfileResult<ProfileRecord> {
    let ProfileMutationContext {
        scope,
        actor_id,
        user_id,
        default_locale,
    } = context;
    let outcome = write_profile_with_event(
        db,
        event_bus,
        taxonomy,
        ProfileWriteRequest {
            scope,
            actor_id: Some(actor_id),
            user_id,
            input,
            default_locale,
            existing_policy: ExistingProfilePolicy::Update,
        },
    )
    .await?;
    Ok(outcome.profile)
}

pub(crate) async fn backfill_profile_with_event(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    taxonomy: Option<&ProfileTaxonomyRuntime>,
    request: ProfileBackfillRequest<'_>,
) -> ProfileResult<ProfileBackfillResult> {
    let ProfileBackfillRequest {
        scope,
        user_id,
        email,
        display_name,
        preferred_locale,
        visibility,
        default_locale,
    } = request;
    let service = crate::services::ProfileStore::new(db, taxonomy, scope);
    match service
        .get_profile(user_id, preferred_locale, default_locale)
        .await
    {
        Ok(profile) => {
            return Ok(ProfileBackfillResult {
                profile,
                created: false,
            });
        }
        Err(ProfileError::ProfileNotFound(_)) => {}
        Err(error) => return Err(error),
    }

    let input = service
        .plan_backfill_profile(user_id, email, display_name, preferred_locale, visibility)
        .await?;
    let outcome = write_profile_with_event(
        db,
        event_bus,
        taxonomy,
        ProfileWriteRequest {
            scope,
            actor_id: None,
            user_id,
            input,
            default_locale,
            existing_policy: ExistingProfilePolicy::Skip,
        },
    )
    .await?;

    Ok(ProfileBackfillResult {
        profile: outcome.profile,
        created: outcome.created,
    })
}

async fn write_profile_with_event(
    db: &DatabaseConnection,
    event_bus: &TransactionalEventBus,
    taxonomy: Option<&ProfileTaxonomyRuntime>,
    request: ProfileWriteRequest<'_>,
) -> ProfileResult<ProfileWriteOutcome> {
    let ProfileWriteRequest {
        scope,
        actor_id,
        user_id,
        input,
        default_locale,
        existing_policy,
    } = request;
    let store = ProfileStore::new(db, taxonomy, scope);
    let Some((txn, profile, created)) = store
        .prepare_profile(user_id, input, default_locale, existing_policy)
        .await?
    else {
        let profile = store.get_profile(user_id, None, default_locale).await?;
        return Ok(ProfileWriteOutcome {
            profile,
            created: false,
        });
    };

    let publish_result = match actor_id {
        Some(actor_id) => {
            publish_profile_updated_in_tx(event_bus, &txn, scope, actor_id, &profile).await
        }
        None => {
            publish_profile_updated_with_actor_in_tx(event_bus, &txn, scope, None, &profile).await
        }
    };
    if let Err(error) = publish_result {
        tracing::error!(
            scope = ?scope,
            user_id = %profile.user_id,
            "Profile upsert event publication failed; rolling back owner write"
        );
        txn.rollback().await?;
        return Err(error);
    }
    txn.commit().await?;

    let profile = store.get_profile(user_id, None, default_locale).await?;
    Ok(ProfileWriteOutcome { profile, created })
}

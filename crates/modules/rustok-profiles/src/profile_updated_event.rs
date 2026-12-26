use rustok_api::StorageScope;
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use sea_orm::DatabaseTransaction;
use uuid::Uuid;

use crate::{ProfileError, ProfileOperation, ProfileOperationTimer, ProfileResult, entities};

pub(crate) async fn publish_profile_updated_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    scope: StorageScope,
    actor_id: Uuid,
    profile: &entities::profile::Model,
) -> ProfileResult<()> {
    publish_profile_updated_with_actor_in_tx(event_bus, txn, scope, Some(actor_id), profile).await
}

pub(crate) async fn publish_profile_updated_with_actor_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    scope: StorageScope,
    actor_id: Option<Uuid>,
    profile: &entities::profile::Model,
) -> ProfileResult<()> {
    let timer = ProfileOperationTimer::start(
        ProfileOperation::PublishUpdatedEvent,
        scope,
        profile.user_id,
    );
    let result = event_bus
        .publish_bound_in_tx(txn, scope, actor_id, profile_updated(profile))
        .await;

    match result {
        Ok(()) => {
            timer.finish_success();
            Ok(())
        }
        Err(error) => {
            timer.finish_failure(ProfileError::EventPublishUnavailable.code(), true);
            tracing::error!(
                scope = ?scope,
                user_id = %profile.user_id,
                error = %error,
                "Profile update event publication failed"
            );
            Err(ProfileError::EventPublishUnavailable)
        }
    }
}

pub(crate) fn profile_updated(profile: &entities::profile::Model) -> DomainEvent {
    DomainEvent::ProfileUpdated {
        user_id: profile.user_id,
        handle: profile.handle.clone(),
        locale: profile.preferred_locale.clone(),
    }
}

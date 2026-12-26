use crate::mutations::ProfileWrite;
use chrono::Utc;
use rustok_api::StorageScope;
use sea_orm::{DatabaseTransaction, Set};
use uuid::Uuid;

use crate::{ProfileResult, ProfileStatus, entities};

/// Hides a tenant-scoped profile inside the caller-owned account-deactivation transaction.
///
/// The caller must persist its durable account-deletion invalidation event before committing the
/// same transaction. A missing profile is a valid terminal state and still requires that event so
/// downstream projections can remove any stale embedded author presentation.
pub async fn redact_profile_for_account_deactivation_in_tx(
    transaction: &DatabaseTransaction,
    scope: StorageScope,
    user_id: Uuid,
) -> ProfileResult<bool> {
    if ProfileWrite::lock_on(transaction, scope, user_id)
        .await?
        .is_none()
    {
        return Ok(false);
    }
    // Preserve the existing write fence even for an already hidden profile.
    let persisted = ProfileWrite::update_on(
        transaction,
        scope,
        user_id,
        entities::profile::ActiveModel {
            status: Set(ProfileStatus::Hidden),
            updated_at: Set(Utc::now().into()),
            ..Default::default()
        },
    )
    .await?;
    if persisted.status != ProfileStatus::Hidden {
        return Err(crate::ProfileError::Database(sea_orm::DbErr::Custom(
            "account deactivation did not persist profile redaction".into(),
        )));
    }
    Ok(true)
}

use chrono::Utc;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseTransaction, EntityTrait, QueryFilter,
    QuerySelect,
};

use crate::error::Error;
use crate::models::users;
use crate::services::{auth_email_change, oauth_token_service};

use super::types::{AuthLifecycleError, BulkSessionRevocation};

/// The checked account transition must be the state actually retained by the
/// transaction, including database-owned recovery revision changes. Read
/// again after all owner writes and outbox publication; UPDATE RETURNING can
/// precede SQLite AFTER triggers. Do not compare unrelated profile metadata.
pub(crate) async fn verify_recovery_user_settlement(
    tx: &DatabaseTransaction,
    expected: &users::Model,
) -> Result<users::Model, AuthLifecycleError> {
    let stored = users::Entity::find_by_id(expected.id)
        .filter(users::Column::TenantId.eq(expected.tenant_id))
        .one(tx)
        .await?;
    let stored = stored
        .filter(|user| {
            user.matches_recovery_identity(
                expected.tenant_id,
                expected.id,
                &expected.email,
                expected.recovery_revision,
            ) && user.status == expected.status
                && user.password_hash == expected.password_hash
                && user.password_changed_at == expected.password_changed_at
                && user.email_verified_at == expected.email_verified_at
                && user.failed_login_count == expected.failed_login_count
                && user.locked_until == expected.locked_until
        })
        .ok_or_else(|| {
            AuthLifecycleError::Internal(Error::Message(
                "Account recovery settlement did not retain the expected authority".into(),
            ))
        })?;
    Ok(stored)
}

/// Build the password successor from the locked predecessor. Both reset and
/// authenticated password change must retain exactly one recovery revision.
pub(crate) fn expected_password_replacement(
    tx: &DatabaseTransaction,
    mut user: users::Model,
    new_hash: String,
    now: chrono::DateTime<Utc>,
) -> Result<users::Model, AuthLifecycleError> {
    user.password_hash = new_hash;
    user.password_changed_at = Some(recovery_persisted_timestamp(tx, now)?);
    user.recovery_revision = user
        .recovery_revision
        .checked_add(1)
        .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))?;
    user.failed_login_count = 0;
    user.locked_until = None;
    Ok(user)
}

/// Acknowledge a security transition only if its session, OAuth and mailbox
/// cleanup still holds after the owner transaction's final writes.
pub(crate) async fn verify_recovery_credential_retirement(
    tx: &DatabaseTransaction,
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    sessions: &BulkSessionRevocation,
) -> Result<(), AuthLifecycleError> {
    sessions.verify(tx).await?;
    oauth_token_service::verify_user_delegated_revocation_settlement(tx, tenant_id, user_id)
        .await?;
    auth_email_change::verify_email_change_cleanup_settlement(tx, tenant_id, user_id).await?;
    Ok(())
}

/// The existing target/role fences must already be held. This read-only
/// postcondition checks physical membership, never a fallback projection.
pub(crate) async fn verify_exact_role_settlement(
    tx: &DatabaseTransaction,
    tenant_id: uuid::Uuid,
    user_id: uuid::Uuid,
    role_slug: &str,
    expected_role_id: Option<uuid::Uuid>,
) -> Result<(), AuthLifecycleError> {
    use crate::models::_entities::{roles, user_roles};

    let memberships = user_roles::Entity::find()
        .filter(user_roles::Column::UserId.eq(user_id))
        .limit(2)
        .all(tx)
        .await?;
    if memberships.len() != 1
        || expected_role_id.is_some_and(|role_id| memberships[0].role_id != role_id)
        || roles::Entity::find_by_id(memberships[0].role_id)
            .filter(roles::Column::TenantId.eq(tenant_id))
            .filter(roles::Column::Slug.eq(role_slug))
            .one(tx)
            .await?
            .is_none()
    {
        return Err(AuthLifecycleError::Internal(Error::Message(
            "Account role settlement did not retain the exact target membership".into(),
        )));
    }
    Ok(())
}

/// Normalize only newly written timestamps to the database's precision.
/// Previously read values retain exact equality.
pub(crate) fn recovery_persisted_timestamp(
    tx: &DatabaseTransaction,
    now: chrono::DateTime<Utc>,
) -> Result<chrono::DateTime<chrono::FixedOffset>, AuthLifecycleError> {
    match tx.get_database_backend() {
        DatabaseBackend::Postgres => {
            chrono::DateTime::<Utc>::from_timestamp_micros(now.timestamp_micros())
                .map(|at| at.fixed_offset())
                .ok_or(AuthLifecycleError::Internal(Error::InternalServerError))
        }
        DatabaseBackend::Sqlite => Ok(now.fixed_offset()),
        _ => Err(AuthLifecycleError::Internal(Error::InternalServerError)),
    }
}

/// An outer COMMIT is a settlement boundary, not a retryable statement.
/// A failed acknowledgement may mean the server committed but the client
/// did not receive confirmation. Do not expose a driver conflict here or
/// claim rollback, and never re-execute the mutation inside this helper.
pub(crate) async fn commit_auth_transaction(
    tx: DatabaseTransaction,
    operation: &'static str,
) -> Result<(), Error> {
    tx.commit()
        .await
        .map_err(|error| unconfirmed_auth_commit(operation, error))
}

pub(super) fn unconfirmed_auth_commit(operation: &'static str, _error: sea_orm::DbErr) -> Error {
    // Driver details may contain credential or identity values. The static
    // operation label is sufficient to locate the uncertain boundary.
    tracing::error!(
        operation,
        error_code = "auth_commit_unconfirmed",
        "Auth transaction commit was not confirmed"
    );
    Error::Message("Auth transaction commit was not confirmed".into())
}

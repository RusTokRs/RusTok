use chrono::{Duration, Utc};
use rustok_auth::{AuthRefreshRetryKey, CredentialAuthority, lock_active_auth_tenant};
use rustok_events::DomainEvent;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Set, Statement,
    TransactionTrait, sea_query::Expr,
};
use std::sync::atomic::Ordering;
use tracing::instrument;

use crate::auth::{
    AuthConfig, MAX_PASSWORD_LENGTH_BYTES, generate_refresh_token, hash_password_async,
    hash_refresh_token, normalize_display_name, normalize_email, password_hash_needs_rehash,
    validate_password_policy, verify_password_async,
};
use crate::error::Error;
use crate::models::{
    _entities::{session_refresh_history, tenants},
    sessions, users,
};
use crate::services::event_bus::transactional_event_bus_from_context;
use crate::services::rbac_service::RbacService;
use crate::services::server_runtime_context::ServerRuntimeContext;

use super::AuthLifecycleService;
use super::metrics::{
    AUTH_CHANGE_PASSWORD_SESSIONS_REVOKED_TOTAL, AUTH_FLOW_INCONSISTENCY_TOTAL,
    AUTH_LOGIN_INACTIVE_USER_ATTEMPT_TOTAL, AUTH_PASSWORD_RESET_SESSIONS_REVOKED_TOTAL,
    LOGIN_LOCKOUT_MINUTES, MAX_FAILED_LOGIN_ATTEMPTS, MAX_SESSION_LIST_LIMIT,
    REFRESH_REUSE_GRACE_SECONDS,
};
use super::recovery::{
    commit_auth_transaction, expected_password_replacement, recovery_persisted_timestamp,
    verify_exact_role_settlement, verify_recovery_credential_retirement,
    verify_recovery_user_settlement,
};
use super::types::{
    AuthLifecycleError, AuthTokens, BulkSessionRevocation, PreparedNewUser, PreparedSessionTokens,
    ProvingSessionUse,
};

impl AuthLifecycleService {
    #[instrument(skip(ctx, password, email, name))]
    pub async fn create_user_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        Self::create_user_runtime_inner(
            ctx,
            tenant_id,
            email,
            password,
            name,
            role,
            status,
            min_password_length,
            false,
        )
        .await
    }

    /// Create an operator-provisioned bootstrap identity. Unlike public
    /// registration/invitation, this path is trusted to assert mailbox
    /// ownership because the credential is supplied by the deployment
    /// operator, and it uses the live AuthConfig password policy.
    pub async fn create_bootstrap_user_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        Self::create_user_runtime_inner(
            ctx,
            tenant_id,
            email,
            password,
            name,
            role,
            status,
            min_password_length,
            true,
        )
        .await
    }

    async fn create_user_runtime_inner(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
        mark_email_verified: bool,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        let mut prepared =
            Self::prepare_new_user(email, password, name, min_password_length).await?;
        if mark_email_verified {
            rustok_auth::application_clock::admit_now(ctx.db())
                .await
                .map_err(AuthLifecycleError::from)?;
        }

        let tx = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }
        if mark_email_verified {
            let verified_at = rustok_auth::application_clock::verified_now(&tx)
                .await
                .map_err(AuthLifecycleError::from)?;
            prepared.email_verified_at = Some(verified_at.fixed_offset());
        }

        let expected_status = status.clone().unwrap_or(rustok_core::UserStatus::Active);
        let role_slug = role.to_string();
        let user =
            Self::create_user_in_tx(&tx, tenant_id, prepared.clone(), role.clone(), status).await?;
        Self::publish_user_event_in_tx(
            ctx,
            &tx,
            tenant_id,
            user.id,
            DomainEvent::UserAccountRegistered { user_id: user.id },
        )
        .await?;
        // Observe the final account and role after the transactional event write.
        let user = prepared
            .verify_creation_settlement(&tx, tenant_id, user.id, &expected_status, &role_slug)
            .await?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "create_user_runtime")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(user)
    }

    #[instrument(skip(db, password, email, name))]
    pub(crate) async fn create_user_db(
        db: &DatabaseConnection,
        tenant_id: uuid::Uuid,
        email: &str,
        password: &str,
        name: Option<String>,
        role: rustok_core::UserRole,
        status: Option<rustok_core::UserStatus>,
        min_password_length: usize,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        let prepared = Self::prepare_new_user(email, password, name, min_password_length).await?;
        let expected_status = status.clone().unwrap_or(rustok_core::UserStatus::Active);
        let role_slug = role.to_string();
        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }

        let user =
            Self::create_user_in_tx(&tx, tenant_id, prepared.clone(), role.clone(), status).await?;
        let user = prepared
            .verify_creation_settlement(&tx, tenant_id, user.id, &expected_status, &role_slug)
            .await?;

        crate::services::auth_lifecycle::commit_auth_transaction(tx, "create_user_db")
            .await
            .map_err(AuthLifecycleError::from)?;

        Ok(user)
    }

    /// Validate new credentials and finish Argon2 before opening the owner transaction.
    pub(crate) async fn prepare_new_user(
        email: &str,
        password: &str,
        name: Option<String>,
        min_password_length: usize,
    ) -> std::result::Result<PreparedNewUser, AuthLifecycleError> {
        let email = normalize_email(email).map_err(AuthLifecycleError::from)?;
        let name = normalize_display_name(name.as_deref()).map_err(AuthLifecycleError::from)?;
        validate_password_policy(password, min_password_length)
            .map_err(AuthLifecycleError::from)?;
        let password_hash = hash_password_async(password.to_owned())
            .await
            .map_err(AuthLifecycleError::from)?;

        Ok(PreparedNewUser {
            email,
            name,
            password_hash,
            email_verified_at: None,
        })
    }

    /// Create an account directly with a previously authorized, locked custom
    /// role. The caller owns the transaction and must roll it back on error.
    /// Never materialize or assign an unrelated built-in role as a baseline.
    pub(crate) async fn create_user_with_custom_role_in_tx(
        tx: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        prepared: PreparedNewUser,
        role_slug: &str,
        status: Option<rustok_core::UserStatus>,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        if role_slug.parse::<rustok_core::UserRole>().is_ok() {
            return Err(AuthLifecycleError::Internal(Error::InternalServerError));
        }
        let user = Self::insert_new_user_in_tx(tx, tenant_id, prepared, status).await?;
        rustok_rbac::replace_persisted_user_role_by_slug_on(tx, tenant_id, user.id, role_slug)
            .await
            .map_err(|error| match error {
                rustok_rbac::RbacRolePersistenceError::Database(error)
                | rustok_rbac::RbacRolePersistenceError::Assignment(
                    rustok_rbac::RbacRoleAssignmentError::Statement(error),
                ) => AuthLifecycleError::Internal(Error::Database(error)),
                other => {
                    tracing::error!(error = %other, "New account custom role assignment failed");
                    AuthLifecycleError::Internal(Error::InternalServerError)
                }
            })?;
        Ok(user)
    }

    /// Shared validated account insertion. Only role-assigning creation
    /// methods expose this operation to other lifecycle paths.
    pub(super) async fn insert_new_user_in_tx<C>(
        db: &C,
        tenant_id: uuid::Uuid,
        prepared: PreparedNewUser,
        status: Option<rustok_core::UserStatus>,
    ) -> std::result::Result<users::Model, AuthLifecycleError>
    where
        C: ConnectionTrait,
    {
        if users::Entity::find()
            .filter(users::Column::TenantId.eq(tenant_id))
            .filter(users::Column::Email.eq(prepared.email.as_str()))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
            .is_some()
        {
            return Err(AuthLifecycleError::EmailAlreadyExists);
        }

        let mut user = users::ActiveModel::new(tenant_id, &prepared.email, &prepared.password_hash);
        user.name = Set(prepared.name);
        user.email_verified_at = Set(prepared.email_verified_at);
        if let Some(status) = status {
            user.status = Set(status);
        }

        let user = match user.insert(db).await {
            Ok(user) => user,
            Err(err) => {
                // Do not re-SELECT here: on PostgreSQL the failed INSERT
                // aborts the transaction, so a follow-up query errors out
                // and the duplicate-email race degrades into a 500. The
                // unique (tenant_id, email) constraint is the authority.
                if matches!(
                    err.sql_err(),
                    Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                ) {
                    return Err(AuthLifecycleError::EmailAlreadyExists);
                }

                return Err(AuthLifecycleError::from(err));
            }
        };

        Ok(user)
    }

    /// Deactivate a tenant user without erasing records referenced by audits,
    /// orders, sessions, or permissions. Session revocation is coordinated by
    /// the administrative mutation in the same transaction.
    pub(crate) async fn deactivate_user_in_tx(
        db: &DatabaseTransaction,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
    ) -> std::result::Result<(), AuthLifecycleError> {
        let user = users::Entity::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::UserNotFound)?;

        if user.status != rustok_core::UserStatus::Inactive {
            let previous_revision = user.recovery_revision;
            let mut active: users::ActiveModel = user.into();
            active.status = Set(rustok_core::UserStatus::Inactive);
            active.update(db).await.map_err(AuthLifecycleError::from)?;
            // Read after the statement, including SQLite AFTER triggers.
            let persisted = users::Entity::find_by_id(user_id)
                .filter(users::Column::TenantId.eq(tenant_id))
                .one(db)
                .await?
                .ok_or(AuthLifecycleError::UserNotFound)?;
            if persisted.status != rustok_core::UserStatus::Inactive
                || persisted.recovery_revision <= previous_revision
            {
                return Err(AuthLifecycleError::Internal(Error::Message(
                    "account deactivation did not persist its authority transition".into(),
                )));
            }
        }
        // Inactive is not a receipt for profile, credential or Outbox cleanup.
        Ok(())
    }

    pub(super) async fn update_profile_db(
        ctx: &ServerRuntimeContext,
        tenant_id: uuid::Uuid,
        user_id: uuid::Uuid,
        authority: CredentialAuthority,
        name: Option<String>,
    ) -> std::result::Result<users::Model, AuthLifecycleError> {
        let CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } = authority
        else {
            return Err(AuthLifecycleError::InvalidCredentials);
        };
        if session_id.is_nil() || recovery_revision < 0 {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let next_name = name
            .as_deref()
            .map(|value| normalize_display_name(Some(value)))
            .transpose()
            .map_err(AuthLifecycleError::from)?;

        rustok_auth::application_clock::admit_now(ctx.db()).await?;
        let tx = ctx.db().begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }
        let user = Self::find_user_for_update_in_tx(&tx, tenant_id, user_id)
            .await?
            .ok_or(AuthLifecycleError::UserNotFound)?;
        if !user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if user.recovery_revision != recovery_revision {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        let (session, _) = Self::lock_admitted_direct_session_in_tx(
            &tx,
            tenant_id,
            user_id,
            session_id,
            expires_at,
            ProvingSessionUse::ReadOnly,
        )
        .await?;

        // Omitted and unchanged names do not produce a profile update or event.
        // A blank supplied name still explicitly clears the stored value.
        let mut expected = user;
        if let Some(next_name) = next_name.filter(|next| expected.name != *next) {
            let mut active: users::ActiveModel = expected.clone().into();
            active.name = Set(next_name.clone());
            expected.name = next_name;
            active.update(&tx).await.map_err(AuthLifecycleError::from)?;
            Self::publish_user_event_in_tx(
                ctx,
                &tx,
                tenant_id,
                user_id,
                DomainEvent::UserUpdated { user_id },
            )
            .await?;
        }

        // RETURNING can precede AFTER triggers. Resolve the response from
        // the persisted candidate, not from the statement result.
        let updated = verify_recovery_user_settlement(&tx, &expected).await?;
        if updated.name != expected.name {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "Profile settlement did not retain the requested name".into(),
            )));
        }
        let stored_session = sessions::Entity::find_by_id(session_id)
            .filter(sessions::Column::TenantId.eq(tenant_id))
            .filter(sessions::Column::UserId.eq(user_id))
            .one(&tx)
            .await?;
        if stored_session.as_ref() != Some(&session) {
            return Err(AuthLifecycleError::Internal(Error::Message(
                "Profile settlement changed the proving session".into(),
            )));
        }

        // Include time spent persisting and verifying the profile and event
        // in the original credential's exclusive admission deadline.
        let final_now = rustok_auth::application_clock::verified_now(&tx).await?;
        Self::ensure_admitted_session_live_at(&session, expires_at, final_now)?;
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "update_profile_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(updated)
    }
}

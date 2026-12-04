use chrono::{DateTime, Duration, Utc};
use rustok_auth::{CredentialAuthority, lock_active_auth_tenant};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryFilter, QuerySelect, Set, Statement, TransactionTrait,
    sea_query::{Expr, LockBehavior, LockType},
};
use uuid::Uuid;

use crate::auth::{
    generate_refresh_token, hash_refresh_token, normalize_email, verify_password_async,
};
use crate::models::{
    _entities::tenants as tenant_rows,
    auth_email_change_requests::{self, Entity as AuthEmailChangeRequests},
    users::{self, Entity as Users},
};
use crate::services::email::{
    EMAIL_CHANGE_TOKEN_TTL_SECS, auth_email_delivery_enabled, email_service_from_ctx,
    spawn_email_change_confirmation_send, spawn_email_change_notification_send,
};
use crate::services::server_runtime_context::ServerRuntimeContext;

use super::auth_lifecycle::{AuthLifecycleError, AuthLifecycleService, ProvingSessionUse};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfirmedEmailChange {
    pub old_email: String,
    pub new_email: String,
}

impl AuthLifecycleService {
    /// Re-authenticate with the current password, then issue a short-lived,
    /// one-time opaque challenge to the requested mailbox.
    pub async fn request_email_change_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: Uuid,
        user_id: Uuid,
        authority: CredentialAuthority,
        current_password: &str,
        requested_email: &str,
        locale: &str,
    ) -> Result<(), AuthLifecycleError> {
        let (_, access_deadline, recovery_revision) = direct_email_change_authority(&authority)?;
        if rustok_auth::application_clock::admit_now(ctx.db()).await? >= access_deadline {
            return Err(AuthLifecycleError::SessionExpired);
        }
        let new_email = normalize_email(requested_email).map_err(AuthLifecycleError::from)?;

        let initial_user = Users::find_by_id(user_id)
            .filter(users::Column::TenantId.eq(tenant_id))
            .one(ctx.db())
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::InvalidCredentials)?;

        if !initial_user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if initial_user.recovery_revision != recovery_revision {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        if initial_user.email == new_email {
            return Err(AuthLifecycleError::Validation(
                "New email must differ from the current email".to_string(),
            ));
        }

        if !verify_password_async(
            current_password.to_string(),
            initial_user.password_hash.clone(),
        )
        .await
        .map_err(AuthLifecycleError::from)?
        {
            return Err(AuthLifecycleError::InvalidCredentials);
        }

        if !auth_email_delivery_enabled(ctx) {
            return Err(AuthLifecycleError::EmailDeliveryUnavailable);
        }
        let email_service = email_service_from_ctx(ctx, locale)
            .map_err(|_| AuthLifecycleError::EmailDeliveryUnavailable)?;

        let token = generate_refresh_token().map_err(AuthLifecycleError::from)?;
        let token_hash = hash_refresh_token(&token);

        let expires_at = Self::create_email_change_request_db(
            ctx.db(),
            tenant_id,
            user_id,
            authority,
            &initial_user,
            &new_email,
            &token_hash,
        )
        .await?;

        let _task = spawn_email_change_confirmation_send(
            ctx,
            email_service,
            new_email,
            token,
            expires_at,
            tenant_id,
            user_id,
        );
        Ok(())
    }

    /// Confirm the exact challenge while holding the user mutation fence.
    /// The old address, password-change timestamp and recovery revision bind
    /// the challenge to the identity state observed when it was requested.
    pub async fn confirm_email_change_runtime(
        ctx: &ServerRuntimeContext,
        tenant_id: Uuid,
        token: &str,
        authenticated: Option<(Uuid, CredentialAuthority)>,
        locale: &str,
    ) -> Result<String, AuthLifecycleError> {
        if !is_canonical_email_change_token(token) {
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }

        let token_hash = hash_refresh_token(token);
        let confirmed =
            Self::confirm_email_change_db(ctx, tenant_id, &token_hash, authenticated).await?;

        // The identity transition is already committed. Notification failure
        // must not roll it back or make a consumed token appear reusable.
        if auth_email_delivery_enabled(ctx) {
            match email_service_from_ctx(ctx, locale) {
                Ok(email_service) => {
                    let _task = spawn_email_change_notification_send(
                        ctx,
                        email_service,
                        confirmed.old_email,
                        confirmed.new_email.clone(),
                    );
                }
                Err(_) => {
                    tracing::warn!(
                        error_code = "auth_email_change_notification_unavailable",
                        "Could not prepare the previous-mailbox security notification"
                    );
                }
            }
        }

        Ok(confirmed.new_email)
    }

    async fn create_email_change_request_db(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        user_id: Uuid,
        authority: CredentialAuthority,
        observed_user: &users::Model,
        new_email: &str,
        token_hash: &str,
    ) -> Result<chrono::DateTime<Utc>, AuthLifecycleError> {
        let (session_id, access_deadline, recovery_revision) =
            direct_email_change_authority(&authority)?;
        if observed_user.recovery_revision != recovery_revision {
            return Err(AuthLifecycleError::InvalidCredentials);
        }
        // Password verification can outlive the original access credential.
        // Admit time again before starting independent reservation cleanup.
        if rustok_auth::application_clock::admit_now(db).await? >= access_deadline {
            return Err(AuthLifecycleError::SessionExpired);
        }
        // Reclaim only the requested mailbox, before locking the requester.
        // Never hold two user mutation fences in one issuance transaction.
        reclaim_stale_mailbox_reservation(db, tenant_id, user_id, new_email).await?;

        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::TenantInactive);
        }
        require_email_change_visibility(&tx).await?;
        let locked_user = Self::lock_user_for_mutation(&tx, tenant_id, user_id)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::InvalidCredentials)?;

        if !locked_user.is_active() {
            return Err(AuthLifecycleError::UserInactive);
        }
        if locked_user.email != observed_user.email
            || locked_user.password_hash != observed_user.password_hash
            || locked_user.password_changed_at != observed_user.password_changed_at
            || locked_user.recovery_revision != recovery_revision
        {
            return Err(AuthLifecycleError::InvalidCredentials);
        }

        let (session, _) = Self::lock_admitted_direct_session_in_tx(
            &tx,
            tenant_id,
            user_id,
            session_id,
            access_deadline,
            ProvingSessionUse::ReadOnly,
        )
        .await?;

        if locked_user.email == new_email {
            return Err(AuthLifecycleError::Validation(
                "New email must differ from the current email".to_string(),
            ));
        }

        let existing_user = Users::find()
            .filter(users::Column::TenantId.eq(tenant_id))
            .filter(users::Column::Email.eq(new_email))
            .one(&tx)
            .await
            .map_err(AuthLifecycleError::from)?;
        if existing_user.is_some_and(|user| user.id != user_id) {
            return Err(AuthLifecycleError::EmailAlreadyExists);
        }

        // Replace only this user's previous challenge. The retention worker
        // owns broad expiry cleanup; the unique tenant/email index still
        // serializes concurrent issuance for the same address.
        delete_user_email_change_requests_in_tx(&tx, tenant_id, user_id).await?;

        // Cleanup and uniqueness checks can wait on other transactions. Start
        // the challenge lifetime only after those waits, and recheck the
        // locked session before issuing a new credential.
        let now = rustok_auth::application_clock::verified_now(&tx).await?;
        Self::ensure_admitted_session_live_at(&session, access_deadline, now)?;
        let ttl_seconds = i64::try_from(EMAIL_CHANGE_TOKEN_TTL_SECS)
            .map_err(|_| AuthLifecycleError::Internal(crate::error::Error::InternalServerError))?;
        let expires_at = now
            .clone()
            .checked_add_signed(Duration::seconds(ttl_seconds))
            .ok_or(AuthLifecycleError::Internal(
                crate::error::Error::InternalServerError,
            ))?;
        let expected = auth_email_change_requests::Model {
            id: Uuid::new_v4(),
            tenant_id,
            user_id,
            current_email: locked_user.email.clone(),
            new_email: new_email.to_string(),
            password_changed_at: locked_user.password_changed_at,
            recovery_revision: Some(locked_user.recovery_revision),
            token_hash: token_hash.to_string(),
            expires_at: super::auth_lifecycle::recovery_persisted_timestamp(&tx, expires_at)?,
            created_at: super::auth_lifecycle::recovery_persisted_timestamp(&tx, now)?,
        };
        let request = auth_email_change_requests::ActiveModel {
            id: Set(expected.id),
            tenant_id: Set(expected.tenant_id),
            user_id: Set(expected.user_id),
            current_email: Set(expected.current_email.clone()),
            new_email: Set(expected.new_email.clone()),
            password_changed_at: Set(expected.password_changed_at),
            recovery_revision: Set(expected.recovery_revision),
            token_hash: Set(expected.token_hash.clone()),
            expires_at: Set(expected.expires_at),
            created_at: Set(expected.created_at),
        };

        request.insert(&tx).await.map_err(|error| {
            if matches!(
                error.sql_err(),
                Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
            ) {
                AuthLifecycleError::EmailAlreadyExists
            } else {
                AuthLifecycleError::from(error)
            }
        })?;

        // INSERT RETURNING can precede SQLite AFTER triggers. Do not send
        // a confirmation link or delete the previous challenge on success
        // unless the exact new proof survived the write.
        let stored = AuthEmailChangeRequests::find_by_id(expected.id)
            .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
            .filter(auth_email_change_requests::Column::UserId.eq(user_id))
            .one(&tx)
            .await?;
        if stored.as_ref() != Some(&expected) {
            return Err(AuthLifecycleError::Internal(crate::error::Error::Message(
                "Email change challenge did not persist its expected proof".into(),
            )));
        }
        super::auth_lifecycle::verify_recovery_user_settlement(&tx, &locked_user).await?;
        let expires_at = expected.expires_at.with_timezone(&Utc);
        // A competing mailbox claim may also delay the insert itself. Do
        // not commit a challenge that is already unusable or was issued by
        // a session that expired during the wait. Rollback preserves any
        // earlier pending request deleted in this transaction.
        let final_now = rustok_auth::application_clock::verified_now(&tx).await?;
        Self::ensure_admitted_session_live_at(&session, access_deadline, final_now)?;
        if final_now >= expires_at {
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }
        crate::services::auth_lifecycle::commit_auth_transaction(
            tx,
            "create_email_change_request_db",
        )
        .await
        .map_err(AuthLifecycleError::from)?;
        Ok(expires_at)
    }

    async fn confirm_email_change_db(
        ctx: &ServerRuntimeContext,
        tenant_id: Uuid,
        token_hash: &str,
        authenticated: Option<(Uuid, CredentialAuthority)>,
    ) -> Result<ConfirmedEmailChange, AuthLifecycleError> {
        let db = ctx.db();
        let observed_at = rustok_auth::application_clock::admit_now(db).await?;
        let authenticated = authenticated
            .map(|(user_id, authority)| {
                direct_email_change_authority(&authority).map(|(session_id, deadline, revision)| {
                    (user_id, session_id, deadline, revision)
                })
            })
            .transpose()?;
        if authenticated
            .as_ref()
            .is_some_and(|(_, _, deadline, _)| observed_at >= *deadline)
        {
            return Err(AuthLifecycleError::SessionExpired);
        }

        // Read only the owner identity before opening the transaction.
        // Both issuance and confirmation lock the tenant, user, optional
        // proving session and then the challenge. Late credential locks are NOWAIT.
        let observed_request = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
            .filter(auth_email_change_requests::Column::TokenHash.eq(token_hash))
            .filter(auth_email_change_requests::Column::CreatedAt.lte(observed_at))
            .filter(auth_email_change_requests::Column::ExpiresAt.gt(observed_at))
            .one(db)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::InvalidEmailChangeToken)?;

        if authenticated
            .as_ref()
            .is_some_and(|(user_id, _, _, _)| *user_id != observed_request.user_id)
        {
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }

        let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
        if !lock_active_auth_tenant(&tx, tenant_id).await? {
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }
        require_email_change_visibility(&tx).await?;
        let user = Self::lock_user_for_mutation(&tx, tenant_id, observed_request.user_id)
            .await
            .map_err(AuthLifecycleError::from)?
            .ok_or(AuthLifecycleError::InvalidEmailChangeToken)?;

        let proving_session = if let Some((_, session_id, deadline, revision)) = authenticated {
            if user.recovery_revision != revision || !user.is_active() {
                return Err(AuthLifecycleError::InvalidCredentials);
            }
            let (session, _) = Self::lock_admitted_direct_session_in_tx(
                &tx,
                tenant_id,
                user.id,
                session_id,
                deadline,
                ProvingSessionUse::RevokeSessions,
            )
            .await?;
            Some((session, deadline))
        } else {
            None
        };

        // Re-evaluate expiry after acquiring the user and proving-session fences. A
        // request that waited behind another mutation must not be accepted
        // using the timestamp captured before that lock wait.
        let confirmation_now = rustok_auth::application_clock::verified_now(&tx).await?;
        let request = lock_email_change_request(
            &tx,
            tenant_id,
            observed_request.id,
            observed_request.user_id,
            token_hash,
            confirmation_now,
        )
        .await?
        .ok_or(AuthLifecycleError::InvalidEmailChangeToken)?;

        if !email_change_request_matches_user(&request, &user) {
            delete_email_change_request(&tx, request.id, token_hash).await?;
            ensure_optional_email_change_proof(
                &proving_session,
                rustok_auth::application_clock::verified_now(&tx).await?,
            )?;
            crate::services::auth_lifecycle::commit_auth_transaction(tx, "confirm_email_change_db")
                .await
                .map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }

        // Expiry is checked again after all row-lock waits and session
        // validation. The unique tenant/email index decides mailbox ownership
        // at the actual write, not at a racy availability preflight.
        let transition_at = rustok_auth::application_clock::verified_now(&tx).await?;
        ensure_optional_email_change_proof(&proving_session, transition_at)?;
        if request.created_at.with_timezone(&Utc) > transition_at {
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }
        if request.expires_at.with_timezone(&Utc) <= transition_at {
            delete_email_change_request(&tx, request.id, token_hash).await?;
            ensure_optional_email_change_proof(
                &proving_session,
                rustok_auth::application_clock::verified_now(&tx).await?,
            )?;
            crate::services::auth_lifecycle::commit_auth_transaction(tx, "confirm_email_change_db")
                .await
                .map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }

        let old_email = user.email.clone();
        let new_email = request.new_email.clone();
        let mut active: users::ActiveModel = user.clone().into();
        active.email = Set(new_email.clone());
        let updated_at: chrono::DateTime<chrono::FixedOffset> = transition_at.clone().into();
        active.email_verified_at = Set(Some(updated_at.clone()));
        active.updated_at = Set(updated_at);
        // PostgreSQL aborts the current transaction on a constraint error.
        // Isolate the mailbox write in a savepoint so a competing claim can
        // consume this exact challenge without committing any identity change.
        // Only email (the mutable part of the tenant/email unique key) changes
        // among the user's unique columns.
        let mailbox_tx = tx.begin().await.map_err(AuthLifecycleError::from)?;
        match active.update(&mailbox_tx).await {
            Ok(_) => mailbox_tx
                .commit()
                .await
                .map_err(AuthLifecycleError::from)?,
            Err(error) => {
                mailbox_tx
                    .rollback()
                    .await
                    .map_err(AuthLifecycleError::from)?;
                if !matches!(
                    error.sql_err(),
                    Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                ) {
                    return Err(AuthLifecycleError::from(error));
                }
                // The unique-index wait may have outlived either credential.
                // Do not let an expired proving session consume the challenge.
                let conflict_now = rustok_auth::application_clock::verified_now(&tx).await?;
                ensure_optional_email_change_proof(&proving_session, conflict_now)?;
                if request.created_at.with_timezone(&Utc) > conflict_now {
                    return Err(AuthLifecycleError::InvalidEmailChangeToken);
                }
                delete_email_change_request(&tx, request.id, token_hash).await?;
                let final_now = rustok_auth::application_clock::verified_now(&tx).await?;
                ensure_optional_email_change_proof(&proving_session, final_now)?;
                crate::services::auth_lifecycle::commit_auth_transaction(
                    tx,
                    "confirm_email_change_db",
                )
                .await
                .map_err(AuthLifecycleError::from)?;
                return Err(if request.expires_at.with_timezone(&Utc) <= final_now {
                    AuthLifecycleError::InvalidEmailChangeToken
                } else {
                    AuthLifecycleError::EmailAlreadyExists
                });
            }
        }

        // Keep only the session that proved the current user identity. A
        // token-only confirmation revokes every session. Delegated OAuth
        // grants are always revoked because their subject email changed.
        let revoked_sessions = Self::revoke_user_sessions_db_with_connection(
            &tx,
            tenant_id,
            user.id,
            proving_session.as_ref().map(|(session, _)| session.id),
            transition_at,
        )
        .await?;
        let _revoked_oauth_tokens =
            crate::services::oauth_token_service::revoke_user_delegated_tokens_in_tx(
                &tx,
                tenant_id,
                user.id,
                transition_at,
            )
            .await
            .map_err(AuthLifecycleError::from)?;

        delete_email_change_request(&tx, request.id, token_hash).await?;
        Self::publish_user_event_in_tx(
            ctx,
            &tx,
            tenant_id,
            user.id,
            rustok_events::DomainEvent::UserUpdated { user_id: user.id },
        )
        .await?;

        let mut expected = user;
        expected.email = new_email.clone();
        expected.email_verified_at = Some(super::auth_lifecycle::recovery_persisted_timestamp(
            &tx,
            transition_at,
        )?);
        expected.recovery_revision =
            expected
                .recovery_revision
                .checked_add(1)
                .ok_or(AuthLifecycleError::Internal(
                    crate::error::Error::InternalServerError,
                ))?;
        super::auth_lifecycle::verify_recovery_user_settlement(&tx, &expected).await?;
        ensure_email_change_consumed(&tx, token_hash).await?;
        if let Some((session, _)) = proving_session.as_ref() {
            revoked_sessions.ensure_preserved(session)?;
        }
        super::auth_lifecycle::verify_recovery_credential_retirement(
            &tx,
            tenant_id,
            expected.id,
            &revoked_sessions,
        )
        .await?;

        // The mailbox uniqueness check, revocations and outbox writes may
        // block. Roll back every side effect if admission expired meanwhile.
        let final_now = rustok_auth::application_clock::verified_now(&tx).await?;
        if request.created_at.with_timezone(&Utc) > final_now
            || request.expires_at.with_timezone(&Utc) <= final_now
        {
            tx.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(AuthLifecycleError::InvalidEmailChangeToken);
        }
        // The email write advances recovery_revision itself; the pre-write
        // locked proof remains the admission witness, just as for password change.
        if let Err(error) = ensure_optional_email_change_proof(&proving_session, final_now) {
            tx.rollback().await.map_err(AuthLifecycleError::from)?;
            return Err(error);
        }
        crate::services::auth_lifecycle::commit_auth_transaction(tx, "confirm_email_change_db")
            .await
            .map_err(AuthLifecycleError::from)?;
        Ok(ConfirmedEmailChange {
            old_email,
            new_email,
        })
    }
}

fn direct_email_change_authority(
    authority: &CredentialAuthority,
) -> Result<(Uuid, DateTime<Utc>, i64), AuthLifecycleError> {
    match authority {
        CredentialAuthority::DirectSession {
            session_id,
            expires_at,
            recovery_revision,
        } if !session_id.is_nil() && *recovery_revision >= 0 => {
            Ok((*session_id, *expires_at, *recovery_revision))
        }
        _ => Err(AuthLifecycleError::InvalidCredentials),
    }
}

fn ensure_optional_email_change_proof(
    proof: &Option<(crate::models::sessions::Model, DateTime<Utc>)>,
    now: DateTime<Utc>,
) -> Result<(), AuthLifecycleError> {
    if let Some((session, deadline)) = proof {
        AuthLifecycleService::ensure_admitted_session_live_at(session, *deadline, now)?;
    }
    Ok(())
}

/// Read the exact still-pending challenge and its owner in one statement.
/// Delivery is best-effort: confirmation remains the locked authority.
pub(super) async fn pending_email_change_window(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    user_id: Uuid,
    recipient: &str,
    token_hash: &str,
) -> Result<Option<(chrono::DateTime<Utc>, chrono::DateTime<Utc>)>, sea_orm::DbErr> {
    let record = AuthEmailChangeRequests::find()
        .inner_join(tenant_rows::Entity)
        .filter(tenant_rows::Column::IsActive.eq(true))
        .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
        .filter(auth_email_change_requests::Column::UserId.eq(user_id))
        .filter(auth_email_change_requests::Column::NewEmail.eq(recipient))
        .filter(auth_email_change_requests::Column::TokenHash.eq(token_hash))
        .find_also_related(Users)
        .one(db)
        .await?;
    Ok(record.and_then(|(request, owner)| {
        owner
            .filter(|user| email_change_request_matches_user(&request, user))
            .map(|_| {
                (
                    request.created_at.with_timezone(&Utc),
                    request.expires_at.with_timezone(&Utc),
                )
            })
    }))
}

/// The same account-state predicate governs confirmation, reclamation and dispatch.
fn email_change_request_matches_user(
    request: &auth_email_change_requests::Model,
    user: &users::Model,
) -> bool {
    request.tenant_id == user.tenant_id
        && request.user_id == user.id
        && user.is_active()
        && user.email == request.current_email
        && user.password_changed_at == request.password_changed_at
        && request.recovery_revision == Some(user.recovery_revision)
}

/// Release an expired or irreversibly invalid challenge for the exact target
/// address. Lock the observed owner first, then re-read the exact challenge;
/// a replacement issued during the preflight must never be deleted.
/// This commits independently of the subsequent request, which still checks
/// the requester's password snapshot, session and mailbox uniqueness.
async fn reclaim_stale_mailbox_reservation(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    requester_id: Uuid,
    new_email: &str,
) -> Result<(), AuthLifecycleError> {
    let observed = AuthEmailChangeRequests::find()
        .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
        .filter(auth_email_change_requests::Column::NewEmail.eq(new_email))
        .one(db)
        .await
        .map_err(AuthLifecycleError::from)?;
    let Some(observed) = observed.filter(|request| request.user_id != requester_id) else {
        return Ok(());
    };

    let tx = db.begin().await.map_err(AuthLifecycleError::from)?;
    // A hidden owner must not be mistaken for an orphaned reservation.
    require_email_change_visibility(&tx).await?;
    let owner = AuthLifecycleService::lock_user_for_mutation(&tx, tenant_id, observed.user_id)
        .await
        .map_err(AuthLifecycleError::from)?;

    // All issuers and confirmers hold the owner fence before changing a
    // challenge. Retention can only delete it, not modify or replace it.
    reserve_email_change_writes(&tx).await?;
    let exact = AuthEmailChangeRequests::find_by_id(observed.id)
        .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
        .filter(auth_email_change_requests::Column::UserId.eq(observed.user_id))
        .filter(auth_email_change_requests::Column::NewEmail.eq(new_email))
        .filter(auth_email_change_requests::Column::TokenHash.eq(&observed.token_hash));
    let exact_request = if tx.get_database_backend() == DatabaseBackend::Postgres {
        exact
            .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
            .one(&tx)
            .await?
    } else {
        exact.one(&tx).await?
    };
    if let Some(request) = exact_request {
        let now = rustok_auth::application_clock::verified_now(&tx).await?;
        if request.expires_at.with_timezone(&Utc) <= now
            || !owner
                .as_ref()
                .is_some_and(|user| email_change_request_matches_user(&request, user))
        {
            // Retention may already have removed the same row. Zero affected
            // rows is harmless here, unlike one-shot credential consumption.
            AuthEmailChangeRequests::delete_many()
                .filter(auth_email_change_requests::Column::Id.eq(request.id))
                .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
                .filter(auth_email_change_requests::Column::UserId.eq(request.user_id))
                .filter(auth_email_change_requests::Column::NewEmail.eq(new_email))
                .filter(auth_email_change_requests::Column::TokenHash.eq(&request.token_hash))
                .exec(&tx)
                .await
                .map_err(AuthLifecycleError::from)?;
        }
    }
    crate::services::auth_lifecycle::commit_auth_transaction(
        tx,
        "reclaim_stale_mailbox_reservation",
    )
    .await
    .map_err(AuthLifecycleError::from)?;
    Ok(())
}

fn is_canonical_email_change_token(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

// The setting rejects policy-filtered reads/writes; it never bypasses RLS.
async fn require_email_change_visibility(tx: &DatabaseTransaction) -> Result<(), sea_orm::DbErr> {
    if tx.get_database_backend() == DatabaseBackend::Postgres {
        tx.execute_unprepared("SET LOCAL row_security = off")
            .await?;
    }
    Ok(())
}

async fn reserve_email_change_writes(tx: &DatabaseTransaction) -> Result<(), sea_orm::DbErr> {
    match tx.get_database_backend() {
        DatabaseBackend::Postgres => {
            require_email_change_visibility(tx).await?;
            tx.execute_unprepared(
                "LOCK TABLE auth_email_change_requests IN ROW EXCLUSIVE MODE NOWAIT",
            )
            .await?;
        }
        DatabaseBackend::Sqlite => {}
        _ => {
            return Err(sea_orm::DbErr::Custom(
                "unsupported email-change database".into(),
            ));
        }
    }
    Ok(())
}

/// Invalidate only the locked user's pending challenges. Retention and
/// other writers must not cause a late wait while owner fences are held.
pub(crate) async fn delete_user_email_change_requests_in_tx(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<u64, sea_orm::DbErr> {
    reserve_email_change_writes(tx).await?;
    if tx.get_database_backend() == DatabaseBackend::Postgres {
        tx.query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM auth_email_change_requests
             WHERE tenant_id = $1 AND user_id = $2 ORDER BY id FOR UPDATE NOWAIT",
            [tenant_id.into(), user_id.into()],
        ))
        .await?;
    }
    let removed = AuthEmailChangeRequests::delete_many()
        .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
        .filter(auth_email_change_requests::Column::UserId.eq(user_id))
        .exec(tx)
        .await?
        .rows_affected;
    verify_email_change_cleanup_settlement(tx, tenant_id, user_id).await?;
    Ok(removed)
}

pub(super) async fn verify_email_change_cleanup_settlement(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
) -> Result<(), sea_orm::DbErr> {
    if AuthEmailChangeRequests::find()
        .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
        .filter(auth_email_change_requests::Column::UserId.eq(user_id))
        .select_only()
        .column(auth_email_change_requests::Column::Id)
        .into_tuple::<Uuid>()
        .one(tx)
        .await?
        .is_some()
    {
        return Err(sea_orm::DbErr::Custom(
            "email change cleanup left an outstanding request".into(),
        ));
    }
    Ok(())
}

async fn lock_email_change_request(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    request_id: Uuid,
    user_id: Uuid,
    token_hash: &str,
    now: chrono::DateTime<Utc>,
) -> Result<Option<auth_email_change_requests::Model>, AuthLifecycleError> {
    let query = || {
        AuthEmailChangeRequests::find_by_id(request_id)
            .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
            .filter(auth_email_change_requests::Column::UserId.eq(user_id))
            .filter(auth_email_change_requests::Column::TokenHash.eq(token_hash))
            .filter(auth_email_change_requests::Column::CreatedAt.lte(now))
            .filter(auth_email_change_requests::Column::ExpiresAt.gt(now))
    };

    reserve_email_change_writes(tx).await?;
    match tx.get_database_backend() {
        DatabaseBackend::Postgres => query()
            .lock_with_behavior(LockType::Update, LockBehavior::Nowait)
            .one(tx)
            .await
            .map_err(AuthLifecycleError::from),
        DatabaseBackend::Sqlite => {
            let updated = AuthEmailChangeRequests::update_many()
                .col_expr(
                    auth_email_change_requests::Column::TokenHash,
                    Expr::col(auth_email_change_requests::Column::TokenHash),
                )
                .filter(auth_email_change_requests::Column::Id.eq(request_id))
                .filter(auth_email_change_requests::Column::TenantId.eq(tenant_id))
                .filter(auth_email_change_requests::Column::UserId.eq(user_id))
                .filter(auth_email_change_requests::Column::TokenHash.eq(token_hash))
                .filter(auth_email_change_requests::Column::CreatedAt.lte(now))
                .filter(auth_email_change_requests::Column::ExpiresAt.gt(now))
                .exec(tx)
                .await
                .map_err(AuthLifecycleError::from)?;
            if updated.rows_affected != 1 {
                return Ok(None);
            }
            query().one(tx).await.map_err(AuthLifecycleError::from)
        }
        _ => Err(AuthLifecycleError::Internal(
            crate::error::Error::InternalServerError,
        )),
    }
}

async fn delete_email_change_request(
    tx: &DatabaseTransaction,
    request_id: Uuid,
    token_hash: &str,
) -> Result<(), AuthLifecycleError> {
    let deleted = AuthEmailChangeRequests::delete_many()
        .filter(auth_email_change_requests::Column::Id.eq(request_id))
        .filter(auth_email_change_requests::Column::TokenHash.eq(token_hash))
        .exec(tx)
        .await
        .map_err(AuthLifecycleError::from)?;
    if deleted.rows_affected != 1 {
        return Err(AuthLifecycleError::InvalidEmailChangeToken);
    }
    ensure_email_change_consumed(tx, token_hash).await
}

async fn ensure_email_change_consumed(
    tx: &DatabaseTransaction,
    token_hash: &str,
) -> Result<(), AuthLifecycleError> {
    // The digest is globally unique; do not accept DELETE row count if an
    // AFTER trigger or later write resurrected that credential.
    if AuthEmailChangeRequests::find()
        .filter(auth_email_change_requests::Column::TokenHash.eq(token_hash))
        .select_only()
        .column(auth_email_change_requests::Column::Id)
        .into_tuple::<Uuid>()
        .one(tx)
        .await?
        .is_some()
    {
        return Err(AuthLifecycleError::Internal(crate::error::Error::Message(
            "Email change settlement retained a consumed challenge".into(),
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{sessions, tenants, users};
    use rustok_migrations::SqliteTestMigrator;
    use rustok_test_utils::db::setup_test_db_with_migrations;
    use sea_orm::{ActiveModelTrait, EntityTrait, Set};

    fn direct_authority(user: &users::Model, session_id: Uuid) -> CredentialAuthority {
        CredentialAuthority::DirectSession {
            session_id,
            expires_at: Utc::now() + Duration::minutes(10),
            recovery_revision: user.recovery_revision,
        }
    }

    async fn ensure_email_change_table(db: &DatabaseConnection) {
        use sea_orm::ConnectionTrait;

        db.execute_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "CREATE TABLE IF NOT EXISTS auth_email_change_requests (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                user_id TEXT NOT NULL,
                current_email TEXT NOT NULL,
                new_email TEXT NOT NULL,
                password_changed_at TEXT NULL,
                recovery_revision BIGINT NULL,
                token_hash TEXT NOT NULL UNIQUE,
                expires_at TEXT NOT NULL,
                created_at TEXT NOT NULL
            )"
            .to_string(),
        ))
        .await
        .expect("create auth email change requests table");
        db.execute_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_auth_email_change_requests_tenant_user
                ON auth_email_change_requests (tenant_id, user_id)"
                .to_string(),
        ))
        .await
        .expect("create email change user index");
        db.execute_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_auth_email_change_requests_tenant_email
                ON auth_email_change_requests (tenant_id, new_email)"
                .to_string(),
        ))
        .await
        .expect("create email change address index");
    }

    async fn insert_pending_request(
        db: &DatabaseConnection,
        tenant_id: Uuid,
        user: &users::Model,
        new_email: &str,
        token_hash: &str,
    ) {
        auth_email_change_requests::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            user_id: Set(user.id),
            current_email: Set(user.email.clone()),
            new_email: Set(new_email.to_string()),
            password_changed_at: Set(user.password_changed_at.clone()),
            recovery_revision: Set(Some(user.recovery_revision)),
            token_hash: Set(token_hash.to_string()),
            expires_at: Set((Utc::now() + Duration::minutes(30)).into()),
            created_at: Set(Utc::now().into()),
        }
        .insert(db)
        .await
        .expect("insert pending email change");
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_AUTH_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_email_change_invalidation_fences_exact_scope() {
        let db =
            sea_orm::Database::connect(std::env::var("RUSTOK_AUTH_TEST_DATABASE_URL").unwrap())
                .await
                .unwrap();
        assert_eq!(db.get_database_backend(), DatabaseBackend::Postgres);
        let schema = format!("email_change_fence_{}", Uuid::new_v4().simple());
        let tenant = Uuid::new_v4();
        let other_tenant = Uuid::new_v4();
        let user = Uuid::new_v4();
        let other_user = Uuid::new_v4();
        let target = Uuid::new_v4();
        let unrelated = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             CREATE TABLE {schema}.auth_email_change_requests (
                 id UUID PRIMARY KEY, tenant_id UUID NOT NULL, user_id UUID NOT NULL);
             INSERT INTO {schema}.auth_email_change_requests VALUES
                 ('{target}', '{tenant}', '{user}'),
                 ('{unrelated}', '{tenant}', '{other_user}'),
                 ('{foreign}', '{other_tenant}', '{user}')"
        ))
        .await
        .unwrap();
        for lock in [
            format!("LOCK TABLE {schema}.auth_email_change_requests IN SHARE MODE"),
            format!(
                "SELECT id FROM {schema}.auth_email_change_requests WHERE id = '{target}' FOR UPDATE"
            ),
        ] {
            let holder = db.begin().await.unwrap();
            holder.execute_unprepared(&lock).await.unwrap();
            let tx = db.begin().await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            let error = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                delete_user_email_change_requests_in_tx(&tx, tenant, user),
            )
            .await
            .expect("late challenge lock must not wait")
            .unwrap_err();
            assert_eq!(
                rustok_core::resilience::retry::PostgresTransactionConflict::classify(
                    DatabaseBackend::Postgres,
                    &error
                ),
                Some(rustok_core::resilience::retry::PostgresTransactionConflict::LockUnavailable)
            );
            tx.rollback().await.unwrap();
            holder.rollback().await.unwrap();
        }

        let holder = db.begin().await.unwrap();
        holder
            .execute_unprepared(&format!(
                "SELECT id FROM {schema}.auth_email_change_requests
             WHERE id IN ('{unrelated}', '{foreign}') FOR UPDATE"
            ))
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            delete_user_email_change_requests_in_tx(&tx, tenant, user)
                .await
                .unwrap(),
            1
        );
        tx.rollback().await.unwrap();

        let tx = db.begin().await.unwrap();
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            delete_user_email_change_requests_in_tx(&tx, tenant, user)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            delete_user_email_change_requests_in_tx(&tx, tenant, user)
                .await
                .unwrap(),
            0
        );
        tx.commit().await.unwrap();
        holder.rollback().await.unwrap();
        let row = db
            .query_one_raw(Statement::from_string(
                DatabaseBackend::Postgres,
                format!("SELECT COUNT(*) AS remaining FROM {schema}.auth_email_change_requests"),
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "remaining").unwrap(), 2);
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn stale_foreign_reservation_is_reclaimed_but_live_and_other_tenant_are_preserved() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "mailbox-reclaim")
            .insert(&db)
            .await
            .expect("tenant");
        let other_tenant = tenants::ActiveModel::new("Other", "mailbox-reclaim-other")
            .insert(&db)
            .await
            .expect("other tenant");
        let owner = users::ActiveModel::new(tenant.id, "owner@example.com", "hash")
            .insert(&db)
            .await
            .expect("owner");
        let requester = users::ActiveModel::new(tenant.id, "requester@example.com", "hash")
            .insert(&db)
            .await
            .expect("requester");
        let other = users::ActiveModel::new(other_tenant.id, "other@example.com", "hash")
            .insert(&db)
            .await
            .expect("other tenant owner");
        let session = sessions::ActiveModel::new(
            tenant.id,
            requester.id,
            "reclaim-session".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("session");
        let target = "target@example.com";
        let stale_hash = "a".repeat(64);
        let new_hash = "b".repeat(64);
        let other_hash = "c".repeat(64);
        let previous_hash = "d".repeat(64);
        insert_pending_request(&db, tenant.id, &owner, target, &stale_hash).await;
        insert_pending_request(&db, other_tenant.id, &other, target, &other_hash).await;
        insert_pending_request(
            &db,
            tenant.id,
            &requester,
            "previous@example.com",
            &previous_hash,
        )
        .await;

        // A live foreign reservation must win. Failed issuance also rolls
        // back deletion of the requester's existing challenge.
        assert!(matches!(
            AuthLifecycleService::create_email_change_request_db(
                &db,
                tenant.id,
                requester.id,
                direct_authority(&requester, session.id),
                &requester,
                target,
                &new_hash,
            )
            .await,
            Err(AuthLifecycleError::EmailAlreadyExists)
        ));
        for hash in [&stale_hash, &other_hash, &previous_hash] {
            assert!(
                AuthEmailChangeRequests::find()
                    .filter(auth_email_change_requests::Column::TokenHash.eq(hash.as_str()))
                    .one(&db)
                    .await
                    .unwrap()
                    .is_some()
            );
        }

        // ABA restores the email but not the recovery revision. Reclaim the
        // still-unexpired challenge before issuing the replacement.
        for email in ["temporary@example.com", "owner@example.com"] {
            users::ActiveModel {
                id: Set(owner.id),
                email: Set(email.to_string()),
                ..Default::default()
            }
            .update(&db)
            .await
            .expect("change owner mailbox");
        }
        AuthLifecycleService::create_email_change_request_db(
            &db,
            tenant.id,
            requester.id,
            direct_authority(&requester, session.id),
            &requester,
            target,
            &new_hash,
        )
        .await
        .expect("reclaim invalid reservation");
        for hash in [&stale_hash, &previous_hash] {
            assert!(
                AuthEmailChangeRequests::find()
                    .filter(auth_email_change_requests::Column::TokenHash.eq(hash.as_str()))
                    .one(&db)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let replacement = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::TokenHash.eq(&new_hash))
            .one(&db)
            .await
            .unwrap()
            .expect("replacement");
        assert_eq!(replacement.user_id, requester.id);
        assert_eq!(replacement.new_email, target);
        assert!(
            AuthEmailChangeRequests::find()
                .filter(auth_email_change_requests::Column::TokenHash.eq(&other_hash))
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &stale_hash,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
    }

    #[tokio::test]
    async fn inactive_tenant_preserves_existing_mailbox_challenge_without_replacing_it() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "paused-email-change")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "old@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "paused-email-change-session".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let old_hash = "a".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "new@example.test", &old_hash).await;
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());

        let mut inactive: tenants::ActiveModel = tenant.clone().into();
        inactive.is_active = Set(false);
        let inactive = inactive.update(&db).await.unwrap();
        assert!(matches!(
            AuthLifecycleService::create_email_change_request_db(
                &db,
                tenant.id,
                user.id,
                direct_authority(&user, session.id),
                &user,
                "another@example.test",
                &"b".repeat(64),
            )
            .await,
            Err(AuthLifecycleError::TenantInactive)
        ));
        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(&ctx, tenant.id, &old_hash, None).await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
        assert!(
            pending_email_change_window(&db, tenant.id, user.id, "new@example.test", &old_hash)
                .await
                .unwrap()
                .is_none(),
            "delivery observes the same active-tenant boundary as confirmation"
        );
        let retained = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::UserId.eq(user.id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].token_hash, old_hash);
        let stored = Users::find_by_id(user.id).one(&db).await.unwrap().unwrap();
        assert_eq!(stored.email, user.email);

        let mut active: tenants::ActiveModel = inactive.into();
        active.is_active = Set(true);
        active.update(&db).await.unwrap();
        AuthLifecycleService::confirm_email_change_db(&ctx, tenant.id, &old_hash, None)
            .await
            .expect("confirm after tenant reactivation");
    }

    #[tokio::test]
    async fn request_replaces_pending_challenge_with_full_lifetime() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-issuance")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "issuance-session-hash".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("session");
        let old_hash = "a".repeat(64);
        let new_hash = "b".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "previous@example.com", &old_hash).await;

        db.execute_unprepared(
            "CREATE TRIGGER rewrite_email_challenge AFTER INSERT ON auth_email_change_requests
             BEGIN UPDATE auth_email_change_requests SET token_hash = 'unexpected-fixture-hash'
                   WHERE id = NEW.id; END;",
        )
        .await
        .unwrap();
        let rejected = AuthLifecycleService::create_email_change_request_db(
            &db,
            tenant.id,
            user.id,
            direct_authority(&user, session.id),
            &user,
            "new@example.com",
            &new_hash,
        )
        .await;
        assert!(matches!(rejected, Err(AuthLifecycleError::Internal(_))));
        assert!(
            pending_email_change_window(&db, tenant.id, user.id, "previous@example.com", &old_hash)
                .await
                .unwrap()
                .is_some(),
            "failure to issue the exact replacement leaves the former challenge intact"
        );
        db.execute_unprepared("DROP TRIGGER rewrite_email_challenge")
            .await
            .unwrap();

        let before = Utc::now();
        let dispatch_deadline = AuthLifecycleService::create_email_change_request_db(
            &db,
            tenant.id,
            user.id,
            direct_authority(&user, session.id),
            &user,
            "new@example.com",
            &new_hash,
        )
        .await
        .expect("issue replacement challenge");
        let after = Utc::now();

        let requests = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::TenantId.eq(tenant.id))
            .filter(auth_email_change_requests::Column::UserId.eq(user.id))
            .all(&db)
            .await
            .expect("pending requests");
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.token_hash, new_hash);
        assert!(dispatch_deadline <= request.expires_at.with_timezone(&Utc));
        assert!(
            pending_email_change_window(&db, tenant.id, user.id, "previous@example.com", &old_hash)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            pending_email_change_window(&db, tenant.id, user.id, "new@example.com", &new_hash)
                .await
                .unwrap(),
            Some((
                request.created_at.with_timezone(&Utc),
                request.expires_at.with_timezone(&Utc)
            ))
        );
        assert!(
            pending_email_change_window(&db, tenant.id, user.id, "wrong@example.com", &new_hash)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            pending_email_change_window(&db, Uuid::new_v4(), user.id, "new@example.com", &new_hash)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(request.new_email, "new@example.com");
        assert_eq!(request.recovery_revision, Some(user.recovery_revision));
        assert!(request.created_at.with_timezone(&Utc) >= before - Duration::milliseconds(1));
        assert!(request.created_at.with_timezone(&Utc) <= after);
        assert_eq!(
            request.expires_at.signed_duration_since(request.created_at),
            Duration::seconds(EMAIL_CHANGE_TOKEN_TTL_SECS as i64),
        );
        // A mailbox ABA invalidates the retained pending row.
        for email in ["temporary@example.com", "old@example.com"] {
            users::ActiveModel {
                id: Set(user.id),
                email: Set(email.to_string()),
                ..Default::default()
            }
            .update(&db)
            .await
            .unwrap();
        }
        assert!(
            pending_email_change_window(&db, tenant.id, user.id, "new@example.com", &new_hash)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn future_dated_email_change_cannot_mutate_account_or_consume_challenge() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-future")
            .insert(&db)
            .await
            .unwrap();
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "hash")
            .insert(&db)
            .await
            .unwrap();
        let token_hash = "a".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "new@example.com", &token_hash).await;
        let challenge = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::TokenHash.eq(&token_hash))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        auth_email_change_requests::ActiveModel {
            id: Set(challenge.id),
            created_at: Set((Utc::now() + Duration::minutes(5)).into()),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(&ctx, tenant.id, &token_hash, None,)
                .await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
        let stored = Users::find_by_id(user.id).one(&db).await.unwrap().unwrap();
        assert_eq!(stored.email, user.email);
        assert_eq!(stored.recovery_revision, user.recovery_revision);
        assert!(
            AuthEmailChangeRequests::find_by_id(challenge.id)
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn confirmation_rolls_back_if_deleted_challenge_is_reinserted() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-settlement")
            .insert(&db)
            .await
            .unwrap();
        let user =
            users::ActiveModel::new(tenant.id, "old-settlement@example.com", "password-hash")
                .insert(&db)
                .await
                .unwrap();
        let token_hash = "a".repeat(64);
        insert_pending_request(
            &db,
            tenant.id,
            &user,
            "new-settlement@example.com",
            &token_hash,
        )
        .await;
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        db.execute_unprepared(
            "CREATE TRIGGER email_change_settlement_fault AFTER DELETE ON auth_email_change_requests
             BEGIN
                 INSERT INTO auth_email_change_requests
                     (id, tenant_id, user_id, current_email, new_email, password_changed_at,
                      recovery_revision, token_hash, expires_at, created_at)
                 VALUES (OLD.id, OLD.tenant_id, OLD.user_id, OLD.current_email, OLD.new_email,
                         OLD.password_changed_at, OLD.recovery_revision, OLD.token_hash,
                         OLD.expires_at, OLD.created_at);
             END"
        ).await.unwrap();
        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(&ctx, tenant.id, &token_hash, None).await,
            Err(AuthLifecycleError::Internal(_))
        ));
        let stored = Users::find_by_id(user.id).one(&db).await.unwrap().unwrap();
        assert_eq!(stored.email, user.email);
        assert_eq!(stored.recovery_revision, user.recovery_revision);
        assert!(
            AuthEmailChangeRequests::find()
                .filter(auth_email_change_requests::Column::TokenHash.eq(&token_hash))
                .one(&db)
                .await
                .unwrap()
                .is_some()
        );
        db.execute_unprepared("DROP TRIGGER email_change_settlement_fault")
            .await
            .unwrap();
        AuthLifecycleService::confirm_email_change_db(&ctx, tenant.id, &token_hash, None)
            .await
            .expect("challenge remains usable after rollback");
    }

    #[tokio::test]
    async fn confirmation_changes_and_verifies_mailbox_and_consumes_token() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        let token_hash = "a".repeat(64);
        let _first_session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "first-session-hash".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("first session");
        let _second_session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "second-session-hash".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("second session");
        insert_pending_request(&db, tenant.id, &user, "new@example.com", &token_hash).await;

        let changed = AuthLifecycleService::confirm_email_change_db(
            &ServerRuntimeContext::new(db.clone(), Default::default()),
            tenant.id,
            &token_hash,
            None,
        )
        .await
        .expect("confirm email change");

        assert_eq!(changed.old_email, "old@example.com");
        assert_eq!(changed.new_email, "new@example.com");
        let updated = Users::find_by_id(user.id)
            .one(&db)
            .await
            .expect("query user")
            .expect("updated user");
        assert_eq!(updated.email, "new@example.com");
        assert!(updated.email_verified_at.is_some());

        let remaining_sessions = sessions::Entity::find()
            .filter(sessions::Column::TenantId.eq(tenant.id))
            .filter(sessions::Column::UserId.eq(user.id))
            .all(&db)
            .await
            .expect("query revoked sessions");
        assert_eq!(remaining_sessions.len(), 2);
        assert!(
            remaining_sessions
                .iter()
                .all(|session| session.revoked_at.is_some())
        );

        let remaining = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::TokenHash.eq(&token_hash))
            .one(&db)
            .await
            .expect("query consumed token");
        assert!(remaining.is_none());

        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &token_hash,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
    }

    #[tokio::test]
    async fn confirmation_rejects_non_direct_or_foreign_authority_without_consuming_challenge() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-context")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        let token_hash = "d".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "new@example.com", &token_hash).await;

        for (authenticated, invalid_token) in [
            ((user.id, CredentialAuthority::TrustedInternal), false),
            ((user.id, direct_authority(&user, Uuid::nil())), false),
            (
                (Uuid::new_v4(), direct_authority(&user, Uuid::new_v4())),
                true,
            ),
        ] {
            let error = AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &token_hash,
                Some(authenticated),
            )
            .await
            .unwrap_err();
            if invalid_token {
                assert!(matches!(error, AuthLifecycleError::InvalidEmailChangeToken));
            } else {
                assert!(matches!(error, AuthLifecycleError::InvalidCredentials));
            }
        }

        assert!(
            AuthEmailChangeRequests::find()
                .filter(auth_email_change_requests::Column::TokenHash.eq(&token_hash))
                .one(&db)
                .await
                .expect("query pending request")
                .is_some(),
            "invalid caller context must not consume the email-change challenge"
        );
    }

    #[tokio::test]
    async fn authenticated_confirmation_preserves_only_the_proving_session() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-session")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        let current = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "current-session-hash".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("current session");
        let other = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "other-session-hash".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("other session");
        let token_hash = "e".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "new@example.com", &token_hash).await;

        // A live refresh session is not enough to authorize an expired or
        // stale access credential. Neither failure may replace or consume
        // the challenge, or revoke either session.
        let ctx = ServerRuntimeContext::new(db.clone(), Default::default());
        let now = Utc::now();
        for (deadline, revision, stale) in [
            (now - Duration::seconds(1), user.recovery_revision, false),
            (
                now + Duration::minutes(10),
                user.recovery_revision + 1,
                true,
            ),
            (now + Duration::hours(2), user.recovery_revision, false),
        ] {
            let authority = CredentialAuthority::DirectSession {
                session_id: current.id,
                expires_at: deadline,
                recovery_revision: revision,
            };
            let issued = AuthLifecycleService::create_email_change_request_db(
                &db,
                tenant.id,
                user.id,
                authority.clone(),
                &user,
                "replacement@example.com",
                &"f".repeat(64),
            )
            .await;
            let confirmed = AuthLifecycleService::confirm_email_change_db(
                &ctx,
                tenant.id,
                &token_hash,
                Some((user.id, authority)),
            )
            .await;
            if stale {
                assert!(matches!(
                    issued,
                    Err(AuthLifecycleError::InvalidCredentials)
                ));
                assert!(matches!(
                    confirmed,
                    Err(AuthLifecycleError::InvalidCredentials)
                ));
            } else {
                assert!(matches!(issued, Err(AuthLifecycleError::SessionExpired)));
                assert!(matches!(confirmed, Err(AuthLifecycleError::SessionExpired)));
            }
            let pending = AuthEmailChangeRequests::find()
                .filter(auth_email_change_requests::Column::UserId.eq(user.id))
                .one(&db)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(pending.token_hash, token_hash);
            assert_eq!(
                Users::find_by_id(user.id)
                    .one(&db)
                    .await
                    .unwrap()
                    .unwrap()
                    .email,
                user.email
            );
            for session_id in [current.id, other.id] {
                assert!(
                    sessions::Entity::find_by_id(session_id)
                        .one(&db)
                        .await
                        .unwrap()
                        .unwrap()
                        .revoked_at
                        .is_none()
                );
            }
        }

        AuthLifecycleService::confirm_email_change_db(
            &ctx,
            tenant.id,
            &token_hash,
            Some((user.id, direct_authority(&user, current.id))),
        )
        .await
        .expect("confirm email change");

        let current = sessions::Entity::find_by_id(current.id)
            .one(&db)
            .await
            .expect("query current session")
            .expect("current session exists");
        let other = sessions::Entity::find_by_id(other.id)
            .one(&db)
            .await
            .expect("query other session")
            .expect("other session exists");
        assert!(current.revoked_at.is_none());
        assert!(other.revoked_at.is_some());
    }

    #[tokio::test]
    async fn password_change_invalidates_pending_email_change() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-password")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        let token_hash = "b".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "new@example.com", &token_hash).await;

        users::ActiveModel {
            id: Set(user.id),
            password_changed_at: Set(Some(Utc::now().into())),
            ..Default::default()
        }
        .update(&db)
        .await
        .expect("change credential timestamp");

        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &token_hash,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
        let unchanged = Users::find_by_id(user.id)
            .one(&db)
            .await
            .expect("query user")
            .expect("user");
        assert_eq!(unchanged.email, "old@example.com");
        assert!(unchanged.email_verified_at.is_none());
    }

    #[tokio::test]
    async fn mailbox_aba_invalidates_pending_email_change_and_stale_issuance() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-revision")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        let token_hash = "f".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "new@example.com", &token_hash).await;
        for email in ["temporary@example.com", "old@example.com"] {
            users::ActiveModel {
                id: Set(user.id),
                email: Set(email.to_string()),
                ..Default::default()
            }
            .update(&db)
            .await
            .expect("change mailbox");
        }
        let current = Users::find_by_id(user.id).one(&db).await.unwrap().unwrap();
        assert!(current.recovery_revision > user.recovery_revision);
        assert_eq!(current.email, user.email);
        assert_eq!(current.password_changed_at, user.password_changed_at);
        let session = sessions::ActiveModel::new(
            tenant.id,
            user.id,
            "revision-session".to_string(),
            Utc::now() + Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("session");
        assert!(matches!(
            AuthLifecycleService::create_email_change_request_db(
                &db,
                tenant.id,
                user.id,
                direct_authority(&user, session.id),
                &user,
                "new@example.com",
                &"e".repeat(64),
            )
            .await,
            Err(AuthLifecycleError::InvalidCredentials)
        ));
        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &token_hash,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
        assert!(
            AuthEmailChangeRequests::find()
                .filter(auth_email_change_requests::Column::TokenHash.eq(&token_hash))
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        let unchanged = Users::find_by_id(user.id).one(&db).await.unwrap().unwrap();
        assert_eq!(unchanged.email, user.email);
    }

    #[tokio::test]
    async fn target_address_already_claimed_consumes_pending_request() {
        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        ensure_email_change_table(&db).await;
        let tenant = tenants::ActiveModel::new("Tenant", "email-change-conflict")
            .insert(&db)
            .await
            .expect("tenant");
        let user = users::ActiveModel::new(tenant.id, "old@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("user");
        users::ActiveModel::new(tenant.id, "taken@example.com", "password-hash")
            .insert(&db)
            .await
            .expect("other user");
        let token_hash = "c".repeat(64);
        insert_pending_request(&db, tenant.id, &user, "taken@example.com", &token_hash).await;

        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &token_hash,
                None,
            )
            .await,
            Err(AuthLifecycleError::EmailAlreadyExists)
        ));
        let pending = AuthEmailChangeRequests::find()
            .filter(auth_email_change_requests::Column::TokenHash.eq(&token_hash))
            .one(&db)
            .await
            .expect("query request");
        assert!(pending.is_none());
        let unchanged = Users::find_by_id(user.id).one(&db).await.unwrap().unwrap();
        assert_eq!(unchanged.email, user.email);
        assert_eq!(unchanged.email_verified_at, user.email_verified_at);
        assert_eq!(unchanged.recovery_revision, user.recovery_revision);
        assert!(matches!(
            AuthLifecycleService::confirm_email_change_db(
                &ServerRuntimeContext::new(db.clone(), Default::default()),
                tenant.id,
                &token_hash,
                None,
            )
            .await,
            Err(AuthLifecycleError::InvalidEmailChangeToken)
        ));
    }
}

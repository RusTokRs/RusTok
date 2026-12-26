use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rustok_api::{AuthPrincipalKind, Permission};
use rustok_auth::{
    AuthAdminMutationContext, AuthAdminMutationError, CreateUserCommand, IssueUserInviteCommand,
    IssuedUserInviteResult, UpdateUserCommand, UserAdminMutationPort, UserInviteLedgerPage,
    UserInviteLedgerQuery, UserInviteRecord, UserInviteStatus, UserMutationRecord, UserRoleChoice,
    lock_active_auth_tenant,
};
use rustok_cache::CacheService;
use rustok_core::{UserRole, UserStatus};
use rustok_events::DomainEvent;
use rustok_rbac::{
    RbacCustomRoleAssignmentPlan, RbacCustomRoleAssignmentRequest, RbacRoleMutationOutcome,
    RbacRoleMutationPlan, RbacRoleMutationPolicyError, RbacUserRoleMutationRequest,
    plan_persisted_custom_role_assignment_on, plan_persisted_user_role_mutation_on,
    replace_persisted_user_role_by_slug_on, validate_custom_role_grant_on,
    validate_persisted_role_grant_on,
};
use sea_orm::sea_query::{Expr, Query};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DbBackend, EntityTrait, FromQueryResult,
    QueryFilter, QueryOrder, QuerySelect, Set, TransactionTrait,
};
use std::str::FromStr;
use uuid::Uuid;

use crate::auth::{AuthConfig, hash_password_async};
use crate::models::{auth_invite_consumptions, auth_invites, oauth_apps, oauth_tokens, users};
use crate::services::auth_invite::{
    InviteLookup, invite_token_hash, issuer_may_issue_invite, lock_invite_for_mutation,
    validate_invite_role_grant_on,
};
use crate::services::auth_lifecycle::{
    AuthLifecycleError, AuthLifecycleService, BulkSessionRevocation,
};
use crate::services::email::{
    email_service_from_ctx, spawn_email_change_notification_send, spawn_email_verification,
};
use crate::services::rbac_cache_invalidation::publish_user_rbac_invalidation;
use crate::services::rbac_committed_mutations::fence_unconfirmed_user_rbac_commit;
use crate::services::rbac_invalidation_generation::{
    flush_rbac_static_relation_generation, reserve_rbac_invalidation_generation,
};
use crate::services::rbac_request_scope::{
    OAuthCredentialEvidence, credential_for_admin, ensure_admin_email_verification, role_for,
};
use crate::services::rbac_service::RbacService;
use crate::services::user_field_service::UserFieldService;

use super::{
    ServerAuthAdminMutationProvider, super_admin_guard::ensure_active_super_admin_continuity,
};

pub(super) fn map_oauth_credential_error(
    (status, message): (axum::http::StatusCode, &'static str),
) -> AuthAdminMutationError {
    if status.is_server_error() {
        super::internal_admin_error(message)
    } else {
        AuthAdminMutationError::Unauthorized
    }
}

/// Restrict newly resolved grants to the exact admitted OAuth scopes as well
/// as requiring the independent original request permission ceiling.
pub(super) fn scope_live_admin_permissions(
    context: &AuthAdminMutationContext,
    permissions: Vec<Permission>,
) -> Result<Vec<Permission>, AuthAdminMutationError> {
    match credential_for_admin(context)? {
        Some(evidence) if evidence.principal_kind != AuthPrincipalKind::DirectUser => {
            let delegated = evidence.oauth.ok_or(AuthAdminMutationError::Unauthorized)?;
            Ok(rustok_api::context::restrict_permissions_to_scopes(
                &permissions,
                &delegated.scopes,
            ))
        }
        _ => Ok(permissions),
    }
}

/// Invite tokens stay valid for a week: long enough for out-of-band
/// delivery by an administrator, short enough to bound exposure.
const INVITE_TOKEN_TTL_SECS: u64 = 7 * 24 * 60 * 60;

fn is_eligible_invite_issuer(user: &users::Model, require_email_verification: bool) -> bool {
    user.is_active()
        && user.recovery_revision >= 0
        && (!require_email_verification || user.is_email_verified())
}

fn invite_expiration_from_token(
    config: &AuthConfig,
    token: &str,
) -> Result<DateTime<Utc>, AuthAdminMutationError> {
    let claims =
        crate::auth::decode_invite_token(config, token).map_err(super::internal_admin_error)?;
    let timestamp = i64::try_from(claims.exp).map_err(|_| {
        AuthAdminMutationError::Internal("invite token expiration is out of range".to_string())
    })?;

    DateTime::<Utc>::from_timestamp(timestamp, 0).ok_or_else(|| {
        AuthAdminMutationError::Internal("invite token expiration is invalid".to_string())
    })
}

/// Only statement errors before event publication reach this boundary.
/// Ok means the complete transaction has been rolled back and may retry.
async fn retry_invite_statement(
    tx: sea_orm::DatabaseTransaction,
    error: sea_orm::DbErr,
    attempt: u32,
) -> Result<(), AuthAdminMutationError> {
    if rustok_core::resilience::retry::rollback_for_transaction_retry(tx, &error, attempt)
        .await
        .map_err(super::internal_admin_error)?
    {
        Ok(())
    } else {
        Err(super::internal_admin_error(error))
    }
}

// RETURNING cannot establish the final row after SQLite/PostgreSQL triggers
// or subsequent transactional event writes have run.
async fn verify_admin_invite_settlement(
    tx: &sea_orm::DatabaseTransaction,
    expected: &auth_invites::Model,
) -> Result<(), AuthAdminMutationError> {
    let stored = auth_invites::Entity::find_by_id(expected.id)
        .filter(auth_invites::Column::TenantId.eq(expected.tenant_id))
        .one(tx)
        .await
        .map_err(super::internal_admin_error)?;
    if stored.as_ref() != Some(expected) {
        return Err(super::internal_admin_error("Invite ledger did not settle"));
    }
    Ok(())
}

fn invite_record(invite: auth_invites::Model, status: UserInviteStatus) -> UserInviteRecord {
    UserInviteRecord {
        status,
        id: invite.id,
        email: invite.email,
        role: invite.role,
        issued_by: invite.issued_by,
        expires_at: invite.expires_at.with_timezone(&Utc),
        revoked_at: invite.revoked_at.map(|value| value.with_timezone(&Utc)),
        created_at: invite.created_at.with_timezone(&Utc),
        consumed_at: None,
    }
}

#[derive(FromQueryResult)]
struct InviteLedgerRow {
    id: Uuid,
    email: String,
    role: String,
    issued_by: Option<Uuid>,
    expires_at: DateTime<chrono::FixedOffset>,
    revoked_at: Option<DateTime<chrono::FixedOffset>>,
    created_at: DateTime<chrono::FixedOffset>,
    consumed_at: Option<DateTime<chrono::FixedOffset>>,
    status: String,
}

impl TryFrom<InviteLedgerRow> for UserInviteRecord {
    type Error = AuthAdminMutationError;

    fn try_from(row: InviteLedgerRow) -> Result<Self, Self::Error> {
        Ok(Self {
            status: UserInviteStatus::from_ledger_key(&row.status)
                .ok_or_else(|| super::internal_admin_error("Unknown invitation ledger status"))?,
            id: row.id,
            email: row.email,
            role: row.role,
            issued_by: row.issued_by,
            expires_at: row.expires_at.with_timezone(&Utc),
            revoked_at: row.revoked_at.map(|value| value.with_timezone(&Utc)),
            created_at: row.created_at.with_timezone(&Utc),
            consumed_at: row.consumed_at.map(|value| value.with_timezone(&Utc)),
        })
    }
}

async fn read_invite_ledger(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    query: UserInviteLedgerQuery,
    observed_at: DateTime<Utc>,
) -> Result<UserInviteLedgerPage, AuthAdminMutationError> {
    use auth_invite_consumptions::{Column as Receipt, Entity as ReceiptTable};
    use auth_invites::{Column as Invite, Entity as InviteTable};
    use chrono::{Datelike, NaiveTime};
    use sea_orm::{
        ExprTrait,
        sea_query::{Alias, Func, LikeExpr},
    };

    let search = rustok_auth::validation::invite_email_search_pattern(
        query.search.as_deref().unwrap_or_default(),
    )
    .map_err(|error| AuthAdminMutationError::Validation(error.to_string()))?;

    let invalid_date_range = || {
        AuthAdminMutationError::Validation(
            "Invalid invitation issuance date range (expected inclusive UTC dates YYYY-MM-DD)"
                .into(),
        )
    };
    let from = query.issued_from;
    let through = query.issued_through;
    if [from, through]
        .into_iter()
        .flatten()
        .any(|day| !(1..=9999).contains(&day.year()))
        || from
            .zip(through)
            .is_some_and(|(from, through)| from > through)
    {
        return Err(invalid_date_range());
    }

    // A globally unique receipt digest means the same-tenant scalar is
    // either the recorded consumption timestamp or NULL. Use that same
    // evidence for status and the visible instant in a single snapshot.
    let consumed_at = Query::select()
        .column(Receipt::ConsumedAt)
        .from(ReceiptTable)
        .and_where(
            Expr::col((ReceiptTable, Receipt::TenantId)).equals((InviteTable, Invite::TenantId)),
        )
        .and_where(
            Expr::col((ReceiptTable, Receipt::TokenHash)).equals((InviteTable, Invite::TokenHash)),
        )
        .to_owned();
    let consumed_at = Expr::SubQuery(None, Box::new(consumed_at.into()));
    let expires = Expr::col((InviteTable, Invite::ExpiresAt));
    let expired = if db.get_database_backend() == DbBackend::Sqlite {
        // Ledger expiry is the JWT's whole-second NumericDate. Normalize
        // SQLite timestamp text rather than relying on its storage spelling.
        Expr::from(Func::cust(Alias::new("unixepoch")).arg(expires)).lte(observed_at.timestamp())
    } else {
        expires.lte(observed_at.fixed_offset())
    };
    let status = Expr::case(
        Expr::col((InviteTable, Invite::RevokedAt)).is_not_null(),
        UserInviteStatus::Revoked.ledger_key(),
    )
    .case(
        consumed_at.clone().is_not_null(),
        UserInviteStatus::Used.ledger_key(),
    )
    .case(expired, UserInviteStatus::Expired.ledger_key())
    .finally(UserInviteStatus::Issued.ledger_key());
    let mut rows = InviteTable::find()
        .select_only()
        .columns([
            Invite::Id,
            Invite::Email,
            Invite::Role,
            Invite::IssuedBy,
            Invite::ExpiresAt,
            Invite::RevokedAt,
            Invite::CreatedAt,
        ])
        .expr_as(consumed_at, "consumed_at")
        .expr_as(status.clone(), "status")
        .filter(Invite::TenantId.eq(tenant_id));
    if let Some(filter) = query.status {
        rows = rows.filter(Expr::Case(Box::new(status)).eq(filter.ledger_key()));
    }
    if let Some(pattern) = search {
        // The owner stores normalized email; LOWER also tolerates old ASCII case.
        let email = Expr::from(Func::lower(Expr::col((InviteTable, Invite::Email))));
        rows = rows.filter(email.like(LikeExpr::new(pattern).escape('|')));
    }
    if db.get_database_backend() == DbBackend::Sqlite {
        // Issuance writes UTC RFC3339 text in SQLite. Prefix bounds preserve
        // the timestamp index and include every fraction of the last second.
        if let Some(day) = from {
            rows = rows.filter(Invite::CreatedAt.gte(day.format("%Y-%m-%d").to_string()));
        }
        if let Some(day) = through {
            // T24 is a lexical end-of-day boundary, never a stored hour.
            rows = rows.filter(Invite::CreatedAt.lt(day.format("%Y-%m-%dT24").to_string()));
        }
    } else {
        let midnight =
            |day: chrono::NaiveDate| day.and_time(NaiveTime::MIN).and_utc().fixed_offset();
        if let Some(day) = from {
            rows = rows.filter(Invite::CreatedAt.gte(midnight(day)));
        }
        if let Some(day) = through {
            let next_day = day.succ_opt().ok_or_else(invalid_date_range)?;
            rows = rows.filter(Invite::CreatedAt.lt(midnight(next_day)));
        }
    }
    if let Some(after) = query.after {
        if after.is_nil() {
            return Err(AuthAdminMutationError::Validation(
                "Invalid invitation cursor".into(),
            ));
        }
        let exists = InviteTable::find_by_id(after)
            .filter(Invite::TenantId.eq(tenant_id))
            .select_only()
            .column(Invite::Id)
            .into_tuple::<Uuid>()
            .one(db)
            .await
            .map_err(super::internal_admin_error)?
            .is_some();
        if !exists {
            return Err(AuthAdminMutationError::Conflict(
                "Invitation page expired; refresh the ledger".into(),
            ));
        }
        // Compare against the actual stored timestamp, not against a
        // reserialized SQLite timestamp or a caller-provided timestamp.
        let anchor = Query::select()
            .column(Invite::CreatedAt)
            .from(InviteTable)
            .and_where(Invite::Id.eq(after))
            .and_where(Invite::TenantId.eq(tenant_id))
            .to_owned();
        let anchor = Expr::SubQuery(None, Box::new(anchor.into()));
        let created = Expr::col((InviteTable, Invite::CreatedAt));
        rows = rows.filter(
            created
                .clone()
                .lt(anchor.clone())
                .or(created.eq(anchor).and(Invite::Id.lt(after))),
        );
    }

    let limit = super::clamp_auth_admin_list_limit(query.limit);
    let rows = rows
        .order_by_desc(Invite::CreatedAt)
        .order_by_desc(Invite::Id)
        .limit(limit + 1)
        .into_model::<InviteLedgerRow>()
        .all(db)
        .await
        .map_err(super::internal_admin_error)?;
    let limit = limit as usize;
    let next_after = (rows.len() > limit).then(|| rows[limit - 1].id);
    let items = rows
        .into_iter()
        .take(limit)
        .map(UserInviteRecord::try_from)
        .collect::<Result<_, _>>()?;
    Ok(UserInviteLedgerPage { items, next_after })
}

fn parse_user_status(value: &str) -> Result<UserStatus, AuthAdminMutationError> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "active" => Ok(UserStatus::Active),
        "inactive" => Ok(UserStatus::Inactive),
        "banned" => Ok(UserStatus::Banned),
        _ => Err(AuthAdminMutationError::Validation(format!(
            "unsupported user status: {value}"
        ))),
    }
}

/// Destination evidence carried into user-administration write admission.
struct RequestedRoleAuthority<'a> {
    slug: &'a str,
    builtin: Option<&'a UserRole>,
    expected_id: Option<Uuid>,
}

enum RoleChoicePurpose {
    Account { target_user_id: Option<Uuid> },
    Invitation,
}

/// A validated role change inside `update_user`: canonical built-in roles go
/// through the rank-based owner plan, tenant-persisted custom roles through
/// the permission-ceiling owner plan.
enum RolePlan {
    Builtin(RbacRoleMutationPlan),
    Custom(RbacCustomRoleAssignmentPlan),
}

impl RolePlan {
    fn tenant_id(&self) -> Uuid {
        match self {
            RolePlan::Builtin(plan) => plan.tenant_id(),
            RolePlan::Custom(plan) => plan.tenant_id(),
        }
    }

    fn actor_id(&self) -> Uuid {
        match self {
            RolePlan::Builtin(plan) => plan.actor_id(),
            RolePlan::Custom(plan) => plan.actor_id(),
        }
    }

    fn integration_event(
        &self,
        durable_generation: u64,
    ) -> Result<Option<rustok_events::RbacRoleMutationEvent>, AuthAdminMutationError> {
        match self {
            RolePlan::Builtin(plan) => plan
                .integration_event(durable_generation)
                .map(Some)
                .map_err(map_role_mutation_policy_error),
            RolePlan::Custom(plan) => plan
                .integration_event(durable_generation)
                .map_err(map_role_mutation_policy_error),
        }
    }
}

fn parse_user_role(value: &str) -> Result<UserRole, AuthAdminMutationError> {
    UserRole::from_str(&value.trim().to_ascii_lowercase())
        .map_err(|error| AuthAdminMutationError::Validation(error.to_string()))
}

fn email_identity_changed(current_email: &str, requested_email: Option<&str>) -> bool {
    requested_email.is_some_and(|requested_email| requested_email != current_email)
}

fn status_change_requested(
    current_status: &UserStatus,
    requested_status: Option<&UserStatus>,
) -> bool {
    requested_status.is_some_and(|status| status != current_status)
}

fn ensure_custom_field_snapshot_is_current(
    initial_metadata: &serde_json::Value,
    locked_metadata: &serde_json::Value,
    custom_fields_requested: bool,
) -> Result<(), AuthAdminMutationError> {
    if custom_fields_requested && initial_metadata != locked_metadata {
        return Err(AuthAdminMutationError::Conflict(
            "user custom fields changed concurrently; retry the update".to_string(),
        ));
    }
    Ok(())
}

fn display_name_changed(current: &Option<String>, requested: Option<&Option<String>>) -> bool {
    requested.is_some_and(|name| name != current)
}

fn user_row_update_requested(
    email_changed: bool,
    name_changed: bool,
    status_changed: bool,
    password_requested: bool,
    prepared_metadata: bool,
    prepared_localized_values: bool,
) -> bool {
    email_changed
        || name_changed
        || status_changed
        || password_requested
        || prepared_metadata
        || prepared_localized_values
}

fn map_lifecycle_error(error: AuthLifecycleError) -> AuthAdminMutationError {
    match error {
        AuthLifecycleError::EmailAlreadyExists => {
            AuthAdminMutationError::Conflict("user email already exists".to_string())
        }
        AuthLifecycleError::Validation(message) => AuthAdminMutationError::Validation(message),
        other => super::internal_admin_error(crate::error::Error::from(other)),
    }
}

fn map_auth_input_error(error: rustok_auth::AuthError) -> AuthAdminMutationError {
    match error {
        rustok_auth::AuthError::Validation(message) => AuthAdminMutationError::Validation(message),
        other => super::internal_admin_error(other),
    }
}

fn validate_admin_password(
    config: &AuthConfig,
    password: &str,
) -> Result<(), AuthAdminMutationError> {
    rustok_auth::validate_password_policy(password, config.min_password_length())
        .map_err(map_auth_input_error)
}

fn map_custom_field_error(error: rustok_core::field_schema::FlexError) -> AuthAdminMutationError {
    match error {
        rustok_core::field_schema::FlexError::ValidationFailed(errors) => {
            AuthAdminMutationError::CustomFieldsValidation(
                serde_json::to_value(errors).unwrap_or_else(|_| serde_json::json!([])),
            )
        }
        other => super::internal_admin_error(other),
    }
}

/// Resolve a built-in role or a tenant-defined destination slug. Customer
/// is only a placeholder in the tuple when a custom slug is present; the
/// creation command gives the user that custom membership directly.
fn parse_requested_role(
    raw_role: &str,
) -> Result<(UserRole, Option<String>), AuthAdminMutationError> {
    match parse_user_role(raw_role) {
        Ok(role) => Ok((role, None)),
        Err(_) => {
            let slug = raw_role.trim().to_lowercase();
            let valid = (2..=64).contains(&slug.len())
                && slug
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !valid {
                return Err(AuthAdminMutationError::Validation(format!(
                    "unsupported user role: {raw_role}"
                )));
            }
            Ok((UserRole::Customer, Some(slug)))
        }
    }
}

pub(super) fn map_role_mutation_policy_error(
    error: RbacRoleMutationPolicyError,
) -> AuthAdminMutationError {
    match error {
        RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole
        | RbacRoleMutationPolicyError::RequestAuthorityCeiling { .. }
        | RbacRoleMutationPolicyError::CustomRequestAuthorityCeiling { .. }
        | RbacRoleMutationPolicyError::ArtifactRoleDelegationForbidden
        | RbacRoleMutationPolicyError::ArtifactUserManagementForbidden
        | RbacRoleMutationPolicyError::BuiltInRoleRequiresCanonicalPath(_)
        | RbacRoleMutationPolicyError::CannotManagePeerOrHigherUser
        | RbacRoleMutationPolicyError::ActorTenantMismatch
        | RbacRoleMutationPolicyError::TargetTenantMismatch => {
            AuthAdminMutationError::Forbidden(error.to_string())
        }
        RbacRoleMutationPolicyError::LastActiveSuperAdmin => {
            AuthAdminMutationError::Conflict(error.to_string())
        }
        RbacRoleMutationPolicyError::NilIdentity(_)
        | RbacRoleMutationPolicyError::InvalidDurableGeneration => {
            super::internal_admin_error(error)
        }
    }
}

impl ServerAuthAdminMutationProvider {
    /// Publish an admin audit event inside the caller's transaction
    /// (transactional outbox: the event commits exactly with the
    /// mutation it describes; a publish failure drops the transaction
    /// and rolls the mutation back).
    async fn publish_admin_event_in_tx(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &AuthAdminMutationContext,
        event: DomainEvent,
    ) -> Result<(), AuthAdminMutationError> {
        let event_bus = &self.event_bus;
        event_bus
            .publish_in_tx(tx, context.tenant_id, Some(context.actor_id), event)
            .await
            .map_err(super::internal_admin_error)
    }

    async fn actor_role(
        &self,
        context: &AuthAdminMutationContext,
    ) -> Result<UserRole, AuthAdminMutationError> {
        credential_for_admin(context)?;
        role_for(&context.tenant_id, &context.actor_id).ok_or_else(|| {
            AuthAdminMutationError::Forbidden(
                "user administration requires a request-bound role snapshot".to_string(),
            )
        })
    }

    /// Shared OAuth mutation fence. Tenant first (manifest reconciliation),
    /// then all participating app rows in UUID order, before any user row.
    /// SQLite reserves its writer before reading any protected state.
    pub(super) async fn lock_admin_oauth_apps(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &AuthAdminMutationContext,
        target_id: Option<Uuid>,
    ) -> Result<(Option<oauth_apps::Model>, Option<oauth_apps::Model>), AuthAdminMutationError>
    {
        let evidence = credential_for_admin(context)?;
        if evidence.as_ref().is_some_and(|e| {
            context
                .principal_kind
                .is_some_and(|kind| kind != e.principal_kind)
        }) {
            return Err(AuthAdminMutationError::Unauthorized);
        }
        let oauth = match evidence.as_ref() {
            Some(e) if e.principal_kind != AuthPrincipalKind::DirectUser => Some(
                e.oauth
                    .as_ref()
                    .ok_or(AuthAdminMutationError::Unauthorized)?,
            ),
            _ => None,
        };
        if !lock_active_auth_tenant(tx, context.tenant_id)
            .await
            .map_err(super::internal_admin_error)?
        {
            return Err(AuthAdminMutationError::Unauthorized);
        }
        let mut ids = Vec::new();
        if let Some(id) = target_id {
            ids.push(id);
        }
        if let Some(oauth) = oauth {
            ids.push(oauth.app_id);
        }
        ids.sort_unstable();
        ids.dedup();
        let mut target = None;
        let mut issuer = None;
        for id in ids {
            let app =
                crate::services::oauth_app::lock_oauth_app_for_mutation(tx, id, context.tenant_id)
                    .await
                    .map_err(super::internal_admin_error)?;
            if oauth.is_some_and(|e| e.app_id == id) {
                let e = oauth.ok_or(AuthAdminMutationError::Unauthorized)?;
                let grant = if evidence
                    .as_ref()
                    .is_some_and(|e| e.principal_kind == AuthPrincipalKind::Service)
                {
                    "client_credentials"
                } else {
                    "authorization_code"
                };
                let app = app
                    .as_ref()
                    .filter(|app| {
                        app.is_active()
                            && app.client_id == e.client_id
                            && app.supports_grant_type(grant)
                    })
                    .ok_or(AuthAdminMutationError::Unauthorized)?;
                crate::extractors::auth::validate_oauth_token_scopes(app, &e.scopes)
                    .map_err(map_oauth_credential_error)?;
                issuer = Some(app.clone());
            }
            if target_id == Some(id) {
                target =
                    Some(app.ok_or_else(|| {
                        AuthAdminMutationError::NotFound("oauth app".to_string())
                    })?);
            }
        }
        Ok((target, issuer))
    }

    /// The app and actor fences are already held. Check the exact access
    /// registration under a row lock; SQLite already holds its writer fence.
    /// All canonical app/consent changes revoke old registrations in their
    /// own transaction. Keep both fences until the administrative commit.
    pub(super) async fn lock_admin_oauth_registration(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &AuthAdminMutationContext,
        actor: Option<&users::Model>,
        app: &oauth_apps::Model,
        delegated: &OAuthCredentialEvidence,
    ) -> Result<DateTime<Utc>, AuthAdminMutationError> {
        let query = oauth_tokens::Entity::find_by_id(delegated.registration_id)
            .filter(oauth_tokens::Column::TenantId.eq(context.tenant_id))
            .filter(oauth_tokens::Column::AppId.eq(app.id));
        let row = match tx.get_database_backend() {
            DbBackend::Postgres => query.lock_exclusive().one(tx).await,
            DbBackend::Sqlite => query.one(tx).await,
            _ => {
                return Err(AuthAdminMutationError::Internal(
                    "Unsupported credential transaction backend".to_string(),
                ));
            }
        }
        .map_err(super::internal_admin_error)?
        .ok_or(AuthAdminMutationError::Unauthorized)?;
        let scopes = row
            .decoded_scopes()
            .map_err(|_| AuthAdminMutationError::Unauthorized)?;
        let (expected_subject, expected_grant) = match actor {
            Some(actor) => (Some(actor.id), "authorization_code"),
            None if app.id == context.actor_id => (None, "client_credentials"),
            None => return Err(AuthAdminMutationError::Unauthorized),
        };
        if app.id != delegated.app_id
            || app.client_id != delegated.client_id
            || row.user_id != expected_subject
            || row.token_hash != delegated.token_hash
            || row.grant_type != expected_grant
            || row.token_kind != oauth_tokens::TOKEN_KIND_ACCESS
            || row.revoked_at.is_some()
            || row.created_at.with_timezone(&Utc) != delegated.issued_at
            || row.consent_granted_at != delegated.consent_granted_at
            || scopes != delegated.scopes
            || actor
                .is_some_and(|actor| actor.rejects_delegated_token_issued_at(delegated.issued_at))
            || (actor.is_none() && row.consent_granted_at.is_some())
        {
            return Err(AuthAdminMutationError::Unauthorized);
        }
        if let Some(actor) = actor {
            crate::extractors::auth::validate_active_user_consent(
                tx,
                app,
                context.tenant_id,
                actor.id,
                &delegated.scopes,
                row.consent_granted_at,
                row.authorization_code_id,
            )
            .await
            .map_err(map_oauth_credential_error)?;
        }
        let now = self.user_admin_credential_now(tx).await?;
        let expires = row.expires_at.with_timezone(&Utc);
        if now < delegated.issued_at || now >= expires {
            return Err(AuthAdminMutationError::Unauthorized);
        }
        Ok(expires)
    }

    /// The actor user row is already locked. Acquire the direct session fence
    /// in the same user -> session order as refresh and recovery, or validate
    /// the delegated registration under the earlier app fence.
    pub(super) async fn lock_user_admin_credential(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &AuthAdminMutationContext,
        actor: &users::Model,
        delegated_app: Option<&oauth_apps::Model>,
    ) -> Result<Option<DateTime<Utc>>, AuthAdminMutationError> {
        let evidence = credential_for_admin(context)?;
        if context.principal_kind == Some(AuthPrincipalKind::Service) {
            return Err(AuthAdminMutationError::Forbidden(
                "user administration requires a user actor".to_string(),
            ));
        }
        // Only an explicit owner SQL test fixture may lack bearer evidence.
        // The production credential_for_admin boundary rejects that variant.
        let Some(evidence) = evidence else {
            return Ok(None);
        };
        if evidence.principal_kind == AuthPrincipalKind::Service
            || context
                .principal_kind
                .is_some_and(|kind| kind != evidence.principal_kind)
            || actor.id != context.actor_id
            || actor.tenant_id != context.tenant_id
            || actor.recovery_revision < 0
            || actor.recovery_revision != evidence.recovery_revision
        {
            return Err(AuthAdminMutationError::Unauthorized);
        }
        ensure_admin_email_verification(context, actor.is_email_verified())?;
        let mut deadline = evidence.expires_at;
        if evidence.principal_kind == AuthPrincipalKind::DirectUser {
            let session = AuthLifecycleService::find_session_by_id_for_update_in_tx(
                tx,
                context.tenant_id,
                evidence.session_id,
            )
            .await
            .map_err(super::internal_admin_error)?
            .filter(|session| session.user_id == context.actor_id)
            .ok_or(AuthAdminMutationError::Unauthorized)?;
            deadline = deadline
                .min(session.expires_at.with_timezone(&Utc))
                .min(session.absolute_deadline());
            let now = self.user_admin_credential_now(tx).await?;
            if !session.is_active_at(now) || now >= deadline {
                return Err(AuthAdminMutationError::Unauthorized);
            }
        } else {
            let app = delegated_app.ok_or(AuthAdminMutationError::Unauthorized)?;
            let delegated = evidence
                .oauth
                .as_ref()
                .ok_or(AuthAdminMutationError::Unauthorized)?;
            deadline = deadline.min(
                self.lock_admin_oauth_registration(tx, context, Some(actor), app, delegated)
                    .await?,
            );
            self.ensure_user_admin_credential_deadline(tx, Some(deadline))
                .await?;
        }
        Ok(Some(deadline))
    }

    async fn user_admin_credential_now(
        &self,
        tx: &sea_orm::DatabaseTransaction,
    ) -> Result<DateTime<Utc>, AuthAdminMutationError> {
        let verified = rustok_auth::application_clock::verified_now(tx)
            .await
            .map_err(super::internal_admin_error)?;
        let live = self
            .auth_config
            .credential_now()
            .map_err(super::internal_admin_error)?;
        let decision = rustok_auth::application_clock::decision_time(verified, live)
            .map_err(super::internal_admin_error)?;
        // A later live sample may deny admission, never extend the deadline.
        Ok(decision.max(live))
    }

    pub(super) async fn ensure_user_admin_credential_deadline(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        deadline: Option<DateTime<Utc>>,
    ) -> Result<(), AuthAdminMutationError> {
        if let Some(deadline) = deadline
            && self.user_admin_credential_now(tx).await? >= deadline
        {
            return Err(AuthAdminMutationError::Unauthorized);
        }
        Ok(())
    }

    /// Settlement reuses the already locked authority and the original
    /// request ceiling. A deadline alone is insufficient: the scope can
    /// become terminally invalid while waiting on writes or outbox I/O.
    /// No earlier-ranked locks or new pool checkout are allowed here.
    pub(super) async fn ensure_admin_settlement(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &AuthAdminMutationContext,
        deadline: Option<DateTime<Utc>>,
    ) -> Result<(), AuthAdminMutationError> {
        credential_for_admin(context)?;
        self.ensure_user_admin_credential_deadline(tx, deadline)
            .await?;
        // The clock/signer observation itself awaited the database. Check
        // the exact admitted credential again after that last await.
        credential_for_admin(context)?;
        Ok(())
    }

    /// Consume the host's finalized participant. Detached tests may explicitly
    /// supply one in their context; this path never constructs a Flex provider.
    fn selected_user_flex_port(
        &self,
    ) -> Result<
        Option<flex_ports::SharedFlexAttachedValuesTransactionPort<sea_orm::DatabaseTransaction>>,
        AuthAdminMutationError,
    > {
        let runtime = self.runtime()?;
        if let Ok(host) = crate::services::host_runtime::host_runtime_context_from_context(&runtime)
        {
            return Ok(host.shared_get());
        }
        Ok(runtime.shared_get())
    }

    fn allow_user_flex_write(
        availability: Option<&rustok_rbac::PermissionAvailability>,
        explicit_payload: bool,
    ) -> Result<bool, AuthAdminMutationError> {
        // The locked policy snapshot already holds Auth's established
        // tenant -> users -> module policy -> RBAC lock ordering.
        if availability.is_some_and(|policy| !policy.is_module_enabled("flex")) {
            if explicit_payload {
                return Err(AuthAdminMutationError::Forbidden(
                    "Flex is disabled for this tenant".into(),
                ));
            }
            return Ok(false);
        }
        Ok(true)
    }

    async fn admitted_user_flex_schema(
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<rustok_core::field_schema::CustomFieldsSchema, AuthAdminMutationError> {
        flex::lock_field_definition_generation_in_tx(tx)
            .await
            .map_err(map_custom_field_error)?;
        UserFieldService::get_schema(tx, tenant_id)
            .await
            .map_err(map_custom_field_error)
    }

    /// Lock the active tenant and any delegated app first, then all existing users
    /// before module and role state. Request evidence
    /// remains a ceiling; the independently resolved live actor must also
    /// authorize the operation. The target is returned from its locked read.
    async fn lock_user_admin_authority(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        context: &AuthAdminMutationContext,
        target_id: Option<Uuid>,
        requested_role: Option<RequestedRoleAuthority<'_>>,
        required: &[Permission],
    ) -> Result<
        (
            Option<users::Model>,
            UserRole,
            Vec<Permission>,
            Option<DateTime<Utc>>,
            Option<rustok_rbac::PermissionAvailability>,
        ),
        AuthAdminMutationError,
    > {
        // A service principal's subject is an app ID, never a persisted user
        // administrator, even if an unrelated user happens to share its UUID.
        if context.principal_kind == Some(rustok_api::AuthPrincipalKind::Service) {
            return Err(AuthAdminMutationError::Forbidden(
                "user administration requires a user actor".to_string(),
            ));
        }
        let delegated_app = self.lock_admin_oauth_apps(tx, context, None).await?.1;
        let mut ids = vec![context.actor_id];
        if let Some(target) = target_id {
            ids.push(target);
        }
        ids.sort_unstable();
        ids.dedup();
        let mut target = None;
        let mut actor = None;
        for id in ids {
            let locked = AuthLifecycleService::lock_user_for_mutation(tx, context.tenant_id, id)
                .await
                .map_err(super::internal_admin_error)?;
            if id == context.actor_id {
                actor = Some(
                    locked
                        .as_ref()
                        .filter(|actor| actor.is_active())
                        .cloned()
                        .ok_or_else(|| {
                            AuthAdminMutationError::Forbidden(
                                "active user administrator is required".to_string(),
                            )
                        })?,
                );
            }
            if target_id == Some(id) {
                // Keep the result as a routing fact until the actor's live
                // credential and locked permissions have been checked.
                target = locked;
            }
        }

        let actor = actor.ok_or(AuthAdminMutationError::Unauthorized)?;
        let credential_deadline = self
            .lock_user_admin_credential(tx, context, &actor, delegated_app.as_ref())
            .await?;

        let (_, availability) =
            crate::services::rbac_module_availability::lock_invite_module_policy(
                &self.db,
                tx,
                self.invite_registry.as_ref(),
                context.tenant_id,
            )
            .await
            .map_err(super::internal_admin_error)?;
        // Implicit built-in destinations need a persisted grant set before
        // authorization. A destination selected by UUID must already exist;
        // never bootstrap a substitute for that selection.
        let requested_slug = requested_role.as_ref().map(|role| role.slug);
        let expected_role_id = requested_role.as_ref().and_then(|role| role.expected_id);
        if let Some(role) = requested_role
            .as_ref()
            .filter(|role| role.expected_id.is_none())
            .and_then(|role| role.builtin)
        {
            rustok_rbac::RbacRoleAssignmentDbWriter::ensure_builtin_role_definition_on(
                tx,
                context.tenant_id,
                role,
            )
            .await
            .map_err(super::internal_admin_error)?;
        }
        let locked_requested_role_id = rustok_rbac::lock_user_admin_role_grants_on(
            tx,
            context.tenant_id,
            context.actor_id,
            target_id,
            requested_slug,
        )
        .await
        .map_err(super::internal_admin_error)?;
        let mut permissions = RbacService::get_user_permissions_authoritative(
            tx,
            &context.tenant_id,
            &context.actor_id,
        )
        .await
        .map_err(super::internal_admin_error)?;
        if let Some(snapshot) = availability.as_ref() {
            permissions = snapshot.active_permissions(&permissions);
        }
        let permissions = scope_live_admin_permissions(context, permissions)?;
        if !required.iter().any(|permission| {
            rustok_rbac::has_effective_permission_in_set(&permissions, permission)
        }) {
            return Err(AuthAdminMutationError::Forbidden(
                "current user administration permission is required".to_string(),
            ));
        }
        // Missing targets are only distinguishable by a still-authorized
        // caller. The role union already includes and locks the actor's
        // grant definitions even when the requested role is missing.
        if target_id.is_some() && target.is_none() {
            return Err(AuthAdminMutationError::NotFound("user".to_string()));
        }
        if let Some(expected_id) = expected_role_id
            && locked_requested_role_id != Some(expected_id)
        {
            return Err(AuthAdminMutationError::Conflict(
                "The selected role identity changed. Reload the role list before assigning."
                    .to_string(),
            ));
        }
        if requested_slug.is_some() && locked_requested_role_id.is_none() {
            return Err(AuthAdminMutationError::NotFound(
                "requested role".to_string(),
            ));
        }

        // Both existing and requested authority must be protected. A
        // password/email change can transfer current dynamic permissions
        // without assigning a new role; status and deletion can control
        // the same authority. The ordered role union is already locked.
        if target_id.is_some() || requested_slug.is_some() {
            let principal_kind =
                credential_for_admin(context)?.map(|evidence| evidence.principal_kind);
            let admitted_permissions = self.request_permissions(context)?;
            if let Some(user_id) = target_id {
                rustok_rbac::ensure_user_artifact_management_on(
                    tx,
                    context.tenant_id,
                    user_id,
                    principal_kind,
                    &admitted_permissions,
                    &permissions,
                )
                .await
                .map_err(super::super_admin_guard::persistence_error)?;
            }
            if let Some(slug) = requested_slug {
                rustok_rbac::ensure_role_artifact_delegation_on(
                    tx,
                    context.tenant_id,
                    slug,
                    principal_kind,
                    &admitted_permissions,
                    &permissions,
                )
                .await
                .map_err(super::super_admin_guard::persistence_error)?;
            }
        }
        let role = rustok_rbac::resolve_role_hierarchy_with_permissions_on(
            tx,
            context.tenant_id,
            context.actor_id,
            &permissions,
        )
        .await
        .map_err(super::super_admin_guard::persistence_error)?;
        self.ensure_admin_settlement(tx, context, credential_deadline)
            .await?;
        Ok((target, role, permissions, credential_deadline, availability))
    }

    /// Project explicit destinations without bootstrapping roles. Invitations
    /// can never delegate artifact authority, even under an artifact admin.
    async fn eligible_user_role_choices(
        &self,
        context: &AuthAdminMutationContext,
        purpose: RoleChoicePurpose,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError> {
        use crate::services::rbac_request_scope::ensure_scope_authority;

        let runtime = self.runtime()?;
        let (target_user_id, for_invite) = match purpose {
            RoleChoicePurpose::Account { target_user_id } => (target_user_id, false),
            RoleChoicePurpose::Invitation => (None, true),
        };
        if for_invite && !runtime.settings().features.invites_enabled {
            return Err(AuthAdminMutationError::Forbidden(
                "User invitations are disabled".into(),
            ));
        }

        if target_user_id.is_some_and(|id| id.is_nil()) {
            return Err(AuthAdminMutationError::Validation(
                "User ID must not be nil".into(),
            ));
        }
        if target_user_id == Some(context.actor_id)
            || context.principal_kind == Some(AuthPrincipalKind::Service)
        {
            return Ok(Vec::new());
        }
        let tenant_id = context.tenant_id;
        let actor_id = context.actor_id;
        let revalidate = || async {
            ensure_scope_authority(Some(&self.db), &tenant_id, &actor_id)
                .await
                .map_err(|_| AuthAdminMutationError::Unauthorized)
        };
        revalidate().await?;
        let request_role = self.actor_role(context).await?;
        let admitted = self.request_permissions(context)?;
        let principal = credential_for_admin(context)?.map(|evidence| evidence.principal_kind);
        let policy = if for_invite {
            crate::services::rbac_module_availability::observe_invite_module_policy(
                &self.db,
                self.invite_registry.as_ref(),
                tenant_id,
            )
            .await
        } else {
            crate::services::rbac_module_availability::authoritative_permission_availability_for(
                &runtime, tenant_id, false,
            )
            .await
        }
        .map_err(super::internal_admin_error)?;
        let availability = policy.as_ref().map(|snapshot| snapshot.availability());

        let tx = match self.db.get_database_backend() {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(
                        Some(sea_orm::IsolationLevel::RepeatableRead),
                        Some(sea_orm::AccessMode::ReadOnly),
                    )
                    .await
            }
            _ => self.db.begin().await,
        }
        .map_err(super::internal_admin_error)?;
        let roles = async {
            let actor = users::Entity::find_by_id(actor_id)
                .filter(users::Column::TenantId.eq(tenant_id))
                .filter(users::Column::Status.eq(UserStatus::Active))
                .one(&tx)
                .await
                .map_err(super::internal_admin_error)?
                .ok_or(AuthAdminMutationError::Unauthorized)?;
            if for_invite
                && !is_eligible_invite_issuer(
                    &actor,
                    runtime.settings().features.email_verification,
                )
            {
                return Err(AuthAdminMutationError::Forbidden(
                    "eligible invitation issuer is required".into(),
                ));
            }
            let live = RbacService::get_user_permissions_authoritative(&tx, &tenant_id, &actor_id)
                .await
                .map_err(super::internal_admin_error)?;
            let live = match availability {
                Some(snapshot) => snapshot.active_permissions(&live),
                None => live,
            };
            let live = scope_live_admin_permissions(context, live)?;
            if !rustok_rbac::has_effective_permission_in_set(&live, &Permission::USERS_MANAGE) {
                return Err(AuthAdminMutationError::Forbidden(
                    "current users:manage required".into(),
                ));
            }

            let live_role = rustok_rbac::resolve_role_hierarchy_with_permissions_on(
                &tx, tenant_id, actor_id, &live,
            )
            .await
            .map_err(super::internal_admin_error)?;
            let last_admin = if let Some(user_id) = target_user_id {
                let target_exists = users::Entity::find_by_id(user_id)
                    .filter(users::Column::TenantId.eq(tenant_id))
                    .one(&tx)
                    .await
                    .map_err(super::internal_admin_error)?
                    .is_some();
                if !target_exists {
                    return Ok(Vec::new());
                }
                let target_role = self
                    .user_role(&tx, tenant_id, user_id, availability)
                    .await?;
                let persisted_target =
                    rustok_rbac::resolve_role_hierarchy_on(&tx, tenant_id, user_id)
                        .await
                        .map_err(super::internal_admin_error)?;
                if [&request_role, &live_role].into_iter().any(|actor_role| {
                    rustok_rbac::require_user_management(
                        actor_id,
                        user_id,
                        actor_role,
                        &target_role,
                    )
                    .is_err()
                }) || rustok_rbac::require_user_management(
                    actor_id,
                    user_id,
                    &live_role,
                    &persisted_target,
                )
                .is_err()
                {
                    return Ok(Vec::new());
                }
                rustok_rbac::is_last_active_super_admin_on(&tx, tenant_id, user_id)
                    .await
                    .map_err(super::internal_admin_error)?
            } else {
                false
            };

            let protected_roles = if !for_invite
                && rustok_rbac::has_artifact_administration_authority(principal, &admitted, &live)
            {
                std::collections::HashSet::new()
            } else {
                let (role_ids, protected_target) =
                    rustok_rbac::artifact_role_delegation_restrictions_on(
                        &tx,
                        tenant_id,
                        target_user_id,
                    )
                    .await
                    .map_err(super::internal_admin_error)?;
                if protected_target {
                    return Ok(Vec::new());
                }
                role_ids
            };
            let mut choices = Vec::new();
            for role in rustok_rbac::load_tenant_roles_overview_on(
                &tx,
                tenant_id,
                None,
                context.locale.as_deref(),
            )
            .await
            .map_err(super::internal_admin_error)?
            {
                let Some(id) = role.id.filter(|id| !id.is_nil()) else {
                    continue;
                };
                if protected_roles.contains(&id)
                    || (last_admin && role.slug != "super_admin")
                    || (for_invite && role.slug == "customer")
                {
                    continue;
                }
                let (builtin, custom) = match parse_requested_role(&role.slug) {
                    Ok(value) => value,
                    Err(AuthAdminMutationError::Validation(_)) => continue,
                    Err(error) => return Err(error),
                };
                let hierarchy_allows = if let Some(slug) = custom {
                    slug == role.slug
                        && request_role != UserRole::Customer
                        && live_role != UserRole::Customer
                } else {
                    // A built-in write requires the actual system row and canonical slug.
                    role.is_system
                        && builtin.to_string() == role.slug
                        && ((target_user_id.is_none() && builtin == UserRole::Customer)
                            || (rustok_rbac::require_request_role_grant(
                                &request_role,
                                &admitted,
                                &builtin,
                            )
                            .is_ok()
                                && rustok_rbac::require_role_assignment(&live_role, &builtin)
                                    .is_ok()))
                };
                if !hierarchy_allows {
                    continue;
                }
                let permissions = role
                    .permissions
                    .iter()
                    .map(|item| item.parse::<Permission>())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(super::internal_admin_error)?;
                if [&admitted, &live].into_iter().all(|ceiling| {
                    rustok_rbac::require_persisted_role_grants(
                        &role.slug,
                        ceiling,
                        permissions.iter().copied(),
                    )
                    .is_ok()
                }) {
                    choices.push(UserRoleChoice {
                        id,
                        slug: role.slug,
                        display_name: role.display_name,
                    });
                }
            }
            Ok(choices)
        }
        .await;
        tx.rollback().await.map_err(super::internal_admin_error)?;
        let roles = roles?;
        if for_invite
            && let Some(policy) = policy
            && !policy
                .is_current(&self.db, tenant_id, &[])
                .await
                .map_err(super::internal_admin_error)?
        {
            return Err(AuthAdminMutationError::Conflict(
                "Invitation policy changed; reload role choices".into(),
            ));
        }
        revalidate().await?;
        Ok(roles)
    }

    async fn user_role<C>(
        &self,
        db: &C,
        tenant_id: Uuid,
        user_id: Uuid,
        availability: Option<&rustok_rbac::PermissionAvailability>,
    ) -> Result<UserRole, AuthAdminMutationError>
    where
        C: ConnectionTrait,
    {
        let mut permissions =
            RbacService::get_user_permissions_authoritative(db, &tenant_id, &user_id)
                .await
                .map_err(super::internal_admin_error)?;
        if let Some(availability) = availability {
            permissions = availability.active_permissions(&permissions);
        }
        rustok_rbac::resolve_role_hierarchy_with_permissions_on(
            db,
            tenant_id,
            user_id,
            &permissions,
        )
        .await
        .map_err(super::super_admin_guard::persistence_error)
    }

    async fn user_role_slug<C>(
        &self,
        db: &C,
        tenant_id: Uuid,
        user_id: Uuid,
    ) -> Result<String, AuthAdminMutationError>
    where
        C: ConnectionTrait,
    {
        rustok_rbac::resolve_persisted_role_slug_on(db, tenant_id, user_id)
            .await
            .map_err(super::super_admin_guard::persistence_error)
    }

    async fn ensure_role_assignment_allowed(
        &self,
        context: &AuthAdminMutationContext,
        requested_role: &UserRole,
    ) -> Result<(), AuthAdminMutationError> {
        let actor_role = self.actor_role(context).await?;
        rustok_rbac::require_role_assignment(&actor_role, requested_role)
            .map_err(map_role_mutation_policy_error)
    }
}

async fn revoke_active_sessions(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    now: DateTime<Utc>,
) -> Result<BulkSessionRevocation, AuthAdminMutationError> {
    let sessions = AuthLifecycleService::revoke_user_sessions_db_with_connection(
        db, tenant_id, user_id, None, now,
    )
    .await
    .map_err(map_lifecycle_error)?;
    let _revoked_oauth_tokens =
        crate::services::oauth_token_service::revoke_user_delegated_tokens_in_tx(
            db, tenant_id, user_id, now,
        )
        .await
        .map_err(super::internal_admin_error)?;
    Ok(sessions)
}

/// All scopes have already been locked and invalidated by the owner.
async fn verify_admin_revocation_settlement(
    tx: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    user_id: Uuid,
    sessions: &BulkSessionRevocation,
) -> Result<(), AuthAdminMutationError> {
    sessions.verify(tx).await.map_err(map_lifecycle_error)?;
    crate::services::oauth_token_service::verify_user_delegated_revocation_settlement(
        tx, tenant_id, user_id,
    )
    .await
    .map_err(super::internal_admin_error)?;
    crate::services::auth_email_change::verify_email_change_cleanup_settlement(
        tx, tenant_id, user_id,
    )
    .await
    .map_err(super::internal_admin_error)?;
    Ok(())
}

async fn publish_committed_user_invalidation(
    cache_service: &CacheService,
    tenant_id: Uuid,
    user_id: Uuid,
    durable_generation: u64,
) {
    RbacService::invalidate_user_rbac_caches(&tenant_id, &user_id).await;
    if let Err(error) =
        publish_user_rbac_invalidation(cache_service, &tenant_id, &user_id, durable_generation)
            .await
    {
        tracing::warn!(
            %error,
            durable_generation,
            %tenant_id,
            %user_id,
            "User administration fast RBAC invalidation fan-out failed; durable generation reconciliation will recover"
        );
        rustok_telemetry::metrics::record_event_error(
            "rbac.permissions.durable_generation.v1",
            "post_commit_fanout",
        );
    }
}

#[async_trait]
impl UserAdminMutationPort for ServerAuthAdminMutationProvider {
    async fn list_user_role_choices(
        &self,
        context: &AuthAdminMutationContext,
        target_user_id: Option<Uuid>,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError> {
        self.authorize_user(
            context,
            &[Permission::USERS_MANAGE],
            "users:manage required to list role destinations",
        )
        .await?;
        self.eligible_user_role_choices(context, RoleChoicePurpose::Account { target_user_id })
            .await
    }

    async fn create_user(
        &self,
        context: &AuthAdminMutationContext,
        command: CreateUserCommand,
    ) -> Result<UserMutationRecord, AuthAdminMutationError> {
        let runtime = self.runtime()?;
        self.authorize_user(
            context,
            &[Permission::USERS_CREATE, Permission::USERS_MANAGE],
            "users:create or users:manage required",
        )
        .await?;

        // A custom role is a direct creation target, not a replacement
        // of a temporary Customer membership.
        let expected_role_id = command.role_target.as_ref().map(|target| target.id);
        if expected_role_id.is_some_and(|id| id.is_nil()) {
            return Err(AuthAdminMutationError::Validation(
                "Role ID must not be nil".to_string(),
            ));
        }
        let (role, custom_slug) = parse_requested_role(
            command
                .role_target
                .as_ref()
                .map_or("customer", |target| target.slug.as_str()),
        )?;
        let status = command
            .status
            .as_deref()
            .map(parse_user_status)
            .transpose()?;

        if custom_slug.is_some()
            || role != UserRole::Customer
            || status
                .as_ref()
                .is_some_and(|value| value != &UserStatus::Active)
        {
            self.authorize_user(
                context,
                &[Permission::USERS_MANAGE],
                "users:manage required to create privileged or disabled users",
            )
            .await?;
        }
        if role != UserRole::Customer {
            self.ensure_role_assignment_allowed(context, &role).await?;
        }

        validate_admin_password(&self.auth_config, &command.password)?;
        let locale = context
            .locale
            .as_deref()
            .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE);
        // Request admission precedes Argon2; persisted grant checks run
        // inside the creation transaction, after hashing.
        let prepared_user = AuthLifecycleService::prepare_new_user(
            &command.email,
            &command.password,
            command.name,
            self.auth_config.min_password_length(),
        )
        .await
        .map_err(map_lifecycle_error)?;
        let privileged = custom_slug.is_some()
            || role != UserRole::Customer
            || status
                .as_ref()
                .is_some_and(|value| value != &UserStatus::Active);
        let required: &[Permission] = if privileged {
            &[Permission::USERS_MANAGE]
        } else {
            &[Permission::USERS_CREATE, Permission::USERS_MANAGE]
        };
        let mut attempt = 1;
        loop {
            // Only insertion/role assignment statement failures can enter this
            // retry. No event has been published, and Argon2 stays outside locks.
            self.authorize_user(
                context,
                required,
                "current user creation permission is required",
            )
            .await?;
            let actor_permissions = self.request_permissions(context)?;
            let request_role = self.actor_role(context).await?;
            let tx = self.prepare_admin_transaction(true).await?;
            let target_slug = custom_slug.clone().unwrap_or_else(|| role.to_string());
            let (_, current_role, current_permissions, credential_deadline, availability) = self
                .lock_user_admin_authority(
                    &tx,
                    context,
                    None,
                    Some(RequestedRoleAuthority {
                        slug: &target_slug,
                        builtin: custom_slug.is_none().then_some(&role),
                        expected_id: expected_role_id,
                    }),
                    required,
                )
                .await?;
            let flex_enabled = Self::allow_user_flex_write(
                availability.as_ref(),
                command.custom_fields.is_some(),
            )?;
            let donor_values = if flex_enabled {
                self.selected_user_flex_port()?
            } else {
                None
            };
            // Re-read the admitted schema after acquiring the live authority
            // on every attempt. Validation and values share the user transaction.
            let prepared = if flex_enabled {
                let schema = Self::admitted_user_flex_schema(&tx, context.tenant_id).await?;
                rustok_auth::user_flex::prepare_create(
                    schema,
                    command.custom_fields.clone(),
                    locale,
                )
                .map_err(map_custom_field_error)?
            } else {
                rustok_auth::user_flex::unchanged()
            };
            let user_result = if let Some(slug) = custom_slug.as_deref() {
                validate_custom_role_grant_on(
                    &tx,
                    context.tenant_id,
                    &request_role,
                    &actor_permissions,
                    slug,
                )
                .await
                .map_err(super::super_admin_guard::persistence_error)?;
                let target_slug = validate_custom_role_grant_on(
                    &tx,
                    context.tenant_id,
                    &current_role,
                    &current_permissions,
                    slug,
                )
                .await
                .map_err(super::super_admin_guard::persistence_error)?;
                AuthLifecycleService::create_user_with_custom_role_in_tx(
                    &tx,
                    context.tenant_id,
                    prepared_user.clone(),
                    &target_slug,
                    status.clone(),
                )
                .await
            } else {
                if role != UserRole::Customer {
                    rustok_rbac::require_role_assignment(&current_role, &role)
                        .map_err(map_role_mutation_policy_error)?;
                }
                for ceiling in [&actor_permissions, &current_permissions] {
                    validate_persisted_role_grant_on(&tx, context.tenant_id, ceiling, &target_slug)
                        .await
                        .map_err(super::super_admin_guard::persistence_error)?;
                }
                AuthLifecycleService::create_user_in_tx(
                    &tx,
                    context.tenant_id,
                    prepared_user.clone(),
                    role.clone(),
                    status.clone(),
                )
                .await
            };
            let mut user = match user_result {
                Ok(user) => user,
                Err(AuthLifecycleError::Internal(crate::error::Error::Database(error))) => {
                    if rustok_core::resilience::retry::rollback_for_transaction_retry(
                        tx, &error, attempt,
                    )
                    .await
                    .map_err(super::internal_admin_error)?
                    {
                        attempt += 1;
                        continue;
                    }
                    return Err(super::internal_admin_error(error));
                }
                Err(error) => {
                    tx.rollback().await.map_err(super::internal_admin_error)?;
                    return Err(map_lifecycle_error(error));
                }
            };

            if let Some(metadata) = prepared.metadata {
                let mut active: users::ActiveModel = user.into();
                active.metadata = Set(metadata);
                user = active
                    .update(&tx)
                    .await
                    .map_err(super::internal_admin_error)?;
            }
            if let (Some(locale), Some(values)) = (
                prepared.locale.as_deref(),
                prepared.localized_values.as_ref(),
            ) {
                rustok_auth::user_flex::persist_in_tx(
                    &tx,
                    donor_values.as_deref(),
                    context.tenant_id,
                    user.id,
                    locale,
                    values,
                )
                .await
                .map_err(map_custom_field_error)?;
            }
            let final_role = if custom_slug.is_some() {
                self.user_role_slug(&tx, context.tenant_id, user.id).await?
            } else {
                role.to_string()
            };
            let tenant_name = self.tenant_name(&tx, context.tenant_id).await?;
            self.publish_admin_event_in_tx(
                &tx,
                context,
                DomainEvent::UserAccountRegistered { user_id: user.id },
            )
            .await?;
            let user = prepared_user
                .verify_creation_settlement(
                    &tx,
                    context.tenant_id,
                    user.id,
                    &status.clone().unwrap_or(UserStatus::Active),
                    &target_slug,
                    None,
                )
                .await
                .map_err(map_lifecycle_error)?;
            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;
            crate::services::auth_lifecycle::commit_auth_transaction(tx, "create_user")
                .await
                .map_err(super::internal_admin_error)?;
            if runtime.settings().features.email_verification {
                spawn_email_verification(&runtime, &self.auth_config, &user, locale).await;
            }
            return Ok(ServerAuthAdminMutationProvider::user_record(
                user,
                final_role,
                tenant_name,
            ));
        }
    }

    async fn update_user(
        &self,
        context: &AuthAdminMutationContext,
        command: UpdateUserCommand,
    ) -> Result<UserMutationRecord, AuthAdminMutationError> {
        let runtime = self.runtime()?;
        let (required, denied): (&[Permission], _) =
            if command.role_target.is_some() || command.status.is_some() {
                (
                    &[Permission::USERS_MANAGE],
                    "users:manage required to change user role or status",
                )
            } else {
                (
                    &[Permission::USERS_UPDATE, Permission::USERS_MANAGE],
                    "users:update or users:manage required",
                )
            };
        self.authorize_user(context, required, denied).await?;
        // Only custom-field patches need a pre-transaction metadata baseline.
        // Do not report absence until the live transaction authorizes the
        // target. Keep the original baseline across statement retries.
        let initial_metadata = if command.custom_fields.is_some() {
            users::Entity::find_by_id(command.id)
                .filter(users::Column::TenantId.eq(context.tenant_id))
                .one(&self.db)
                .await
                .map_err(super::internal_admin_error)?
                .map(|user| user.metadata)
        } else {
            None
        };

        let normalized_email = match command.email.as_deref() {
            Some(email) => Some(rustok_auth::normalize_email(email).map_err(map_auth_input_error)?),
            None => None,
        };
        let normalized_name = match command.name.as_deref() {
            Some(name) => Some(
                rustok_auth::normalize_display_name(Some(name)).map_err(map_auth_input_error)?,
            ),
            None => None,
        };

        let role_target = command.role_target.as_ref();
        if role_target.is_some_and(|target| target.id.is_nil()) {
            return Err(AuthAdminMutationError::Validation(
                "destination role UUID must not be nil".to_string(),
            ));
        }
        let role_slug = role_target.map(|target| target.slug.as_str());
        let requested_role = role_slug.map(parse_user_role).transpose().ok().flatten();
        let requested_custom_slug = match (role_slug, requested_role.as_ref()) {
            (Some(raw), None) => {
                let slug = raw.trim().to_lowercase();
                let valid = (2..=64).contains(&slug.len())
                    && slug
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
                if !valid {
                    return Err(AuthAdminMutationError::Validation(format!(
                        "unsupported user role: {raw}"
                    )));
                }
                Some(slug)
            }
            _ => None,
        };
        let requested_status = command
            .status
            .as_deref()
            .map(parse_user_status)
            .transpose()?;

        let locale = context
            .locale
            .as_deref()
            .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE);
        let custom_fields_updated = command.custom_fields.is_some();
        let password_changed = command.password.is_some();
        // Validate and hash a replacement password before locking the user
        // row: Argon2 is deliberately expensive and must not run while the
        // transaction holds the row lock.
        let new_password_hash = match command.password.as_deref() {
            Some(password) => {
                validate_admin_password(&self.auth_config, password)?;
                Some(
                    hash_password_async(password.to_string())
                        .await
                        .map_err(super::internal_admin_error)?,
                )
            }
            None => None,
        };

        let requested_slug = requested_custom_slug
            .clone()
            .or_else(|| requested_role.as_ref().map(ToString::to_string));
        let mut attempt = 1;
        loop {
            // Keep the original metadata baseline: a retry must not erase
            // the concurrent-patch check. Recompute all locked plans and Flex
            // localized values; the prepared password hash is input only.
            self.authorize_user(
                context,
                required,
                "current user update permission is required",
            )
            .await?;
            let request_role = self.actor_role(context).await?;
            let request_permissions = self.request_permissions(context)?;
            let tx = self.prepare_admin_transaction(true).await?;
            let (locked_user, live_actor_role, live_permissions, credential_deadline, availability) =
                self.lock_user_admin_authority(
                    &tx,
                    context,
                    Some(command.id),
                    requested_slug
                        .as_deref()
                        .map(|slug| RequestedRoleAuthority {
                            slug,
                            builtin: requested_role.as_ref(),
                            expected_id: role_target.map(|target| target.id),
                        }),
                    required,
                )
                .await?;
            let locked_user =
                locked_user.ok_or_else(|| AuthAdminMutationError::NotFound("user".to_string()))?;
            let previous_email = locked_user.email.clone();
            let previous_email_was_verified = locked_user.email_verified_at.is_some();
            let email_changed =
                email_identity_changed(&locked_user.email, normalized_email.as_deref());
            let current_role = self
                .user_role(
                    &tx,
                    context.tenant_id,
                    locked_user.id,
                    availability.as_ref(),
                )
                .await?;
            // Both the original request ceiling and the live hierarchy must
            // authorize the exact target, including profile-only updates.
            for actor_role in [&request_role, &live_actor_role] {
                rustok_rbac::require_user_management(
                    context.actor_id,
                    locked_user.id,
                    actor_role,
                    &current_role,
                )
                .map_err(map_role_mutation_policy_error)?;
            }
            if custom_fields_updated {
                let initial_metadata = initial_metadata.as_ref().ok_or_else(|| {
                    AuthAdminMutationError::Conflict(
                        "user custom fields changed concurrently; retry the update".to_string(),
                    )
                })?;
                ensure_custom_field_snapshot_is_current(
                    initial_metadata,
                    &locked_user.metadata,
                    true,
                )?;
            }
            let donor_values = if custom_fields_updated {
                self.selected_user_flex_port()?
            } else {
                None
            };
            // An unrelated identity/RBAC update never writes or seeds fields.
            // An explicit custom field patch must use the admitted schema.
            let prepared = if custom_fields_updated {
                Self::allow_user_flex_write(availability.as_ref(), true)?;
                let schema = Self::admitted_user_flex_schema(&tx, context.tenant_id).await?;
                rustok_auth::user_flex::prepare_update_in_tx(
                    &tx,
                    donor_values.as_deref(),
                    context.tenant_id,
                    locked_user.id,
                    schema,
                    locale,
                    &locked_user.metadata,
                    command.custom_fields.clone(),
                )
                .await
                .map_err(map_custom_field_error)?
            } else {
                rustok_auth::user_flex::unchanged()
            };
            let user_id = locked_user.id;
            let target_status = locked_user.status.clone();
            let status_changed = status_change_requested(&target_status, requested_status.as_ref());

            let role_mutation_plan: Option<RolePlan> =
                if let Some(requested_role) = requested_role.as_ref() {
                    rustok_rbac::require_role_assignment(&request_role, requested_role)
                        .map_err(map_role_mutation_policy_error)?;
                    for ceiling in [&request_permissions, &live_permissions] {
                        validate_persisted_role_grant_on(
                            &tx,
                            context.tenant_id,
                            ceiling,
                            &requested_role.to_string(),
                        )
                        .await
                        .map_err(super::super_admin_guard::persistence_error)?;
                    }
                    match plan_persisted_user_role_mutation_on(
                        &tx,
                        RbacUserRoleMutationRequest {
                            tenant_id: context.tenant_id,
                            actor_id: context.actor_id,
                            actor_tenant_id: context.tenant_id,
                            actor_role: live_actor_role.clone(),
                            target_user_id: user_id,
                            requested_role: requested_role.clone(),
                            resulting_status: requested_status.clone(),
                        },
                    )
                    .await
                    .map_err(super::super_admin_guard::persistence_error)?
                    {
                        RbacRoleMutationOutcome::Noop => None,
                        RbacRoleMutationOutcome::Apply(plan) => Some(RolePlan::Builtin(plan)),
                    }
                } else if let Some(slug) = requested_custom_slug.as_ref() {
                    validate_custom_role_grant_on(
                        &tx,
                        context.tenant_id,
                        &request_role,
                        &request_permissions,
                        slug,
                    )
                    .await
                    .map_err(super::super_admin_guard::persistence_error)?;
                    plan_persisted_custom_role_assignment_on(
                        &tx,
                        RbacCustomRoleAssignmentRequest {
                            tenant_id: context.tenant_id,
                            actor_id: context.actor_id,
                            actor_tenant_id: context.tenant_id,
                            actor_role: live_actor_role,
                            actor_permissions: live_permissions,
                            target_user_id: user_id,
                            requested_role_slug: slug.clone(),
                            resulting_status: requested_status.clone(),
                        },
                    )
                    .await
                    .map_err(super::super_admin_guard::persistence_error)?
                    .map(RolePlan::Custom)
                } else {
                    None
                };

            let role_history = if role_mutation_plan.is_some() {
                Some(
                    rustok_rbac::RoleAssignmentHistoryCapture::load_on(
                        &tx,
                        context.tenant_id,
                        context.actor_id,
                        user_id,
                    )
                    .await
                    .map_err(super::internal_admin_error)?,
                )
            } else {
                None
            };

            // Compare normalized scalar inputs against locked persistence,
            // not request field presence. Keep explicit name clearing distinct
            // from omission and retain password/Flex mutation semantics.
            let name_changed = display_name_changed(&locked_user.name, normalized_name.as_ref());
            let metadata_changed = prepared
                .metadata
                .as_ref()
                .is_some_and(|metadata| metadata != &locked_user.metadata);
            let user_row_update_requested = user_row_update_requested(
                email_changed,
                name_changed,
                status_changed,
                password_changed,
                metadata_changed,
                prepared.localized_values.is_some(),
            );
            // Use one corroborated transition time for identity/security
            // changes and all credential invalidation in this transaction.
            let revokes_sessions = password_changed || status_changed || email_changed;
            let role_changed = role_mutation_plan.is_some();
            let transition_at = if revokes_sessions || role_changed {
                rustok_auth::application_clock::verified_now(&tx)
                    .await
                    .map_err(super::internal_admin_error)?
            } else {
                Utc::now()
            };
            // Build expected credential authority from the locked predecessor,
            // not from UPDATE RETURNING (SQLite AFTER triggers run later).
            // A compound identity update advances the revision once.
            let mut expected = locked_user.clone();
            if email_changed {
                expected.email = normalized_email.clone().ok_or_else(|| {
                    AuthAdminMutationError::Internal("Missing normalized email".into())
                })?;
                expected.email_verified_at = None;
            }
            if status_changed {
                expected.status = requested_status.clone().ok_or_else(|| {
                    AuthAdminMutationError::Internal("Missing requested account status".into())
                })?;
            }
            if let Some(password_hash) = new_password_hash.as_ref() {
                expected.password_hash = password_hash.clone();
                expected.password_changed_at = Some(
                    crate::services::auth_lifecycle::recovery_persisted_timestamp(
                        &tx,
                        transition_at,
                    )
                    .map_err(map_lifecycle_error)?,
                );
                expected.failed_login_count = 0;
                expected.locked_until = None;
            }
            if expected.email != locked_user.email
                || expected.password_hash != locked_user.password_hash
                || expected.status != locked_user.status
                || (locked_user.email_verified_at.is_some() && expected.email_verified_at.is_none())
            {
                expected.recovery_revision =
                    expected.recovery_revision.checked_add(1).ok_or_else(|| {
                        AuthAdminMutationError::Internal("Recovery revision exhausted".into())
                    })?;
            }
            let mut active: users::ActiveModel = locked_user.clone().into();
            if user_row_update_requested {
                active.updated_at = Set(transition_at.into());
            }
            if email_changed {
                // A different address has not proven mailbox control; never carry
                // the previous address's verification or existing sessions over.
                active.email_verified_at = Set(None);
            }
            if email_changed && let Some(email) = normalized_email.clone() {
                active.email = Set(email);
            }
            if name_changed && let Some(name) = normalized_name.clone() {
                active.name = Set(name);
            }
            if status_changed && let Some(status) = requested_status.as_ref() {
                active.status = Set(status.clone());
            }
            if let Some(password_hash) = new_password_hash.clone() {
                active.set_replacement_password(password_hash, transition_at);
            }
            if metadata_changed && let Some(metadata) = prepared.metadata {
                active.metadata = Set(metadata);
            }

            if requested_role.is_none() && requested_custom_slug.is_none() {
                let effective_requested_status = if status_changed {
                    requested_status.as_ref()
                } else {
                    None
                };
                ensure_active_super_admin_continuity(
                    &tx,
                    context.tenant_id,
                    user_id,
                    None,
                    effective_requested_status,
                    false,
                )
                .await?;
            }
            let user = if user_row_update_requested {
                active.update(&tx).await.map_err(|error| {
                    // The tenant's uniqueness constraint is authoritative;
                    // do not disclose email availability before authorizing
                    // the target under the write fences.
                    if email_changed
                        && matches!(
                            error.sql_err(),
                            Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
                        )
                    {
                        AuthAdminMutationError::Conflict("user email already exists".to_string())
                    } else {
                        super::internal_admin_error(error)
                    }
                })?
            } else {
                locked_user
            };
            match role_mutation_plan.as_ref() {
                Some(RolePlan::Builtin(plan)) => {
                    RbacService::replace_user_role_in_transaction(
                        &tx,
                        &user.id,
                        &context.tenant_id,
                        plan.new_role().clone(),
                    )
                    .await
                    .map_err(super::internal_admin_error)?;
                }
                Some(RolePlan::Custom(plan)) => {
                    replace_persisted_user_role_by_slug_on(
                        &tx,
                        context.tenant_id,
                        user.id,
                        plan.role_slug(),
                    )
                    .await
                    .map_err(super::super_admin_guard::persistence_error)?;
                }
                None => {}
            }
            // All identity transitions, including reactivation, retire old
            // sessions and delegated credentials. Role-only changes retire
            // delegation without signing the user out of first-party sessions.
            let revoked_sessions = if revokes_sessions {
                let receipt =
                    revoke_active_sessions(&tx, context.tenant_id, user.id, transition_at).await?;
                crate::services::auth_email_change::delete_user_email_change_requests_in_tx(
                    &tx,
                    context.tenant_id,
                    user.id,
                )
                .await
                .map_err(super::internal_admin_error)?;
                Some(receipt)
            } else {
                if role_changed {
                    crate::services::oauth_token_service::revoke_user_delegated_tokens_in_tx(
                        &tx,
                        context.tenant_id,
                        user.id,
                        transition_at,
                    )
                    .await
                    .map_err(super::internal_admin_error)?;
                }
                None
            };
            if let (Some(locale), Some(values)) = (
                prepared.locale.as_deref(),
                prepared.localized_values.as_ref(),
            ) {
                rustok_auth::user_flex::persist_in_tx(
                    &tx,
                    donor_values.as_deref(),
                    context.tenant_id,
                    user_id,
                    locale,
                    values,
                )
                .await
                .map_err(map_custom_field_error)?;
            }
            // Finish domain response reads before taking the global recovery
            // watermark. Only fresh outbox writes and the live deadline check
            // follow reservation; no new earlier-ranked domain identity may enter.
            let tenant_name = self.tenant_name(&tx, context.tenant_id).await?;
            // Derive the expected target from the request, not the current
            // projection, which can hide a missing or additional membership.
            let expected_role = requested_role
                .as_ref()
                .map(ToString::to_string)
                .or_else(|| requested_custom_slug.clone());
            let final_role = match expected_role.as_ref() {
                Some(slug) => slug.clone(),
                None => self.user_role_slug(&tx, context.tenant_id, user.id).await?,
            };
            let invalidates_authorization = role_mutation_plan.is_some() || status_changed;
            let durable_generation = if invalidates_authorization {
                let generation = if role_mutation_plan.is_some() {
                    flush_rbac_static_relation_generation(&tx).await
                } else {
                    reserve_rbac_invalidation_generation(&tx).await
                };
                match generation {
                    Ok(generation) => Some(generation),
                    Err(crate::error::Error::Database(error)) => {
                        if rustok_core::resilience::retry::rollback_for_transaction_retry(
                            tx, &error, attempt,
                        )
                        .await
                        .map_err(super::internal_admin_error)?
                        {
                            attempt += 1;
                            continue;
                        }
                        return Err(super::internal_admin_error(error));
                    }
                    Err(error) => {
                        tx.rollback().await.map_err(super::internal_admin_error)?;
                        return Err(super::internal_admin_error(error));
                    }
                }
            } else {
                None
            };

            if let Some(before) = role_history {
                let generation = durable_generation.ok_or_else(|| {
                    AuthAdminMutationError::Internal("Missing role history generation".into())
                })?;
                let destination = role_target.ok_or_else(|| {
                    AuthAdminMutationError::Internal("Missing role history destination".into())
                })?;
                let occurred_at = crate::services::auth_lifecycle::recovery_persisted_timestamp(
                    &tx,
                    transition_at,
                )
                .map_err(map_lifecycle_error)?;
                before
                    .append(destination.id, &final_role, generation, occurred_at)
                    .await
                    .map_err(super::internal_admin_error)?;
            }

            let event_bus = &self.event_bus;

            if let Some(plan) = role_mutation_plan.as_ref() {
                let generation = durable_generation.ok_or_else(|| {
                    AuthAdminMutationError::Internal(
                        "RBAC role mutation did not reserve a durable generation".to_string(),
                    )
                })?;
                if let Some(event) = plan.integration_event(generation)?
                    && let Err(error) = event_bus
                        .publish_contract_in_tx(&tx, plan.tenant_id(), Some(plan.actor_id()), event)
                        .await
                {
                    let rollback_error = tx.rollback().await.err();
                    tracing::error!(
                        %error,
                        ?rollback_error,
                        tenant_id = %context.tenant_id,
                        actor_id = %context.actor_id,
                        user_id = %user.id,
                        "Durable RBAC role mutation event publication failed; user update rolled back"
                    );
                    return Err(AuthAdminMutationError::Internal(
                        "durable RBAC role mutation event is unavailable".to_string(),
                    ));
                }
            }

            if (user_row_update_requested || role_mutation_plan.is_some())
                && let Err(error) = event_bus
                    .publish_in_tx(
                        &tx,
                        context.tenant_id,
                        Some(context.actor_id),
                        DomainEvent::UserUpdated { user_id: user.id },
                    )
                    .await
            {
                let rollback_error = tx.rollback().await.err();
                tracing::error!(
                    %error,
                    ?rollback_error,
                    tenant_id = %context.tenant_id,
                    actor_id = %context.actor_id,
                    user_id = %user.id,
                    "Durable UserUpdated publication failed; user update rolled back"
                );
                return Err(AuthAdminMutationError::Internal(
                    "durable UserUpdated event is unavailable".to_string(),
                ));
            }

            // Only re-read the already locked target; do not acquire a new
            // earlier-ranked identity after the durable generation reservation.
            let user =
                crate::services::auth_lifecycle::verify_recovery_user_settlement(&tx, &expected)
                    .await
                    .map_err(map_lifecycle_error)?;
            if let Some(slug) = expected_role.as_deref() {
                crate::services::auth_lifecycle::verify_exact_role_settlement(
                    &tx,
                    context.tenant_id,
                    user.id,
                    slug,
                    role_target.map(|target| target.id),
                )
                .await
                .map_err(map_lifecycle_error)?;
            }
            if let Some(receipt) = revoked_sessions.as_ref() {
                verify_admin_revocation_settlement(&tx, context.tenant_id, user.id, receipt)
                    .await?;
            } else if role_changed {
                crate::services::oauth_token_service::verify_user_delegated_revocation_settlement(
                    &tx,
                    context.tenant_id,
                    user.id,
                )
                .await
                .map_err(super::internal_admin_error)?;
            }
            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;
            let settlement =
                crate::services::auth_lifecycle::commit_auth_transaction(tx, "update_user").await;
            fence_unconfirmed_user_rbac_commit(
                settlement,
                &context.tenant_id,
                &user.id,
                durable_generation.is_some(),
            )
            .await
            .map_err(super::internal_admin_error)?;
            if let Some(durable_generation) = durable_generation {
                publish_committed_user_invalidation(
                    &self.cache_service,
                    context.tenant_id,
                    user.id,
                    durable_generation,
                )
                .await;
            }
            if should_dispatch_verification_after_admin_update(
                &user,
                runtime.settings().features.email_verification,
                email_changed,
                status_changed,
            ) {
                spawn_email_verification(&runtime, &self.auth_config, &user, locale).await;
            }
            if email_changed && previous_email_was_verified {
                match email_service_from_ctx(&runtime, locale) {
                    Ok(email_service) => {
                        let _task = spawn_email_change_notification_send(
                            &runtime,
                            email_service,
                            previous_email,
                            user.email.clone(),
                        );
                    }
                    Err(_) => tracing::warn!(
                        tenant_id = %context.tenant_id,
                        user_id = %user.id,
                        error_code = "admin_email_change_notification_sender_unavailable",
                        "Could not prepare the previous-mailbox notification after an admin email change"
                    ),
                }
            }
            return Ok(ServerAuthAdminMutationProvider::user_record(
                user,
                final_role,
                tenant_name,
            ));
        }
    }

    async fn delete_user(
        &self,
        context: &AuthAdminMutationContext,
        user_id: Uuid,
    ) -> Result<(), AuthAdminMutationError> {
        let mut attempt = 1;
        loop {
            // Recheck the admitted ceiling, clock, tenant, live credential and
            // locked grants on every retry, not just the target mutation.
            self.authorize_user(
                context,
                &[Permission::USERS_MANAGE],
                "users:manage required",
            )
            .await?;

            let request_role = self.actor_role(context).await?;
            let event_bus = &self.event_bus;
            let tx = self.prepare_admin_transaction(true).await?;
            let (user, live_actor_role, _, credential_deadline, availability) = self
                .lock_user_admin_authority(
                    &tx,
                    context,
                    Some(user_id),
                    None,
                    &[Permission::USERS_MANAGE],
                )
                .await?;
            let user = user.ok_or_else(|| AuthAdminMutationError::NotFound("user".to_string()))?;
            let current_role = self
                .user_role(&tx, context.tenant_id, user.id, availability.as_ref())
                .await?;
            for actor_role in [&request_role, &live_actor_role] {
                rustok_rbac::require_user_management(
                    context.actor_id,
                    user.id,
                    actor_role,
                    &current_role,
                )
                .map_err(map_role_mutation_policy_error)?;
            }
            ensure_active_super_admin_continuity(&tx, context.tenant_id, user.id, None, None, true)
                .await?;
            let mut expected = user.clone();
            if expected.status != UserStatus::Inactive {
                expected.status = UserStatus::Inactive;
                expected.recovery_revision =
                    expected.recovery_revision.checked_add(1).ok_or_else(|| {
                        AuthAdminMutationError::Internal("Recovery revision exhausted".into())
                    })?;
            }
            AuthLifecycleService::deactivate_user_in_tx(&tx, context.tenant_id, user.id)
                .await
                .map_err(map_lifecycle_error)?;
            #[cfg(feature = "mod-profiles")]
            rustok_profiles::redact_profile_for_account_deactivation_in_tx(
                &tx,
                rustok_api::StorageScope::try_from(context.tenant_id)
                    .map_err(super::internal_admin_error)?,
                user.id,
            )
            .await
            .map_err(super::internal_admin_error)?;
            let transition_at = rustok_auth::application_clock::verified_now(&tx)
                .await
                .map_err(super::internal_admin_error)?;
            let revoked_sessions =
                revoke_active_sessions(&tx, context.tenant_id, user.id, transition_at).await?;
            crate::services::auth_email_change::delete_user_email_change_requests_in_tx(
                &tx,
                context.tenant_id,
                user.id,
            )
            .await
            .map_err(super::internal_admin_error)?;
            let durable_generation = match reserve_rbac_invalidation_generation(&tx).await {
                Ok(generation) => generation,
                Err(crate::error::Error::Database(error)) => {
                    // Only the explicitly SQL-only pre-publication boundary is
                    // retryable. Discard every locked fact before a fresh attempt.
                    if rustok_core::resilience::retry::rollback_for_transaction_retry(
                        tx, &error, attempt,
                    )
                    .await
                    .map_err(super::internal_admin_error)?
                    {
                        attempt += 1;
                        continue;
                    }
                    return Err(super::internal_admin_error(error));
                }
                Err(error) => {
                    tx.rollback().await.map_err(super::internal_admin_error)?;
                    return Err(super::internal_admin_error(error));
                }
            };
            if let Err(error) = event_bus
                .publish_in_tx(
                    &tx,
                    context.tenant_id,
                    Some(context.actor_id),
                    DomainEvent::UserDeleted { user_id: user.id },
                )
                .await
            {
                let rollback_error = tx.rollback().await.err();
                tracing::error!(
                    %error,
                    ?rollback_error,
                    tenant_id = %context.tenant_id,
                    user_id = %user.id,
                    "Durable UserDeleted publication failed; account deactivation rolled back"
                );
                return Err(AuthAdminMutationError::Internal(
                    "durable user deletion invalidation is unavailable".to_string(),
                ));
            }
            crate::services::auth_lifecycle::verify_recovery_user_settlement(&tx, &expected)
                .await
                .map_err(map_lifecycle_error)?;
            verify_admin_revocation_settlement(&tx, context.tenant_id, user.id, &revoked_sessions)
                .await?;
            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;
            // Commit errors are never retried, including a lost commit response.
            let settlement =
                crate::services::auth_lifecycle::commit_auth_transaction(tx, "delete_user").await;
            fence_unconfirmed_user_rbac_commit(settlement, &context.tenant_id, &user.id, true)
                .await
                .map_err(super::internal_admin_error)?;
            publish_committed_user_invalidation(
                &self.cache_service,
                context.tenant_id,
                user.id,
                durable_generation,
            )
            .await;
            return Ok(());
        }
    }

    async fn list_invite_role_choices(
        &self,
        context: &AuthAdminMutationContext,
    ) -> Result<Vec<UserRoleChoice>, AuthAdminMutationError> {
        self.authorize_user(
            context,
            &[Permission::USERS_MANAGE],
            "users:manage required to list invitation roles",
        )
        .await?;
        self.eligible_user_role_choices(context, RoleChoicePurpose::Invitation)
            .await
    }

    async fn issue_user_invite(
        &self,
        context: &AuthAdminMutationContext,
        command: IssueUserInviteCommand,
    ) -> Result<IssuedUserInviteResult, AuthAdminMutationError> {
        let runtime = self.runtime()?;
        if !runtime.settings().features.invites_enabled {
            return Err(AuthAdminMutationError::Forbidden(
                "User invitations are disabled".to_string(),
            ));
        }

        // Preserve the authenticated request's ceiling even if persisted
        // authority has expanded since this request was admitted.
        let mut attempt = 1;
        loop {
            // A discarded attempt never publishes its token or ledger identity.
            let request_permissions = self.request_permissions(context)?;
            let request_role = self.actor_role(context).await?;
            let (role, custom_slug) = parse_requested_role(command.requested_role()?)?;
            let target_slug = custom_slug.clone().unwrap_or_else(|| role.to_string());
            if command
                .role_target
                .as_ref()
                .is_some_and(|target| target.slug != target_slug)
            {
                return Err(AuthAdminMutationError::Validation(
                    "Invitation role target must use its canonical slug".into(),
                ));
            }
            if !issuer_may_issue_invite(&request_permissions, &role, custom_slug.is_some()) {
                return Err(AuthAdminMutationError::Forbidden(
                    "current invitation permission is required".to_string(),
                ));
            }

            let email = rustok_auth::normalize_email(&command.email)
                .map_err(|error| AuthAdminMutationError::Validation(error.to_string()))?;
            let tx = self.prepare_admin_transaction(true).await?;
            let delegated_app = self.lock_admin_oauth_apps(&tx, context, None).await?.1;
            // Membership and account-status writers serialize on this user
            // fence. Do not issue a durable invitation for a removed, disabled
            // or demoted actor based solely on a stale request snapshot.
            let issuer = AuthLifecycleService::lock_user_for_mutation(
                &tx,
                context.tenant_id,
                context.actor_id,
            )
            .await
            .map_err(super::internal_admin_error)?
            .filter(|user| {
                is_eligible_invite_issuer(user, runtime.settings().features.email_verification)
            })
            .ok_or_else(|| {
                AuthAdminMutationError::Forbidden(
                    "eligible invitation issuer is required".to_string(),
                )
            })?;
            let credential_deadline = self
                .lock_user_admin_credential(&tx, context, &issuer, delegated_app.as_ref())
                .await?;
            let (module_policy_binding, availability) =
                crate::services::rbac_module_availability::lock_invite_module_policy(
                    &self.db,
                    &tx,
                    self.invite_registry.as_ref(),
                    context.tenant_id,
                )
                .await
                .map_err(super::internal_admin_error)?;
            let membership_revision = rustok_rbac::read_user_membership_revision_on(
                &tx,
                context.tenant_id,
                context.actor_id,
            )
            .await
            .map_err(super::internal_admin_error)?;
            if custom_slug.is_none() {
                rustok_rbac::RbacRoleAssignmentDbWriter::ensure_builtin_role_definition_on(
                    &tx,
                    context.tenant_id,
                    &role,
                )
                .await
                .map_err(super::internal_admin_error)?;
            }
            let role_binding = rustok_rbac::lock_invite_role_grant_binding_on(
                &tx,
                context.tenant_id,
                context.actor_id,
                &target_slug,
            )
            .await
            .map_err(super::internal_admin_error)?
            .ok_or_else(|| AuthAdminMutationError::NotFound("invitation role".to_string()))?;
            if command
                .role_target
                .as_ref()
                .is_some_and(|target| target.id != role_binding.target_role_id())
            {
                return Err(AuthAdminMutationError::Conflict(
                    "Invitation role changed; reopen the invitation form".into(),
                ));
            }
            let mut persisted_permissions = RbacService::get_user_permissions_authoritative(
                &tx,
                &context.tenant_id,
                &context.actor_id,
            )
            .await
            .map_err(super::internal_admin_error)?;
            if let Some(availability) = availability {
                persisted_permissions = availability.active_permissions(&persisted_permissions);
            }
            let persisted_permissions =
                scope_live_admin_permissions(context, persisted_permissions)?;
            let persisted_role = rustok_rbac::resolve_role_hierarchy_with_permissions_on(
                &tx,
                context.tenant_id,
                context.actor_id,
                &persisted_permissions,
            )
            .await
            .map_err(super::super_admin_guard::persistence_error)?;
            if !issuer_may_issue_invite(&persisted_permissions, &role, custom_slug.is_some()) {
                return Err(AuthAdminMutationError::Forbidden(
                    "current invitation permission is required".to_string(),
                ));
            }

            // Both views must independently authorize the exact target grants.
            // A newly granted permission must not expand an older request and
            // an older request must not retain a permission already removed.
            validate_invite_role_grant_on(
                &tx,
                context.tenant_id,
                &request_role,
                &request_permissions,
                &role,
                custom_slug.as_deref(),
            )
            .await
            .map_err(super::super_admin_guard::persistence_error)?;
            let ledger_role = validate_invite_role_grant_on(
                &tx,
                context.tenant_id,
                &persisted_role,
                &persisted_permissions,
                &role,
                custom_slug.as_deref(),
            )
            .await
            .map_err(super::super_admin_guard::persistence_error)?;

            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;
            // Start the signed lifetime after account and delegation checks.
            let now = rustok_auth::application_clock::verified_now(&tx)
                .await
                .map_err(super::internal_admin_error)?;
            let token = crate::auth::encode_invite_token(
                &self.auth_config,
                context.tenant_id,
                &email,
                role.clone(),
                custom_slug.clone(),
                INVITE_TOKEN_TTL_SECS,
            )
            .map_err(super::internal_admin_error)?;
            let expires_at = invite_expiration_from_token(&self.auth_config, &token)?;

            let expected = auth_invites::Model {
                id: Uuid::new_v4(),
                tenant_id: context.tenant_id,
                token_hash: invite_token_hash(&token),
                email: email.clone(),
                role: ledger_role,
                issued_by: Some(context.actor_id),
                issuer_recovery_revision: Some(issuer.recovery_revision),
                issuer_membership_revision: Some(membership_revision),
                role_grant_binding: Some(role_binding.into_ledger_value()),
                module_policy_binding: Some(module_policy_binding),
                expires_at: expires_at.into(),
                revoked_at: None,
                created_at: crate::services::auth_lifecycle::recovery_persisted_timestamp(&tx, now)
                    .map_err(map_lifecycle_error)?,
            };
            let active: auth_invites::ActiveModel = expected.clone().into();
            if let Err(error) = active.insert(&tx).await {
                retry_invite_statement(tx, error, attempt).await?;
                attempt += 1;
                continue;
            }

            self.publish_admin_event_in_tx(
                &tx,
                context,
                DomainEvent::UserInviteIssued {
                    invite_id: expected.id,
                    issued_by: Some(context.actor_id),
                },
            )
            .await?;
            verify_admin_invite_settlement(&tx, &expected).await?;
            let final_now = rustok_auth::application_clock::verified_now(&tx)
                .await
                .map_err(super::internal_admin_error)?;
            if final_now >= expires_at {
                tx.rollback().await.map_err(super::internal_admin_error)?;
                return Err(AuthAdminMutationError::Validation(
                    "Invite expired before issuance".to_string(),
                ));
            }
            // Do not publish an invitation signed by a key that became unusable
            // while the ledger and outbox writes were waiting.
            invite_expiration_from_token(&self.auth_config, &token)?;
            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;
            crate::services::auth_lifecycle::commit_auth_transaction(tx, "issue_user_invite")
                .await
                .map_err(super::internal_admin_error)?;

            return Ok(IssuedUserInviteResult {
                invite: invite_record(expected, UserInviteStatus::Issued),
                token,
            });
        }
    }

    async fn list_user_invites(
        &self,
        context: &AuthAdminMutationContext,
        query: UserInviteLedgerQuery,
    ) -> Result<UserInviteLedgerPage, AuthAdminMutationError> {
        self.authorize_user(
            context,
            &[Permission::USERS_LIST, Permission::USERS_MANAGE],
            "users:list or users:manage required",
        )
        .await?;

        let revalidate = || async {
            crate::services::rbac_request_scope::ensure_scope_authority(
                Some(&self.db),
                &context.tenant_id,
                &context.actor_id,
            )
            .await
            .map_err(|_| AuthAdminMutationError::Unauthorized)
        };
        revalidate().await?;
        // Single clock observation per page. Do not advance the credential
        // clock's durable admission floor on this display-only request.
        let observed_at =
            rustok_auth::application_clock::local_now().map_err(super::internal_admin_error)?;
        let tx = match self.db.get_database_backend() {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(
                        Some(sea_orm::IsolationLevel::RepeatableRead),
                        Some(sea_orm::AccessMode::ReadOnly),
                    )
                    .await
            }
            _ => self.db.begin().await,
        }
        .map_err(super::internal_admin_error)?;
        let page = read_invite_ledger(&tx, context.tenant_id, query, observed_at).await;
        tx.rollback().await.map_err(super::internal_admin_error)?;
        revalidate().await?;
        page
    }

    async fn revoke_user_invite(
        &self,
        context: &AuthAdminMutationContext,
        invite_id: Uuid,
    ) -> Result<UserInviteRecord, AuthAdminMutationError> {
        let mut attempt = 1;
        loop {
            // Recheck the request ceiling, credential and receipt on retry.
            self.authorize_user(
                context,
                &[Permission::USERS_MANAGE],
                "users:manage required",
            )
            .await?;

            // Acquire the active tenant and any delegated OAuth app fence before
            // the acceptance-compatible actor -> invite -> policy -> roles order.
            // Revoking an invite does not require its original issuer or
            // destination role to remain valid.
            let tx = self.prepare_admin_transaction(true).await?;
            let delegated_app = self.lock_admin_oauth_apps(&tx, context, None).await?.1;
            let actor = AuthLifecycleService::lock_user_for_mutation(
                &tx,
                context.tenant_id,
                context.actor_id,
            )
            .await
            .map_err(super::internal_admin_error)?
            .filter(|actor| actor.is_active())
            .ok_or_else(|| {
                AuthAdminMutationError::Forbidden(
                    "active invitation administrator is required".to_string(),
                )
            })?;
            let credential_deadline = self
                .lock_user_admin_credential(&tx, context, &actor, delegated_app.as_ref())
                .await?;
            let invite =
                match lock_invite_for_mutation(&tx, context.tenant_id, InviteLookup::Id(invite_id))
                    .await
                {
                    Ok(invite) => invite,
                    Err(error) => {
                        retry_invite_statement(tx, error, attempt).await?;
                        attempt += 1;
                        continue;
                    }
                };

            // The request ceiling was checked above. Independently re-read
            // live persisted authority under the mutation fences, including
            // for idempotent retries and accepted-invite conflicts.
            let (_, availability) =
                crate::services::rbac_module_availability::lock_invite_module_policy(
                    &self.db,
                    &tx,
                    self.invite_registry.as_ref(),
                    context.tenant_id,
                )
                .await
                .map_err(super::internal_admin_error)?;
            rustok_rbac::lock_actor_role_grants_on(&tx, context.tenant_id, context.actor_id)
                .await
                .map_err(super::internal_admin_error)?;
            let mut permissions = RbacService::get_user_permissions_authoritative(
                &tx,
                &context.tenant_id,
                &context.actor_id,
            )
            .await
            .map_err(super::internal_admin_error)?;
            if let Some(availability) = availability {
                permissions = availability.active_permissions(&permissions);
            }
            let permissions = scope_live_admin_permissions(context, permissions)?;
            if !rustok_rbac::has_effective_permission_in_set(
                &permissions,
                &Permission::USERS_MANAGE,
            ) {
                return Err(AuthAdminMutationError::Forbidden(
                    "current users:manage required".to_string(),
                ));
            }

            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;

            // Do not disclose whether the invite exists to an actor whose
            // current permission was removed after request admission.
            let invite = invite
                .ok_or_else(|| AuthAdminMutationError::NotFound("user invite".to_string()))?;

            // The same ledger lock serializes with acceptance: a committed
            // revocation prevents acceptance, and an accepted invite cannot
            // emit a subsequent revocation event.
            if invite.revoked_at.is_some() {
                self.ensure_admin_settlement(&tx, context, credential_deadline)
                    .await?;
                crate::services::auth_lifecycle::commit_auth_transaction(tx, "revoke_user_invite")
                    .await
                    .map_err(super::internal_admin_error)?;
                return Ok(invite_record(invite, UserInviteStatus::Revoked));
            }

            if let Err(error) =
                crate::services::auth_invite::fence_invite_receipt(&tx, &invite.token_hash).await
            {
                retry_invite_statement(tx, error, attempt).await?;
                attempt += 1;
                continue;
            }
            let consumed = match auth_invite_consumptions::Entity::find()
                .filter(auth_invite_consumptions::Column::TenantId.eq(context.tenant_id))
                .filter(auth_invite_consumptions::Column::TokenHash.eq(&invite.token_hash))
                .one(&tx)
                .await
            {
                Ok(consumed) => consumed,
                Err(error) => {
                    retry_invite_statement(tx, error, attempt).await?;
                    attempt += 1;
                    continue;
                }
            };
            if consumed.is_some() {
                tx.rollback().await.map_err(super::internal_admin_error)?;
                return Err(AuthAdminMutationError::Conflict(
                    "user invite has already been accepted".to_string(),
                ));
            }

            let mut expected = invite;
            let now = rustok_auth::application_clock::verified_now(&tx)
                .await
                .map_err(super::internal_admin_error)?;
            let revoked_at =
                crate::services::auth_lifecycle::recovery_persisted_timestamp(&tx, now)
                    .map_err(map_lifecycle_error)?;
            let mut active: auth_invites::ActiveModel = expected.clone().into();
            active.revoked_at = Set(Some(revoked_at));
            expected.revoked_at = Some(revoked_at);
            if let Err(error) = active.update(&tx).await {
                retry_invite_statement(tx, error, attempt).await?;
                attempt += 1;
                continue;
            }

            self.publish_admin_event_in_tx(
                &tx,
                context,
                DomainEvent::UserInviteRevoked {
                    invite_id: expected.id,
                    revoked_by: Some(context.actor_id),
                },
            )
            .await?;
            verify_admin_invite_settlement(&tx, &expected).await?;
            self.ensure_admin_settlement(&tx, context, credential_deadline)
                .await?;
            crate::services::auth_lifecycle::commit_auth_transaction(tx, "revoke_user_invite")
                .await
                .map_err(super::internal_admin_error)?;

            return Ok(invite_record(expected, UserInviteStatus::Revoked));
        }
    }
}

fn should_dispatch_verification_after_admin_update(
    user: &users::Model,
    email_verification_enabled: bool,
    email_changed: bool,
    status_changed: bool,
) -> bool {
    email_verification_enabled
        && user.is_active()
        && !user.is_email_verified()
        && (email_changed || status_changed)
}

#[cfg(test)]
mod tests {
    use super::{
        INVITE_TOKEN_TTL_SECS, email_identity_changed, ensure_custom_field_snapshot_is_current,
        invite_expiration_from_token, map_role_mutation_policy_error, parse_user_role,
        parse_user_status, should_dispatch_verification_after_admin_update,
        status_change_requested,
    };
    use crate::services::event_bus::outbox_test_context;
    use chrono::{DateTime, Utc};
    use rustok_auth::AuthAdminMutationError;
    use rustok_core::{UserRole, UserStatus};
    use rustok_rbac::RbacRoleMutationPolicyError;

    #[tokio::test]
    async fn invite_retry_does_not_replay_synthetic_sqlstate_and_rolls_back() {
        use sea_orm::{ConnectionTrait, TransactionTrait};
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE invite_retry_probe (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        tx.execute_unprepared("INSERT INTO invite_retry_probe VALUES (1)")
            .await
            .unwrap();
        assert!(
            super::retry_invite_statement(tx, sea_orm::DbErr::Custom("55P03".into()), 1,)
                .await
                .is_err()
        );
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS cnt FROM invite_retry_probe",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "cnt").unwrap(), 0);
    }

    #[tokio::test]
    async fn custom_role_provisioning_requires_live_actor_and_assigns_only_target() {
        use crate::models::_entities::{permissions, role_permissions, roles, user_roles};
        use crate::models::{tenants, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::Permission;
        use rustok_auth::{
            AuthAdminMutationContext, CreateUserCommand, UpdateUserCommand, UserAdminMutationPort,
        };
        use rustok_migrations::SqliteTestMigrator;
        use rustok_outbox::entity as sys_events;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{
            ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait,
            QueryFilter, Set, TransactionTrait,
        };
        use uuid::Uuid;

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "custom-admin-provisioning")
            .insert(&db)
            .await
            .unwrap();
        let actor = users::ActiveModel::new(tenant.id, "admin@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let mut actor_active: users::ActiveModel = actor.clone().into();
        actor_active.email_verified_at = Set(Some(chrono::Utc::now().into()));
        let actor = actor_active.update(&db).await.unwrap();
        let target_role = roles::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            name: Set("Content editor".to_string()),
            slug: Set("content_editor".to_string()),
            description: Set(None),
            is_system: Set(false),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let second_role = roles::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            name: Set("Content moderator".to_string()),
            slug: Set("content_moderator".to_string()),
            description: Set(None),
            is_system: Set(false),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let restricted_role = roles::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            name: Set("Tenant settings".to_string()),
            slug: Set("tenant_settings".to_string()),
            description: Set(None),
            is_system: Set(false),
            created_at: Set(chrono::Utc::now().into()),
            updated_at: Set(chrono::Utc::now().into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let mut settings = crate::common::settings::RustokSettings::default();
        settings.features.email_verification = true;
        let runtime = outbox_test_context(db.clone(), settings);
        let provider = std::sync::Arc::new(super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        ));
        let guarded = crate::services::user_admin_guard::GuardedUserAdminMutationProvider::new(
            provider.clone(),
        );
        let context = AuthAdminMutationContext {
            actor_id: actor.id,
            tenant_id: tenant.id,
            request_id: None,
            locale: Some("en".to_string()),
            principal_kind: Some(rustok_api::AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        };
        let scope = || {
            RbacRequestScope::new(
                tenant.id,
                actor.id,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            )
        };
        let command = || CreateUserCommand {
            email: "editor@example.test".to_string(),
            password: "Password123!Strong".to_string(),
            name: None,
            role_target: Some(rustok_auth::UserRoleTarget {
                id: target_role.id,
                slug: target_role.slug.clone(),
            }),
            status: None,
            custom_fields: None,
        };
        // A stale request with users:manage cannot replace persisted grants.
        let denied = with_rbac_request_scope(Some(scope()), async {
            provider.create_user(&context, command()).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "editor@example.test")
                .await
                .unwrap()
                .is_none()
        );

        let tx = db.begin().await.unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &tx,
            tenant.id,
            actor.id,
            UserRole::Admin,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let settings_grant = permissions::Entity::find()
            .filter(permissions::Column::TenantId.eq(tenant.id))
            .filter(
                permissions::Column::Resource.eq(Permission::SETTINGS_MANAGE.resource.to_string()),
            )
            .filter(permissions::Column::Action.eq(Permission::SETTINGS_MANAGE.action.to_string()))
            .one(&db)
            .await
            .unwrap()
            .expect("the built-in admin grants settings:manage");
        role_permissions::ActiveModel {
            id: Set(Uuid::new_v4()),
            role_id: Set(restricted_role.id),
            permission_id: Set(settings_grant.id),
        }
        .insert(&db)
        .await
        .unwrap();
        let definitions_before = roles::Entity::find().count(&db).await.unwrap();
        let memberships_before = user_roles::Entity::find().count(&db).await.unwrap();
        let choices = with_rbac_request_scope(Some(scope()), async {
            guarded.list_user_role_choices(&context, None).await
        })
        .await
        .expect("guarded role choices delegate to the tenant owner");
        for role in [&target_role, &second_role] {
            assert!(
                choices
                    .iter()
                    .any(|choice| choice.id == role.id && choice.slug == role.slug)
            );
        }
        assert!(!choices.iter().any(|choice| {
            choice.id == restricted_role.id
                || choice.slug == "admin"
                || choice.slug == "super_admin"
        }));
        let wider_scope = RbacRequestScope::new(
            tenant.id,
            actor.id,
            vec![Permission::USERS_MANAGE, Permission::SETTINGS_MANAGE],
            UserRole::Admin,
        );
        let wider_choices = with_rbac_request_scope(Some(wider_scope), async {
            guarded.list_user_role_choices(&context, None).await
        })
        .await
        .unwrap();
        assert!(
            wider_choices
                .iter()
                .any(|choice| choice.id == restricted_role.id)
        );
        let invite_choices = with_rbac_request_scope(Some(scope()), async {
            guarded.list_invite_role_choices(&context).await
        })
        .await
        .unwrap();
        assert!(
            invite_choices
                .iter()
                .any(|choice| choice.id == target_role.id && choice.slug == target_role.slug)
        );
        assert!(!invite_choices.iter().any(|choice| {
            choice.id == restricted_role.id
                || matches!(choice.slug.as_str(), "customer" | "admin" | "super_admin")
        }));
        let create_only = RbacRequestScope::new(
            tenant.id,
            actor.id,
            vec![Permission::USERS_CREATE],
            UserRole::Admin,
        );
        let denied = with_rbac_request_scope(Some(create_only), async {
            guarded.list_invite_role_choices(&context).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));

        assert_eq!(
            roles::Entity::find().count(&db).await.unwrap(),
            definitions_before
        );
        assert_eq!(
            user_roles::Entity::find().count(&db).await.unwrap(),
            memberships_before
        );
        let preview_target = users::ActiveModel::new(tenant.id, "preview@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let role_count_before = user_roles::Entity::find().count(&db).await.unwrap();
        let preview = with_rbac_request_scope(Some(scope()), async {
            guarded
                .list_user_role_choices(&context, Some(preview_target.id))
                .await
        })
        .await
        .unwrap();
        assert!(preview.iter().any(|choice| choice.id == second_role.id));
        assert!(
            !preview
                .iter()
                .any(|choice| choice.slug == "admin" || choice.slug == "super_admin")
        );
        assert_eq!(
            user_roles::Entity::find().count(&db).await.unwrap(),
            role_count_before
        );
        let self_choices = with_rbac_request_scope(Some(scope()), async {
            guarded
                .list_user_role_choices(&context, Some(actor.id))
                .await
        })
        .await
        .unwrap();
        assert!(self_choices.is_empty());
        let read_only_scope = RbacRequestScope::new(
            tenant.id,
            actor.id,
            vec![Permission::USERS_READ],
            UserRole::Admin,
        );
        let denied = with_rbac_request_scope(Some(read_only_scope), async {
            guarded.list_user_role_choices(&context, None).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));

        // A choice is tied to the role UUID that was displayed, not just
        // to a slug an operator could encounter again after replacement.
        let stale_invite = with_rbac_request_scope(Some(scope()), async {
            guarded
                .issue_user_invite(
                    &context,
                    rustok_auth::IssueUserInviteCommand {
                        email: "invitee@example.test".into(),
                        role: None,
                        role_target: Some(rustok_auth::UserRoleTarget {
                            id: second_role.id,
                            slug: target_role.slug.clone(),
                        }),
                    },
                )
                .await
        })
        .await;
        assert!(matches!(
            stale_invite,
            Err(AuthAdminMutationError::Conflict(_))
        ));
        assert_eq!(
            crate::models::auth_invites::Entity::find()
                .filter(crate::models::auth_invites::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            0,
        );

        let mut mismatched_role = command();
        mismatched_role.role_target = Some(rustok_auth::UserRoleTarget {
            id: second_role.id,
            slug: target_role.slug.clone(),
        });
        let rejected = with_rbac_request_scope(Some(scope()), async {
            provider.create_user(&context, mismatched_role).await
        })
        .await;
        assert!(matches!(rejected, Err(AuthAdminMutationError::Conflict(_))));
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "editor@example.test")
                .await
                .unwrap()
                .is_none()
        );

        // A successful role INSERT that loses its membership must not
        // commit a roleless account or its registration event.
        db.execute_unprepared(
            "CREATE TRIGGER creation_membership_fault AFTER INSERT ON user_roles
             BEGIN DELETE FROM user_roles WHERE id = NEW.id; END",
        )
        .await
        .unwrap();
        let failed = with_rbac_request_scope(Some(scope()), async {
            provider.create_user(&context, command()).await
        })
        .await;
        assert!(failed.is_err());
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "editor@example.test")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .filter(sys_events::Column::EventType.eq("user.account_registered"))
                .count(&db)
                .await
                .unwrap(),
            0
        );
        db.execute_unprepared("DROP TRIGGER creation_membership_fault")
            .await
            .unwrap();
        let email_metrics_before_create = crate::services::email::email_delivery_metrics_snapshot();
        let created = with_rbac_request_scope(Some(scope()), async {
            provider.create_user(&context, command()).await
        })
        .await
        .unwrap();
        crate::services::email::drain_auth_email_tasks(&runtime).await;
        let email_metrics_after_create = crate::services::email::email_delivery_metrics_snapshot();
        assert!(
            email_metrics_after_create.skipped_total > email_metrics_before_create.skipped_total,
            "admin-created unverified users must dispatch an email verification message"
        );
        assert_eq!(created.role, target_role.slug);
        let memberships = user_roles::Entity::find()
            .filter(user_roles::Column::UserId.eq(created.id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(memberships.len(), 1);
        assert_eq!(memberships[0].role_id, target_role.id);
        let registration_events = sys_events::Entity::find()
            .filter(sys_events::Column::TenantId.eq(tenant.id))
            .filter(sys_events::Column::EventType.eq("user.account_registered"))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(
            registration_events.len(),
            1,
            "admin-created accounts must publish exactly one registration event"
        );
        assert!(
            roles::Entity::find()
                .filter(roles::Column::TenantId.eq(tenant.id))
                .filter(roles::Column::Slug.eq("customer"))
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
        let tx = db.begin().await.unwrap();
        assert_eq!(
            rustok_rbac::read_user_membership_revision_on(&tx, tenant.id, created.id)
                .await
                .unwrap(),
            1
        );
        tx.rollback().await.unwrap();

        let stale = with_rbac_request_scope(Some(scope()), async {
            provider
                .update_user(
                    &context,
                    UpdateUserCommand {
                        id: created.id,
                        email: None,
                        password: None,
                        name: None,
                        role_target: Some(rustok_auth::UserRoleTarget {
                            id: target_role.id,
                            slug: second_role.slug.clone(),
                        }),
                        status: None,
                        custom_fields: None,
                    },
                )
                .await
        })
        .await;
        assert!(matches!(stale, Err(AuthAdminMutationError::Conflict(_))));
        let retained = user_roles::Entity::find()
            .filter(user_roles::Column::UserId.eq(created.id))
            .one(&db)
            .await
            .unwrap()
            .expect("original assignment retained");
        assert_eq!(retained.role_id, target_role.id);
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            1,
        );

        let updated = with_rbac_request_scope(Some(scope()), async {
            provider
                .update_user(
                    &context,
                    UpdateUserCommand {
                        id: created.id,
                        email: None,
                        password: None,
                        name: None,
                        role_target: Some(rustok_auth::UserRoleTarget {
                            id: second_role.id,
                            slug: second_role.slug.clone(),
                        }),
                        status: None,
                        custom_fields: None,
                    },
                )
                .await
        })
        .await
        .expect("custom role replacement must not use the built-in role event contract");
        assert_eq!(updated.role, second_role.slug);
        let updated_memberships = user_roles::Entity::find()
            .filter(user_roles::Column::UserId.eq(created.id))
            .all(&db)
            .await
            .unwrap();
        assert_eq!(updated_memberships.len(), 1);
        assert_eq!(updated_memberships[0].role_id, second_role.id);
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .count(&db)
                .await
                .unwrap(),
            2,
            "custom role replacement must publish UserUpdated without a built-in-only RBAC event"
        );

        let created_user = users::Entity::find_by_id(created.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(created_user.email_verified_at.is_none());
        let mut verified_user: users::ActiveModel = created_user.into();
        verified_user.email_verified_at = Set(Some(chrono::Utc::now().into()));
        verified_user.update(&db).await.unwrap();

        let email_metrics_before_change = crate::services::email::email_delivery_metrics_snapshot();
        let email_updated = with_rbac_request_scope(Some(scope()), async {
            provider
                .update_user(
                    &context,
                    UpdateUserCommand {
                        id: created.id,
                        email: Some("editor-updated@example.test".to_string()),
                        password: None,
                        name: None,
                        role_target: None,
                        status: None,
                        custom_fields: None,
                    },
                )
                .await
        })
        .await
        .unwrap();
        assert_eq!(email_updated.email, "editor-updated@example.test");
        crate::services::email::drain_auth_email_tasks(&runtime).await;
        let email_metrics_after_change = crate::services::email::email_delivery_metrics_snapshot();
        assert!(
            email_metrics_after_change.skipped_total
                >= email_metrics_before_change.skipped_total + 2,
            "admin email changes must send a new verification and notify the previously verified address"
        );
        let persisted_email_change = users::Entity::find_by_id(created.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        // An inactive account must wait until activation before receiving a challenge.
        let mut inactive_command = command();
        inactive_command.email = "pending-activation@example.test".to_string();
        inactive_command.status = Some("inactive".to_string());
        let pending = with_rbac_request_scope(Some(scope()), async {
            provider.create_user(&context, inactive_command).await
        })
        .await
        .expect("inactive admin-created account");
        let pending_user = users::Entity::find_by_id(pending.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !should_dispatch_verification_after_admin_update(&pending_user, true, false, false),
            "inactive users must not receive verification challenges"
        );

        let stale_session = crate::models::sessions::ActiveModel::new(
            tenant.id,
            pending.id,
            "stale-session-before-reactivation".to_string(),
            Utc::now() + chrono::Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .expect("legacy session retained during inactivity");
        let activated = with_rbac_request_scope(Some(scope()), async {
            provider
                .update_user(
                    &context,
                    UpdateUserCommand {
                        id: pending.id,
                        email: None,
                        password: None,
                        name: None,
                        role_target: None,
                        status: Some("active".to_string()),
                        custom_fields: None,
                    },
                )
                .await
        })
        .await
        .expect("activate unverified account");
        let activated_user = users::Entity::find_by_id(activated.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let revoked = crate::models::sessions::Entity::find_by_id(stale_session.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(
            revoked.revoked_at.is_some(),
            "reactivation must retire an old direct session"
        );
        assert_eq!(activated_user.status, UserStatus::Active);
        assert!(activated_user.email_verified_at.is_none());
        assert!(
            should_dispatch_verification_after_admin_update(&activated_user, true, false, true),
            "activation must dispatch verification for an unverified account"
        );
        crate::services::email::drain_auth_email_tasks(&runtime).await;

        assert!(persisted_email_change.email_verified_at.is_none());

        users::ActiveModel {
            id: Set(actor.id),
            status: Set(UserStatus::Inactive),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let denied = with_rbac_request_scope(Some(scope()), async {
            let mut command = command();
            command.email = "inactive-actor@example.test".to_string();
            provider.create_user(&context, command).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "inactive-actor@example.test")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn stale_user_admin_snapshot_cannot_create_update_or_delete() {
        use crate::models::{tenants, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::{AuthPrincipalKind, Permission};
        use rustok_auth::{
            AuthAdminMutationContext, CreateUserCommand, UpdateUserCommand, UserAdminMutationPort,
        };
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait, Set, TransactionTrait};
        use uuid::Uuid;

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "stale-user-admin")
            .insert(&db)
            .await
            .unwrap();
        let actor = users::ActiveModel::new(tenant.id, "actor@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let target = users::ActiveModel::new(tenant.id, "target@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &tx,
            tenant.id,
            actor.id,
            UserRole::Admin,
        )
        .await
        .unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &tx,
            tenant.id,
            target.id,
            UserRole::Customer,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let runtime = outbox_test_context(db.clone(), Default::default());
        let provider = std::sync::Arc::new(super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        ));
        let context = AuthAdminMutationContext {
            actor_id: actor.id,
            tenant_id: tenant.id,
            request_id: None,
            locale: Some("en".to_string()),
            principal_kind: Some(AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        };
        let scope = || {
            RbacRequestScope::new(
                tenant.id,
                actor.id,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            )
        };
        let create = |email: &str| CreateUserCommand {
            email: email.to_string(),
            password: "Password123!Strong".to_string(),
            name: None,
            role_target: None,
            status: None,
            custom_fields: None,
        };
        let creator_scope = RbacRequestScope::new(
            tenant.id,
            actor.id,
            vec![Permission::USERS_CREATE],
            UserRole::Admin,
        );
        let guarded = crate::services::user_admin_guard::GuardedUserAdminMutationProvider::new(
            provider.clone(),
        );
        let (choices, created) = with_rbac_request_scope(Some(creator_scope), async {
            let choices = guarded.list_user_role_choices(&context, None).await;
            let created = guarded
                .create_user(&context, create("allowed@example.test"))
                .await;
            (choices, created)
        })
        .await;
        assert!(matches!(choices, Err(AuthAdminMutationError::Forbidden(_))));
        assert_eq!(created.unwrap().role, "customer");

        // A profile-only write must not silently change account access.
        db.execute_unprepared(
            "CREATE TRIGGER unexpected_user_status AFTER UPDATE OF name ON users
             BEGIN UPDATE users SET status = 'inactive' WHERE id = NEW.id; END;",
        )
        .await
        .unwrap();
        let edited = with_rbac_request_scope(Some(scope()), async {
            provider
                .update_user(
                    &context,
                    UpdateUserCommand {
                        id: target.id,
                        email: None,
                        password: None,
                        name: Some("Changed".to_string()),
                        role_target: None,
                        status: None,
                        custom_fields: None,
                    },
                )
                .await
        })
        .await;
        assert!(matches!(edited, Err(AuthAdminMutationError::Internal(_))));
        db.execute_unprepared("DROP TRIGGER unexpected_user_status")
            .await
            .unwrap();
        let unchanged = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(unchanged.name, target.name);
        assert_eq!(unchanged.status, target.status);
        assert_eq!(unchanged.recovery_revision, target.recovery_revision);

        // The authenticated path must not accept a stale or substituted session.
        let session = crate::models::sessions::ActiveModel::new(
            tenant.id,
            actor.id,
            "admin-session-test-digest".to_string(),
            chrono::Utc::now() + chrono::Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let current = crate::extractors::auth::CurrentUser {
            user: actor.clone(),
            session_id: session.id,
            permissions: vec![Permission::USERS_MANAGE],
            inferred_role: UserRole::Admin,
            actor_kind: rustok_core::SecurityActorKind::User,
            principal_kind: AuthPrincipalKind::DirectUser,
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
            access_token_expires_at: chrono::Utc::now() + chrono::Duration::minutes(10),
            rbac_epoch: crate::services::rbac_runtime::request_authority_epoch(tenant.id, actor.id)
                .unwrap(),
            static_authority_revision: Some(std::sync::Arc::new(
                rustok_rbac::read_static_actor_authority_revision_on(&db, tenant.id, actor.id)
                    .await
                    .unwrap(),
            )),
            oauth_credential: None,
            module_policy_authority: None,
        };
        let authenticated = |deadline| RbacRequestScope::authenticated(&current, deadline);
        let authenticated_context = |deadline| AuthAdminMutationContext {
            credential_authority: authenticated(deadline).admin_credential().unwrap(),
            ..context.clone()
        };
        let allowed = with_rbac_request_scope(
            Some(authenticated(current.access_token_expires_at)),
            async {
                provider
                    .create_user(
                        &authenticated_context(current.access_token_expires_at),
                        create("session-allowed@example.test"),
                    )
                    .await
            },
        )
        .await;
        assert!(allowed.is_ok(), "{allowed:?}");

        // A tenant disabled after request admission must not authorize any
        // user-admin mutation, even with a still-live direct session.
        tenants::ActiveModel {
            id: Set(tenant.id),
            is_active: Set(false),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let inactive_tenant = with_rbac_request_scope(
            Some(authenticated(current.access_token_expires_at)),
            async {
                provider
                    .create_user(
                        &authenticated_context(current.access_token_expires_at),
                        create("tenant-inactive@example.test"),
                    )
                    .await
            },
        )
        .await;
        assert!(matches!(
            inactive_tenant,
            Err(AuthAdminMutationError::Unauthorized)
        ));
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "tenant-inactive@example.test")
                .await
                .unwrap()
                .is_none()
        );
        tenants::ActiveModel {
            id: Set(tenant.id),
            is_active: Set(true),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();

        let expired_at = chrono::Utc::now();
        let expired = with_rbac_request_scope(Some(authenticated(expired_at)), async {
            provider
                .create_user(
                    &authenticated_context(expired_at),
                    create("jwt-expired@example.test"),
                )
                .await
        })
        .await;
        assert!(matches!(expired, Err(AuthAdminMutationError::Unauthorized)));
        crate::models::sessions::ActiveModel {
            id: Set(session.id),
            revoked_at: Set(Some(chrono::Utc::now().into())),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let revoked = with_rbac_request_scope(
            Some(authenticated(current.access_token_expires_at)),
            async {
                provider
                    .create_user(
                        &authenticated_context(current.access_token_expires_at),
                        create("session-revoked@example.test"),
                    )
                    .await
            },
        )
        .await;
        assert!(matches!(revoked, Err(AuthAdminMutationError::Unauthorized)));
        for email in ["jwt-expired@example.test", "session-revoked@example.test"] {
            assert!(
                users::Entity::find_by_email(&db, tenant.id, email)
                    .await
                    .unwrap()
                    .is_none()
            );
        }

        // A live user with a stale request is no longer an administrator.
        let tx = db.begin().await.unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::replace_role_on(
            &tx,
            tenant.id,
            actor.id,
            UserRole::Customer,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let denied = with_rbac_request_scope(Some(scope()), async {
            provider
                .create_user(&context, create("denied@example.test"))
                .await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        assert!(
            users::Entity::find_by_email(&db, tenant.id, "denied@example.test")
                .await
                .unwrap()
                .is_none()
        );

        let denied = with_rbac_request_scope(Some(scope()), async {
            provider
                .update_user(
                    &context,
                    UpdateUserCommand {
                        id: target.id,
                        email: None,
                        password: None,
                        name: Some("Changed".to_string()),
                        role_target: None,
                        status: None,
                        custom_fields: None,
                    },
                )
                .await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        let denied = with_rbac_request_scope(Some(scope()), async {
            provider.delete_user(&context, target.id).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));

        let absent = Uuid::new_v4();
        for (id, email, role) in [
            (absent, None, None),
            (target.id, Some(actor.email.clone()), None),
            (target.id, None, Some("absent-role".to_string())),
        ] {
            let result = with_rbac_request_scope(Some(scope()), async {
                provider
                    .update_user(
                        &context,
                        UpdateUserCommand {
                            id,
                            email,
                            password: None,
                            name: None,
                            role_target: role.map(|slug| rustok_auth::UserRoleTarget {
                                id: Uuid::new_v4(),
                                slug,
                            }),
                            status: None,
                            custom_fields: None,
                        },
                    )
                    .await
            })
            .await;
            assert!(matches!(result, Err(AuthAdminMutationError::Forbidden(_))));
        }
        let absent_delete = with_rbac_request_scope(Some(scope()), async {
            provider.delete_user(&context, absent).await
        })
        .await;
        assert!(matches!(
            absent_delete,
            Err(AuthAdminMutationError::Forbidden(_))
        ));
        let after = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after.name, target.name);
        assert_eq!(after.status, target.status);

        // A UUID collision cannot convert an application into a user actor.
        let tx = db.begin().await.unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::replace_role_on(
            &tx,
            tenant.id,
            actor.id,
            UserRole::Admin,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let mut service = context.clone();
        service.principal_kind = Some(AuthPrincipalKind::Service);
        let denied = with_rbac_request_scope(Some(scope()), async {
            provider
                .create_user(&service, create("service@example.test"))
                .await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        users::ActiveModel {
            id: Set(actor.id),
            status: Set(UserStatus::Inactive),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let denied = with_rbac_request_scope(Some(scope()), async {
            provider.delete_user(&context, target.id).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
    }

    #[tokio::test]
    async fn disabled_invites_cannot_be_issued() {
        use rustok_api::AuthPrincipalKind;
        use rustok_auth::{
            AuthAdminMutationContext, IssueUserInviteCommand, UserAdminMutationPort,
        };
        use uuid::Uuid;

        let mut settings = crate::common::RustokSettings::default();
        settings.features.invites_enabled = false;
        let runtime = crate::services::server_runtime_context::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            settings,
        );
        let provider = super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );
        let context = AuthAdminMutationContext {
            actor_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            request_id: None,
            locale: None,
            principal_kind: Some(AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        };
        let result = provider
            .issue_user_invite(
                &context,
                IssueUserInviteCommand {
                    email: "invitee@example.test".to_string(),
                    role: Some("customer".to_string()),
                    role_target: None,
                },
            )
            .await;
        assert!(matches!(
            result,
            Err(AuthAdminMutationError::Forbidden(message))
                if message == "User invitations are disabled"
        ));
    }

    #[tokio::test]
    async fn invite_issuance_settlement_rejects_unexpected_revocation() {
        use super::verify_admin_invite_settlement;
        use crate::models::{auth_invites, tenants};
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, EntityTrait, Set, TransactionTrait};
        use uuid::Uuid;

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Invite settlement", "invite-settlement")
            .insert(&db)
            .await
            .unwrap();
        let now = Utc::now();
        let expected = auth_invites::Model {
            id: Uuid::new_v4(),
            tenant_id: tenant.id,
            token_hash: "e".repeat(64),
            email: "invitee@example.test".to_string(),
            role: "customer".to_string(),
            issued_by: None,
            issuer_recovery_revision: None,
            issuer_membership_revision: None,
            role_grant_binding: None,
            module_policy_binding: None,
            expires_at: (now + chrono::Duration::hours(1)).into(),
            revoked_at: None,
            created_at: now.into(),
        };
        let tx = db.begin().await.unwrap();
        let active: auth_invites::ActiveModel = expected.clone().into();
        active.insert(&tx).await.unwrap();
        verify_admin_invite_settlement(&tx, &expected)
            .await
            .unwrap();
        auth_invites::ActiveModel {
            id: Set(expected.id),
            revoked_at: Set(Some(now.into())),
            ..Default::default()
        }
        .update(&tx)
        .await
        .unwrap();
        assert!(
            verify_admin_invite_settlement(&tx, &expected)
                .await
                .is_err()
        );
        tx.rollback().await.unwrap();
        assert!(
            auth_invites::Entity::find_by_id(expected.id)
                .one(&db)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn stale_invite_request_authority_cannot_issue_for_missing_inactive_or_ungranted_actor() {
        use crate::models::{auth_invites, tenants, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::Permission;
        use rustok_auth::{
            AuthAdminMutationContext, IssueUserInviteCommand, UserAdminMutationPort,
        };
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, EntityTrait, Set};
        use uuid::Uuid;

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "invite-stale-authority")
            .insert(&db)
            .await
            .expect("tenant");
        let mut inactive = users::ActiveModel::new(tenant.id, "inactive@example.test", "hash");
        inactive.status = Set(UserStatus::Inactive);
        let inactive = inactive.insert(&db).await.expect("inactive actor");
        let active = users::ActiveModel::new(tenant.id, "active@example.test", "hash")
            .insert(&db)
            .await
            .expect("actor without grants");
        let runtime = outbox_test_context(db.clone(), Default::default());
        let provider = super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );

        for actor_id in [Uuid::new_v4(), inactive.id, active.id] {
            let context = AuthAdminMutationContext {
                actor_id,
                tenant_id: tenant.id,
                request_id: None,
                locale: Some("en".to_string()),
                principal_kind: Some(rustok_api::AuthPrincipalKind::DirectUser),
                credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
            };
            let scope = RbacRequestScope::new(
                tenant.id,
                actor_id,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            );
            let result = with_rbac_request_scope(Some(scope), async {
                provider
                    .issue_user_invite(
                        &context,
                        IssueUserInviteCommand {
                            email: "invitee@example.test".to_string(),
                            role: Some("customer".to_string()),
                            role_target: None,
                        },
                    )
                    .await
            })
            .await;
            assert!(matches!(result, Err(AuthAdminMutationError::Forbidden(_))));
        }
        assert!(
            auth_invites::Entity::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn invite_revocation_rolls_back_on_event_failure_or_late_scope_invalidation() {
        use crate::models::{auth_invite_consumptions, auth_invites, tenants, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_api::Permission;
        use rustok_auth::{AuthAdminMutationContext, UserAdminMutationPort};
        use rustok_core::events::{EventTransport, ReliabilityLevel};
        use rustok_events::EventEnvelope;
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, EntityTrait, Set, TransactionTrait};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        };
        use uuid::Uuid;

        struct FailingTransport(AtomicUsize, AtomicBool, AtomicBool);

        #[async_trait::async_trait]
        impl EventTransport for FailingTransport {
            async fn publish(&self, _event: EventEnvelope) -> rustok_core::Result<()> {
                panic!("admin events must remain transactional");
            }

            fn supports_transactional_writes(&self) -> bool {
                true
            }

            async fn write_root_in_transaction(
                &self,
                _transaction: &sea_orm::DatabaseTransaction,
                _event: EventEnvelope,
            ) -> rustok_core::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                if self.2.load(Ordering::SeqCst) {
                    crate::services::rbac_request_scope::invalidate_current_rbac_request_scope_for_all();
                }
                if self.1.load(Ordering::SeqCst) {
                    Err(rustok_core::Error::Validation(
                        "injected outbox failure".to_string(),
                    ))
                } else {
                    Ok(())
                }
            }

            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::Outbox
            }

            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Admin event tenant", "admin-event-tenant")
            .insert(&db)
            .await
            .expect("tenant");
        let actor = users::ActiveModel::new(tenant.id, "revoker@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let actor_id = actor.id;
        let invite_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        auth_invites::ActiveModel {
            id: Set(invite_id),
            tenant_id: Set(tenant.id),
            token_hash: Set("a".repeat(64)),
            email: Set("invitee@example.test".to_string()),
            role: Set("customer".to_string()),
            issued_by: Set(None),
            issuer_recovery_revision: Set(None),
            issuer_membership_revision: Set(None),
            role_grant_binding: Set(None),
            module_policy_binding: Set(None),
            expires_at: Set((now + chrono::Duration::hours(1)).into()),
            revoked_at: Set(None),
            created_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .expect("invite");
        let runtime = ServerRuntimeContext::new(db.clone(), Default::default());
        let failing = Arc::new(FailingTransport(
            AtomicUsize::new(0),
            AtomicBool::new(true),
            AtomicBool::new(false),
        ));
        runtime.shared_insert(failing.clone() as Arc<dyn EventTransport>);
        let provider = super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );
        let context = AuthAdminMutationContext {
            actor_id,
            tenant_id: tenant.id,
            request_id: None,
            locale: Some("en".to_string()),
            principal_kind: Some(rustok_api::AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        };
        let scope = || {
            RbacRequestScope::new(
                tenant.id,
                actor_id,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            )
        };

        let denied = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, invite_id).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        assert_eq!(failing.0.load(Ordering::SeqCst), 0);
        let missing = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, Uuid::new_v4()).await
        })
        .await;
        assert!(matches!(missing, Err(AuthAdminMutationError::Forbidden(_))));
        let tx = db.begin().await.unwrap();
        rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
            &tx,
            tenant.id,
            actor_id,
            UserRole::Admin,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let result = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, invite_id).await
        })
        .await;
        assert!(matches!(result, Err(AuthAdminMutationError::Internal(_))));
        assert_eq!(failing.0.load(Ordering::SeqCst), 1);
        let persisted = auth_invites::Entity::find_by_id(invite_id)
            .one(&db)
            .await
            .expect("read invite")
            .expect("invite retained");
        assert!(persisted.revoked_at.is_none());

        // A transactional event write can succeed while the request
        // authority becomes invalid. Its successful result must not
        // authorize settlement of the pending ledger update.
        failing.1.store(false, Ordering::SeqCst);
        failing.2.store(true, Ordering::SeqCst);
        let invalidated = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, invite_id).await
        })
        .await;
        assert!(matches!(
            invalidated,
            Err(AuthAdminMutationError::Unauthorized)
        ));
        assert_eq!(failing.0.load(Ordering::SeqCst), 2);
        let persisted = auth_invites::Entity::find_by_id(invite_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert!(persisted.revoked_at.is_none());

        // A fresh admitted retry emits one event; idempotent retries do not.
        // The ledger has no issuer or target-role binding and can still
        // be revoked by a current administrator.
        failing.2.store(false, Ordering::SeqCst);
        let revoked = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, invite_id).await
        })
        .await
        .unwrap();
        assert!(revoked.revoked_at.is_some());
        let retry = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, invite_id).await
        })
        .await
        .unwrap();
        assert_eq!(retry.revoked_at, revoked.revoked_at);
        assert_eq!(failing.0.load(Ordering::SeqCst), 3);

        // A committed acceptance receipt is terminal under the same fence.
        let consumed_invite = auth_invites::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            token_hash: Set("b".repeat(64)),
            email: Set("accepted@example.test".to_string()),
            role: Set("customer".to_string()),
            issued_by: Set(None),
            issuer_recovery_revision: Set(None),
            issuer_membership_revision: Set(None),
            role_grant_binding: Set(None),
            module_policy_binding: Set(None),
            expires_at: Set(DateTime::<Utc>::from_timestamp(now.timestamp() + 3_600, 0)
                .unwrap()
                .into()),
            revoked_at: Set(None),
            created_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let consumed_receipt = auth_invite_consumptions::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            token_hash: Set(consumed_invite.token_hash.clone()),
            email: Set(consumed_invite.email.clone()),
            role: Set(consumed_invite.role.clone()),
            user_id: Set(None),
            expires_at: Set(consumed_invite.expires_at),
            consumed_at: Set(now.into()),
        }
        .insert(&db)
        .await
        .unwrap();
        let result = with_rbac_request_scope(Some(scope()), async {
            provider
                .revoke_user_invite(&context, consumed_invite.id)
                .await
        })
        .await;
        assert!(matches!(result, Err(AuthAdminMutationError::Conflict(_))));
        assert_eq!(failing.0.load(Ordering::SeqCst), 3);

        // The ledger projection observes the committed receipt without
        // discarding it after expiry or needing the deleted recipient.
        let mut other: auth_invites::ActiveModel = consumed_invite.clone().into();
        let other_tenant = tenants::ActiveModel::new("Other", "invite-ledger-other")
            .insert(&db)
            .await
            .unwrap();
        other.id = Set(Uuid::new_v4());
        other.tenant_id = Set(other_tenant.id);
        other.token_hash = Set("c".repeat(64));
        other.insert(&db).await.unwrap();
        let later = now + chrono::Duration::hours(2);
        let first = |limit, status| rustok_auth::UserInviteLedgerQuery {
            limit,
            status,
            after: None,
            search: None,
            issued_from: None,
            issued_through: None,
        };
        let page = super::read_invite_ledger(&db, tenant.id, first(100, None), later)
            .await
            .unwrap();
        let rows = page
            .items
            .into_iter()
            .map(|row| (row.id, row))
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(rows.len(), 2);
        let used = &rows[&consumed_invite.id];
        assert_eq!(used.status, rustok_auth::UserInviteStatus::Used);
        assert_eq!(
            used.created_at,
            consumed_invite.created_at.with_timezone(&Utc)
        );
        assert_eq!(
            used.consumed_at,
            Some(consumed_receipt.consumed_at.with_timezone(&Utc))
        );
        assert_eq!(used.revoked_at, None);
        let revoked_row = &rows[&invite_id];
        assert_eq!(revoked_row.status, rustok_auth::UserInviteStatus::Revoked);
        assert_eq!(revoked_row.revoked_at, revoked.revoked_at);
        assert_eq!(revoked_row.consumed_at, None);
        let page = super::read_invite_ledger(&db, tenant.id, first(1, None), later)
            .await
            .unwrap();
        let after = page.next_after.expect("lookahead");
        assert_eq!(page.items[0].id, after);
        let remaining = super::read_invite_ledger(
            &db,
            tenant.id,
            rustok_auth::UserInviteLedgerQuery {
                after: Some(after),
                ..first(1, None)
            },
            later,
        )
        .await
        .unwrap();
        assert_ne!(remaining.items[0].id, after);
        assert_eq!(remaining.next_after, None);
        let used = super::read_invite_ledger(
            &db,
            tenant.id,
            first(1, Some(rustok_auth::UserInviteStatus::Used)),
            later,
        )
        .await
        .unwrap();
        assert_eq!(used.items[0].id, consumed_invite.id);
        let issued = super::read_invite_ledger(
            &db,
            other_tenant.id,
            first(1, Some(rustok_auth::UserInviteStatus::Issued)),
            consumed_invite.expires_at.with_timezone(&Utc) - chrono::Duration::nanoseconds(1),
        )
        .await
        .unwrap();
        assert_eq!(
            issued.items[0].status,
            rustok_auth::UserInviteStatus::Issued
        );
        let expired = super::read_invite_ledger(
            &db,
            other_tenant.id,
            first(1, Some(rustok_auth::UserInviteStatus::Expired)),
            consumed_invite.expires_at.with_timezone(&Utc),
        )
        .await
        .unwrap();
        assert_eq!(
            expired.items[0].status,
            rustok_auth::UserInviteStatus::Expired
        );

        for (digest_char, email) in [
            ('d', "team_ops%tag@example.test"),
            ('e', "teamxops-tag@example.test"),
        ] {
            let mut entry: auth_invites::ActiveModel = consumed_invite.clone().into();
            entry.id = Set(Uuid::new_v4());
            entry.tenant_id = Set(other_tenant.id);
            entry.token_hash = Set(digest_char.to_string().repeat(64));
            entry.email = Set(email.into());
            entry.insert(&db).await.unwrap();
        }
        let matches = super::read_invite_ledger(
            &db,
            other_tenant.id,
            rustok_auth::UserInviteLedgerQuery {
                search: Some(" TEAM_OPS%TAG ".into()),
                ..first(1, Some(rustok_auth::UserInviteStatus::Issued))
            },
            now,
        )
        .await
        .unwrap();
        assert_eq!(matches.items.len(), 1);
        assert_eq!(matches.items[0].email, "team_ops%tag@example.test");
        assert_eq!(matches.next_after, None, "lookahead is filtered too");

        // Filter by the UTC issuance date, not by the expiry/observation day.
        // Exactly midnight starts the day; its final fractional second stays in it.
        let day = now
            .date_naive()
            .checked_sub_days(chrono::Days::new(2))
            .unwrap();
        let start = day.and_time(chrono::NaiveTime::MIN).and_utc();
        let end = start + chrono::Duration::days(1);
        let mut expected = Vec::new();
        for (digest_char, created_at, in_range) in [
            ('f', start - chrono::Duration::microseconds(1), false),
            ('1', start, true),
            ('2', end - chrono::Duration::microseconds(1), true),
            ('3', end, false),
        ] {
            let mut entry: auth_invites::ActiveModel = consumed_invite.clone().into();
            entry.id = Set(Uuid::new_v4());
            entry.tenant_id = Set(other_tenant.id);
            entry.token_hash = Set(digest_char.to_string().repeat(64));
            entry.email = Set("dates@example.test".into());
            entry.created_at = Set(created_at.fixed_offset());
            let saved = entry.insert(&db).await.unwrap();
            if in_range {
                expected.push(saved.id);
            }
        }
        let query = rustok_auth::UserInviteLedgerQuery {
            issued_from: Some(day),
            issued_through: Some(day),
            search: Some("dates@".into()),
            ..first(1, Some(rustok_auth::UserInviteStatus::Issued))
        };
        let latest = super::read_invite_ledger(&db, other_tenant.id, query.clone(), now)
            .await
            .unwrap();
        assert_eq!(latest.items[0].id, expected[1]);
        assert_eq!(latest.next_after, Some(expected[1]));
        let earliest = super::read_invite_ledger(
            &db,
            other_tenant.id,
            rustok_auth::UserInviteLedgerQuery {
                after: latest.next_after,
                ..query.clone()
            },
            now,
        )
        .await
        .unwrap();
        assert_eq!(earliest.items[0].id, expected[0]);
        assert_eq!(earliest.next_after, None);
        for invalid in [
            rustok_auth::UserInviteLedgerQuery {
                issued_from: day.succ_opt(),
                ..query.clone()
            },
            rustok_auth::UserInviteLedgerQuery {
                issued_from: chrono::NaiveDate::from_ymd_opt(0, 1, 1),
                ..query
            },
        ] {
            assert!(matches!(
                super::read_invite_ledger(&db, other_tenant.id, invalid, now).await,
                Err(AuthAdminMutationError::Validation(_))
            ));
        }

        // Losing the account fence also denies a previously idempotent retry.
        users::ActiveModel {
            id: Set(actor_id),
            status: Set(UserStatus::Inactive),
            ..Default::default()
        }
        .update(&db)
        .await
        .unwrap();
        let denied = with_rbac_request_scope(Some(scope()), async {
            provider.revoke_user_invite(&context, invite_id).await
        })
        .await;
        assert!(matches!(denied, Err(AuthAdminMutationError::Forbidden(_))));
        assert_eq!(failing.0.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn invite_ledger_expiration_matches_signed_jwt_second_precision() {
        let config = crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4));
        let token = crate::auth::encode_invite_token(
            &config,
            uuid::Uuid::new_v4(),
            "invitee@example.test",
            UserRole::Customer,
            None,
            INVITE_TOKEN_TTL_SECS,
        )
        .expect("encode invite token");
        let claims =
            crate::auth::decode_invite_token(&config, &token).expect("decode issued invite token");

        let ledger_expiry =
            invite_expiration_from_token(&config, &token).expect("resolve signed expiry");

        assert_eq!(ledger_expiry.timestamp(), claims.exp as i64);
        assert_eq!(ledger_expiry.timestamp_subsec_nanos(), 0);
    }

    #[test]
    fn administrative_password_policy_honors_configured_minimum() {
        let config = crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4))
            .with_min_password_length(20)
            .unwrap();
        assert!(matches!(
            super::validate_admin_password(&config, "ValidPass123!"),
            Err(AuthAdminMutationError::Validation(_))
        ));
        assert!(super::validate_admin_password(&config, "ValidLongPassword123!").is_ok());
    }

    #[test]
    fn email_identity_change_is_detected() {
        assert!(email_identity_changed(
            "old@example.test",
            Some("new@example.test"),
        ));
        assert!(!email_identity_changed(
            "new@example.test",
            Some("new@example.test"),
        ));
        assert!(!email_identity_changed("new@example.test", None,));
    }

    #[test]
    fn parses_admin_user_enums_case_insensitively() {
        assert_eq!(parse_user_role("  ADMIN ").unwrap(), UserRole::Admin);
        assert_eq!(parse_user_status("  BANNED ").unwrap(), UserStatus::Banned);
    }

    #[test]
    fn maps_owner_policy_failures_to_stable_admin_categories() {
        assert!(matches!(
            map_role_mutation_policy_error(
                RbacRoleMutationPolicyError::CannotAssignPeerOrHigherRole
            ),
            AuthAdminMutationError::Forbidden(_)
        ));
        assert!(matches!(
            map_role_mutation_policy_error(RbacRoleMutationPolicyError::LastActiveSuperAdmin),
            AuthAdminMutationError::Conflict(_)
        ));
    }

    #[tokio::test]
    async fn repeated_normalized_user_update_does_not_write_or_emit_event() {
        use crate::models::{tenants, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use rustok_api::{AuthPrincipalKind, Permission};
        use rustok_auth::{AuthAdminMutationContext, UpdateUserCommand, UserAdminMutationPort};
        use rustok_core::events::{EventTransport, ReliabilityLevel};
        use rustok_events::EventEnvelope;
        use rustok_migrations::SqliteTestMigrator;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{ActiveModelTrait, ConnectionTrait, EntityTrait, Set, TransactionTrait};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use uuid::Uuid;

        #[derive(Default)]
        struct CountingTransport(AtomicUsize);
        #[async_trait::async_trait]
        impl EventTransport for CountingTransport {
            async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
                panic!("admin update must use transactional events");
            }
            fn supports_transactional_writes(&self) -> bool {
                true
            }
            async fn write_root_in_transaction(
                &self,
                _: &sea_orm::DatabaseTransaction,
                _: EventEnvelope,
            ) -> rustok_core::Result<()> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
            fn reliability_level(&self) -> ReliabilityLevel {
                ReliabilityLevel::Outbox
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
        }

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Replay tenant", "admin-update-replay")
            .insert(&db)
            .await
            .unwrap();
        let actor = users::ActiveModel::new(tenant.id, "actor@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let target = users::ActiveModel::new(tenant.id, "target@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        for (id, role) in [(actor.id, UserRole::Admin), (target.id, UserRole::Customer)] {
            rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(&tx, tenant.id, id, role)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        // A missing localized required field and absent participant must not
        // turn an unrelated scalar edit into a Flex write.
        let now = chrono::Utc::now().fixed_offset();
        crate::models::user_field_definitions::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant.id),
            field_key: Set("tagline".into()),
            field_type: Set("text".into()),
            label: Set(serde_json::json!({"en":"Tagline"})),
            description: Set(None),
            is_localized: Set(true),
            is_required: Set(true),
            default_value: Set(None),
            validation: Set(None),
            position: Set(0),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .unwrap();
        let runtime = ServerRuntimeContext::new(db.clone(), Default::default());
        let transport = Arc::new(CountingTransport::default());
        runtime.shared_insert(transport.clone() as Arc<dyn EventTransport>);
        let provider = super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );
        let context = AuthAdminMutationContext {
            actor_id: actor.id,
            tenant_id: tenant.id,
            request_id: None,
            locale: Some("en".into()),
            principal_kind: Some(AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        };
        let scope = || {
            RbacRequestScope::new(
                tenant.id,
                actor.id,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            )
        };
        let command = |name: &str| UpdateUserCommand {
            id: target.id,
            email: Some("target@example.test".into()),
            name: Some(name.into()),
            password: None,
            role_target: None,
            status: None,
            custom_fields: None,
        };
        let generation = rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap();
        with_rbac_request_scope(
            Some(scope()),
            provider.update_user(&context, command("Alice")),
        )
        .await
        .unwrap();
        assert_eq!(transport.0.load(Ordering::SeqCst), 1);
        let before = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        // Reject even an equal-value scalar UPDATE, but permit the owner
        // SQLite writer fence (UPDATE updated_at = updated_at).
        db.execute_unprepared(
            "CREATE TRIGGER reject_scalar_replay BEFORE UPDATE OF email, name ON users
             BEGIN SELECT RAISE(ABORT, 'unexpected scalar update'); END",
        )
        .await
        .unwrap();
        with_rbac_request_scope(
            Some(scope()),
            provider.update_user(&context, command(" Alice ")),
        )
        .await
        .unwrap();
        let after = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(before.updated_at, after.updated_at);
        assert_eq!(before.recovery_revision, after.recovery_revision);
        assert_eq!(transport.0.load(Ordering::SeqCst), 1);
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );

        db.execute_unprepared("DROP TRIGGER reject_scalar_replay")
            .await
            .unwrap();
        for _ in 0..2 {
            with_rbac_request_scope(Some(scope()), provider.update_user(&context, command(" ")))
                .await
                .unwrap();
        }
        assert!(
            users::Entity::find_by_id(target.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .name
                .is_none()
        );
        assert_eq!(transport.0.load(Ordering::SeqCst), 2);

        // Explicit edit requires the selected participant. Failed admission
        // cannot change metadata or emit another event, while the identical
        // request succeeds after the host/fixture supplies its selected port.
        let before = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut patch = command(" ");
        patch.custom_fields = Some(serde_json::json!({"tagline":"Exact user field"}));
        let error =
            with_rbac_request_scope(Some(scope()), provider.update_user(&context, patch.clone()))
                .await
                .unwrap_err();
        assert!(matches!(error, AuthAdminMutationError::Internal(_)));
        let after = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(after.metadata, before.metadata);
        assert_eq!(after.updated_at, before.updated_at);
        assert_eq!(transport.0.load(Ordering::SeqCst), 2);
        let selected = flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("auth", "user")])
                .expect("static fixture donor declarations"),
        );
        runtime.shared_insert(selected.clone());
        with_rbac_request_scope(Some(scope()), provider.update_user(&context, patch))
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        let scope = flex_ports::FlexAttachedValueScope {
            tenant_id: tenant.id,
            donor: flex_ports::FlexDonorId("user".into()),
            entity_id: target.id,
        };
        let values = flex_ports::read_verified_exact_locale(selected.as_ref(), &tx, &scope, "en")
            .await
            .unwrap();
        assert_eq!(values["tagline"], "Exact user field");
        tx.rollback().await.unwrap();
        assert_eq!(transport.0.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn admin_deactivation_rolls_back_if_outbox_write_restores_session() {
        use crate::models::{sessions, tenants, users};
        use crate::services::rbac_request_scope::{RbacRequestScope, with_rbac_request_scope};
        use rustok_api::{AuthPrincipalKind, Permission};
        use rustok_auth::{AuthAdminMutationContext, UserAdminMutationPort};
        use rustok_migrations::SqliteTestMigrator;
        use rustok_outbox::entity as sys_events;
        use rustok_test_utils::db::setup_test_db_with_migrations;
        use sea_orm::{
            ActiveModelTrait, ColumnTrait, ConnectionTrait, EntityTrait, PaginatorTrait,
            QueryFilter, TransactionTrait,
        };

        let db = setup_test_db_with_migrations::<SqliteTestMigrator>().await;
        let tenant = tenants::ActiveModel::new("Tenant", "admin-revocation-settlement")
            .insert(&db)
            .await
            .unwrap();
        let actor = users::ActiveModel::new(tenant.id, "actor@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let target = users::ActiveModel::new(tenant.id, "target@example.test", "hash")
            .insert(&db)
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        for (id, role) in [(actor.id, UserRole::Admin), (target.id, UserRole::Customer)] {
            rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(&tx, tenant.id, id, role)
                .await
                .unwrap();
        }
        tx.commit().await.unwrap();
        let session = sessions::ActiveModel::new(
            tenant.id,
            target.id,
            "admin-revocation-settlement-digest".into(),
            Utc::now() + chrono::Duration::hours(1),
            None,
            None,
        )
        .insert(&db)
        .await
        .unwrap();
        let runtime = outbox_test_context(db.clone(), Default::default());
        let provider = super::ServerAuthAdminMutationProvider::new(
            &runtime,
            crate::auth::test_auth_config("aB3!zY7@qW8#eR2$".repeat(4)),
        );
        let context = AuthAdminMutationContext {
            actor_id: actor.id,
            tenant_id: tenant.id,
            request_id: None,
            locale: Some("en".into()),
            principal_kind: Some(AuthPrincipalKind::DirectUser),
            credential_authority: rustok_auth::CredentialAuthority::TrustedInternal,
        };
        let scope = || {
            RbacRequestScope::new(
                tenant.id,
                actor.id,
                vec![Permission::USERS_MANAGE],
                UserRole::Admin,
            )
        };
        let generation = rustok_rbac::read_permission_invalidation_generation(&db)
            .await
            .unwrap();
        // Fault after the initial revocation postcondition and durable
        // generation reservation, during the transactional event write.
        db.execute_unprepared(
            "CREATE TRIGGER admin_revoke_settlement_fault AFTER INSERT ON sys_events
             WHEN NEW.event_type = 'user.deleted'
             BEGIN UPDATE sessions SET revoked_at = NULL
             WHERE token_hash = 'admin-revocation-settlement-digest'; END",
        )
        .await
        .unwrap();
        let failed =
            with_rbac_request_scope(Some(scope()), provider.delete_user(&context, target.id)).await;
        assert!(matches!(failed, Err(AuthAdminMutationError::Internal(_))));
        let retained = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retained.status, target.status);
        assert_eq!(retained.recovery_revision, target.recovery_revision);
        assert!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_none()
        );
        assert_eq!(
            rustok_rbac::read_permission_invalidation_generation(&db)
                .await
                .unwrap(),
            generation
        );
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .filter(sys_events::Column::EventType.eq("user.deleted"))
                .count(&db)
                .await
                .unwrap(),
            0
        );

        db.execute_unprepared("DROP TRIGGER admin_revoke_settlement_fault")
            .await
            .unwrap();
        with_rbac_request_scope(Some(scope()), provider.delete_user(&context, target.id))
            .await
            .expect("deactivation after rollback");
        let retained = users::Entity::find_by_id(target.id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retained.status, UserStatus::Inactive);
        assert_eq!(retained.recovery_revision, target.recovery_revision + 1);
        assert!(
            sessions::Entity::find_by_id(session.id)
                .one(&db)
                .await
                .unwrap()
                .unwrap()
                .revoked_at
                .is_some()
        );
        assert_eq!(
            sys_events::Entity::find()
                .filter(sys_events::Column::TenantId.eq(tenant.id))
                .filter(sys_events::Column::EventType.eq("user.deleted"))
                .count(&db)
                .await
                .unwrap(),
            1
        );
    }

    #[test]
    fn localized_custom_field_only_updates_emit_user_mutation() {
        assert!(super::user_row_update_requested(
            false, false, false, false, false, true
        ));
        assert!(super::user_row_update_requested(
            false, false, false, false, true, false
        ));
        assert!(!super::user_row_update_requested(
            false, false, false, false, false, false
        ));
    }

    #[test]
    fn custom_field_updates_reject_stale_metadata_snapshots() {
        let initial = serde_json::json!({"tier": "gold"});
        let changed = serde_json::json!({"tier": "silver"});

        assert!(ensure_custom_field_snapshot_is_current(&initial, &initial, true).is_ok());
        assert!(ensure_custom_field_snapshot_is_current(&initial, &changed, false).is_ok());
        assert!(matches!(
            ensure_custom_field_snapshot_is_current(&initial, &changed, true),
            Err(AuthAdminMutationError::Conflict(message))
                if message == "user custom fields changed concurrently; retry the update"
        ));
    }

    #[test]
    fn status_effective_change_ignores_exact_replay() {
        assert!(!status_change_requested(
            &UserStatus::Active,
            Some(&UserStatus::Active),
        ));
        assert!(!status_change_requested(&UserStatus::Active, None));
        assert!(status_change_requested(
            &UserStatus::Active,
            Some(&UserStatus::Banned),
        ));
    }
}

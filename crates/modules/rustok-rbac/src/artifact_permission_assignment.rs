//! RBAC-owned grants and checks for immutable artifact permission vocabulary.

use std::sync::Arc;

use async_trait::async_trait;
use rustok_events::RbacArtifactPermissionEvent;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, IsolationLevel, Statement,
    TransactionTrait,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

const MAX_PERMISSION_KEY_LENGTH: usize = 256;
const MAX_IDEMPOTENCY_KEY_LENGTH: usize = 128;

/// Explicit admitted scope selected by an operator-facing mutation.
///
/// Tenant scope always resolves against the trusted command tenant. Callers cannot
/// supply a second tenant identifier or rely on platform/tenant precedence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactPermissionAssignmentScope {
    Platform,
    Tenant,
}

/// An explicit role grant or revocation for one admitted artifact permission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRolePermissionAssignmentCommand {
    pub tenant_id: Uuid,
    pub role_id: Uuid,
    pub scope: ArtifactPermissionAssignmentScope,
    pub installation_id: Uuid,
    pub permission_key: String,
    pub actor_id: Uuid,
    pub granted: bool,
    pub idempotency_key: String,
}

/// Result of applying an idempotent artifact-permission operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRolePermissionAssignmentResult {
    /// `true` when this request changed or confirmed durable state; `false` for an exact retry.
    pub applied: bool,
}

/// Errors exposed by the RBAC owner boundary for artifact permission grants.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ArtifactPermissionAssignmentError {
    #[error("artifact permission assignment command is invalid: {0}")]
    InvalidCommand(&'static str),
    #[error("idempotency key was already used for a different artifact permission command")]
    IdempotencyConflict,
    #[error("artifact permission operation is currently in progress; retry with the same key")]
    OperationBusy,
    #[error(
        "artifact permission operation key was consumed but its receipt is no longer available"
    )]
    OperationRetired,
    #[error("role does not exist in the requested tenant")]
    RoleNotFound,
    #[error("artifact permission is not registered for the requested explicit scope")]
    PermissionNotRegistered,
    #[error("artifact permission assignment storage failed: {0}")]
    Database(String),
}

/// Host-neutral publisher used by the RBAC owner while its transaction is live.
///
/// Implementations must persist the typed event through the configured durable
/// transport using the supplied owner transaction. This is the Outbox tail:
/// do not acquire any new earlier-ranked domain identity or perform an
/// irreversible external effect. Returning an error requires rollback of the
/// mutation, its generation and its idempotency receipt.
#[async_trait]
pub trait ArtifactPermissionEventPublisher: Send + Sync {
    async fn publish_assignment_changed(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Uuid,
        event: RbacArtifactPermissionEvent,
    ) -> Result<(), ArtifactPermissionAssignmentError>;
}

/// Durable RBAC owner service for explicit dynamic artifact permission grants.
///
/// This service never writes the static `role_permissions` relation. Dynamic
/// permissions remain bound to the exact immutable permission definition and
/// admitted scope. The idempotency receipt, grant/revocation, and typed event are
/// committed by one owner transaction. State no-ops commit their receipt but do
/// not publish a false change event.
#[derive(Clone)]
pub struct RbacArtifactPermissionAssignmentService {
    db: DatabaseConnection,
    event_publisher: Arc<dyn ArtifactPermissionEventPublisher>,
}

impl RbacArtifactPermissionAssignmentService {
    pub fn new(
        db: DatabaseConnection,
        event_publisher: Arc<dyn ArtifactPermissionEventPublisher>,
    ) -> Self {
        Self {
            db,
            event_publisher,
        }
    }

    pub async fn assign(
        &self,
        command: ArtifactRolePermissionAssignmentCommand,
    ) -> Result<ArtifactRolePermissionAssignmentResult, ArtifactPermissionAssignmentError> {
        validate_command(&command)?;
        ensure_supported_backend(self.db.get_database_backend())?;

        let transaction = match self.db.get_database_backend() {
            DbBackend::Postgres => {
                self.db
                    .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
                    .await
            }
            _ => self.db.begin().await,
        }
        .map_err(database_error)?;
        match self.assign_in_transaction(&transaction, command).await {
            Ok(result) => {
                transaction.commit().await.map_err(database_error)?;
                Ok(result)
            }
            Err(error) => {
                transaction.rollback().await.map_err(database_error)?;
                Err(error)
            }
        }
    }

    /// Host control-plane adapters supply an owner transaction on which
    /// credential and actor/target role authority has already been locked.
    /// The receipt, state and event remain owned by RBAC. Call before any
    /// Outbox-tail writes or late generation fence in the enclosing operation;
    /// after success, acquire no new earlier-ranked identity. Roll back the
    /// entire transaction on error.
    pub async fn assign_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        command: ArtifactRolePermissionAssignmentCommand,
    ) -> Result<ArtifactRolePermissionAssignmentResult, ArtifactPermissionAssignmentError> {
        validate_command(&command)?;
        ensure_supported_backend(transaction.get_database_backend())?;
        // PostgreSQL FK checks on the acting user must not acquire a user
        // lock after a role lock (user administration uses user -> role).
        // SQLite first obtains its writer fence through role_exists.
        if transaction.get_database_backend() == DbBackend::Postgres {
            lock_assignment_actor(transaction, &command).await?;
        }
        if !role_exists(transaction, &command).await? {
            return Err(ArtifactPermissionAssignmentError::RoleNotFound);
        }
        if transaction.get_database_backend() == DbBackend::Sqlite {
            lock_assignment_actor(transaction, &command).await?;
        }
        let artifact_permission =
            resolve_artifact_permission_identity(transaction, &command).await?;

        lock_operation_key(transaction, &command).await?;
        reserve_operation_visibility(transaction).await?;
        if let Some(existing) = find_operation(transaction, &command).await? {
            return confirm_operation_replay(transaction, existing, &artifact_permission, &command)
                .await;
        }

        if operation_key_consumed(transaction, &command).await? {
            return Err(ArtifactPermissionAssignmentError::OperationRetired);
        }

        // Negative state is authority too: do not confuse a suppressed DML
        // effect or a filtered view with an already satisfied command.
        reserve_assignment_state_write(transaction).await?;
        let previously_granted =
            assignment_state_on(transaction, &artifact_permission, &command).await?;

        let operation_id = match insert_operation(transaction, &artifact_permission, &command)
            .await?
        {
            Some(operation_id) => operation_id,
            None => {
                let existing = find_operation(transaction, &command)
                    .await?
                    .ok_or_else(|| {
                        ArtifactPermissionAssignmentError::Database(
                            "artifact permission operation disappeared after an idempotency conflict"
                                .to_string(),
                        )
                    })?;
                return confirm_operation_replay(
                    transaction,
                    existing,
                    &artifact_permission,
                    &command,
                )
                .await;
            }
        };

        // A successful INSERT row count does not establish a durable receipt
        // or permanent key claim. Check both before any grant effect/Outbox.
        let stored = find_operation(transaction, &command)
            .await?
            .ok_or_else(|| database_error("artifact operation receipt was not persisted"))?;
        if stored.id != operation_id {
            return Err(database_error(
                "artifact operation receipt identity mismatch",
            ));
        }
        confirm_operation_replay(transaction, stored, &artifact_permission, &command).await?;

        let changed = previously_granted != command.granted;
        if changed {
            let affected = if command.granted {
                grant_permission(transaction, &artifact_permission, &command).await?
            } else {
                revoke_permission(transaction, &artifact_permission, &command).await?
            };
            if !affected {
                return Err(database_error(
                    "artifact grant mutation did not affect exactly one row",
                ));
            }
        }
        // Confirm the exact postcondition even if a trigger reported a
        // successful row effect. A receipt must not confirm an absent grant
        // or a still-present revocation. No-op confirmations remain silent.
        if assignment_state_on(transaction, &artifact_permission, &command).await?
            != command.granted
        {
            return Err(database_error(
                "artifact grant mutation did not establish the requested state",
            ));
        }
        if changed {
            // Flush the actual queued owner increments before taking Outbox
            // locks. A contended generation now fails before publication,
            // not at commit. Never reserve a second marker for the same DML.
            crate::invalidation_generation::flush_artifact_grant_invalidation_generation(
                transaction,
            )
            .await
            .map_err(database_error)?;
            self.event_publisher
                .publish_assignment_changed(
                    transaction,
                    command.tenant_id,
                    command.actor_id,
                    assignment_event(operation_id, &artifact_permission, &command),
                )
                .await?;
        }

        Ok(ArtifactRolePermissionAssignmentResult { applied: true })
    }
}

/// Read-only authorizer for a user's role-derived artifact permission.
#[derive(Clone)]
pub struct SeaOrmArtifactPermissionAuthorizer {
    db: DatabaseConnection,
}

impl SeaOrmArtifactPermissionAuthorizer {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Read exact admitted installation keys on the caller's credential
    /// and role-fenced transaction (SQLite: writer fence). PostgreSQL
    /// requires a current, complete view after those fences: artifact grant
    /// DML does not update the static role revision. This is not an execution
    /// entitlement.
    pub async fn authorized_keys_on(
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        user_id: Uuid,
        installation_id: Uuid,
        scope: ArtifactPermissionAssignmentScope,
        module_slug: &str,
        release_digest: &str,
    ) -> Result<Vec<String>, ArtifactPermissionAssignmentError> {
        if tenant_id.is_nil()
            || user_id.is_nil()
            || installation_id.is_nil()
            || module_slug.is_empty()
            || release_digest.is_empty()
        {
            return Err(ArtifactPermissionAssignmentError::InvalidCommand(
                "authorization identity must be present",
            ));
        }
        let backend = tx.get_database_backend();
        ensure_supported_backend(backend)?;
        if backend == DbBackend::Postgres {
            // Reserve every relation mode without waiting under the already
            // held user and role rows. RLS must not hide membership/authority
            // facts, and a role row lock cannot refresh an older MVCC snapshot.
            tx.execute_unprepared(
                "LOCK TABLE tenants, users, user_roles, roles, rbac_artifact_role_permissions, rbac_artifact_permission_definitions IN ACCESS SHARE MODE NOWAIT",
            )
            .await
            .map_err(database_error)?;
            let visibility = tx
                .query_one_raw(Statement::from_string(
                    backend,
                    "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('tenants'::regclass) AND NOT row_security_active('users'::regclass) AND NOT row_security_active('user_roles'::regclass) AND NOT row_security_active('roles'::regclass) AND NOT row_security_active('rbac_artifact_role_permissions'::regclass) AND NOT row_security_active('rbac_artifact_permission_definitions'::regclass) AS complete",
                ))
                .await
                .map_err(database_error)?
                .ok_or_else(|| database_error("artifact runtime authority visibility unavailable"))?;
            if !visibility
                .try_get::<bool>("", "complete")
                .map_err(database_error)?
            {
                return Err(database_error(
                    "artifact runtime authority requires current and complete grant visibility",
                ));
            }
        }
        let sql = placeholders(
            backend,
            "SELECT DISTINCT apd.permission_key FROM users u INNER JOIN tenants t ON t.id = u.tenant_id INNER JOIN user_roles ur ON ur.user_id = u.id INNER JOIN roles r ON r.id = ur.role_id INNER JOIN rbac_artifact_role_permissions arp ON arp.role_id = r.id AND arp.tenant_id = r.tenant_id INNER JOIN rbac_artifact_permission_definitions apd ON apd.id = arp.artifact_permission_id AND apd.scope_key = arp.permission_scope_key WHERE u.id = {user_id} AND u.tenant_id = {tenant_id} AND u.status = 'active' AND t.is_active = TRUE AND r.tenant_id = {tenant_id} AND apd.installation_id = {installation_id} AND apd.scope_key = {scope_key} AND apd.module_slug = {module_slug} AND apd.release_digest = {release_digest} ORDER BY apd.permission_key",
        );
        tx.query_all_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, user_id),
                uuid_value(backend, tenant_id),
                uuid_value(backend, installation_id),
                scope_key(scope, tenant_id).into(),
                module_slug.to_owned().into(),
                release_digest.to_owned().into(),
            ],
        ))
        .await
        .map_err(database_error)?
        .into_iter()
        .map(|row| {
            let key: String = row.try_get("", "permission_key").map_err(database_error)?;
            validate_permission_key(&key)?;
            Ok(key)
        })
        .collect()
    }

    /// Capture the global durable grant-continuity witness together with the
    /// exact current keys. The caller retains the user and role fences, so
    /// relevant grant DML cannot interleave between these two reads.
    /// No singleton row lock: unrelated RBAC writers may advance the
    /// watermark, conservatively invalidating an existing lease.
    pub async fn authorized_keys_with_generation_on(
        tx: &DatabaseTransaction,
        tenant_id: Uuid,
        user_id: Uuid,
        installation_id: Uuid,
        scope: ArtifactPermissionAssignmentScope,
        module_slug: &str,
        release_digest: &str,
    ) -> Result<(Vec<String>, u64), ArtifactPermissionAssignmentError> {
        let keys = Self::authorized_keys_on(
            tx,
            tenant_id,
            user_id,
            installation_id,
            scope,
            module_slug,
            release_digest,
        )
        .await?;
        if tx.get_database_backend() == DbBackend::Postgres {
            tx.execute_unprepared("LOCK TABLE rbac_invalidation_state IN ACCESS SHARE MODE NOWAIT")
                .await
                .map_err(database_error)?;
            let visible = tx
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT NOT row_security_active('rbac_invalidation_state'::regclass) AS complete",
                ))
                .await
                .map_err(database_error)?
                .ok_or_else(|| database_error("artifact lease generation visibility unavailable"))?;
            if !visible
                .try_get::<bool>("", "complete")
                .map_err(database_error)?
            {
                return Err(database_error(
                    "artifact lease requires complete generation visibility",
                ));
            }
        }
        let generation = crate::read_permission_invalidation_generation(tx)
            .await
            .map_err(database_error)?;
        Ok((keys, generation))
    }

    /// Point-in-time membership lookup only; callers requiring execution authority
    /// must use the exact scope/release API under the host credential fences.
    pub async fn is_authorized(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        installation_id: Uuid,
        permission_key: &str,
    ) -> Result<bool, ArtifactPermissionAssignmentError> {
        if tenant_id.is_nil() || user_id.is_nil() || installation_id.is_nil() {
            return Err(ArtifactPermissionAssignmentError::InvalidCommand(
                "authorization identity must be present",
            ));
        }
        validate_permission_key(permission_key)?;
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let tenant_scope = format!("tenant:{tenant_id}");
        let sql = placeholders(
            backend,
            "SELECT 1 FROM users u INNER JOIN tenants t ON t.id = u.tenant_id INNER JOIN user_roles ur ON ur.user_id = u.id INNER JOIN roles r ON r.id = ur.role_id INNER JOIN rbac_artifact_role_permissions arp ON arp.role_id = r.id AND arp.tenant_id = r.tenant_id INNER JOIN rbac_artifact_permission_definitions apd ON apd.id = arp.artifact_permission_id AND apd.scope_key = arp.permission_scope_key WHERE u.id = {user_id} AND u.tenant_id = {tenant_id} AND u.status = 'active' AND t.is_active = TRUE AND r.tenant_id = {tenant_id} AND apd.installation_id = {installation_id} AND apd.permission_key = {permission_key} AND (apd.scope_key = 'platform' OR apd.scope_key = {tenant_scope}) LIMIT 1",
        );
        Ok(self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![
                    uuid_value(backend, user_id),
                    uuid_value(backend, tenant_id),
                    uuid_value(backend, installation_id),
                    permission_key.into(),
                    tenant_scope.into(),
                ],
            ))
            .await
            .map_err(database_error)?
            .is_some())
    }
}

#[derive(Debug)]
struct ArtifactPermissionIdentity {
    id: Uuid,
    scope_key: String,
    installation_id: Uuid,
    permission_key: String,
}

#[derive(Debug)]
struct StoredOperation {
    id: Uuid,
    role_id: Uuid,
    artifact_permission_id: Uuid,
    permission_scope_key: String,
    actor_id: Uuid,
    granted: bool,
}

fn validate_command(
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<(), ArtifactPermissionAssignmentError> {
    if command.tenant_id.is_nil()
        || command.role_id.is_nil()
        || command.installation_id.is_nil()
        || command.actor_id.is_nil()
    {
        return Err(ArtifactPermissionAssignmentError::InvalidCommand(
            "tenant, role, installation, and actor identities must be present",
        ));
    }
    validate_permission_key(&command.permission_key)?;
    validate_text_token(
        &command.idempotency_key,
        MAX_IDEMPOTENCY_KEY_LENGTH,
        "idempotency key",
    )
}

fn validate_permission_key(permission_key: &str) -> Result<(), ArtifactPermissionAssignmentError> {
    validate_text_token(permission_key, MAX_PERMISSION_KEY_LENGTH, "permission key")
}

fn validate_text_token(
    value: &str,
    maximum_length: usize,
    label: &'static str,
) -> Result<(), ArtifactPermissionAssignmentError> {
    if value.is_empty()
        || value.len() > maximum_length
        || value.trim() != value
        || value.chars().any(char::is_control)
    {
        return Err(ArtifactPermissionAssignmentError::InvalidCommand(label));
    }
    Ok(())
}

fn scope_key(scope: ArtifactPermissionAssignmentScope, tenant_id: Uuid) -> String {
    match scope {
        ArtifactPermissionAssignmentScope::Platform => "platform".to_string(),
        ArtifactPermissionAssignmentScope::Tenant => format!("tenant:{tenant_id}"),
    }
}

fn uuid_value(backend: DbBackend, value: Uuid) -> sea_orm::Value {
    match backend {
        DbBackend::Postgres => value.into(),
        _ => value.to_string().into(),
    }
}

fn uuid_from_row(
    backend: DbBackend,
    row: &sea_orm::QueryResult,
    column: &str,
) -> Result<Uuid, ArtifactPermissionAssignmentError> {
    match backend {
        DbBackend::Postgres => row.try_get("", column).map_err(database_error),
        DbBackend::Sqlite => {
            let value: String = row.try_get("", column).map_err(database_error)?;
            Uuid::parse_str(&value).map_err(|error| {
                ArtifactPermissionAssignmentError::Database(format!(
                    "artifact permission UUID column `{column}` contains invalid value `{value}`: {error}"
                ))
            })
        }
        backend => Err(ArtifactPermissionAssignmentError::Database(format!(
            "artifact permission assignment does not support {backend:?}"
        ))),
    }
}
fn ensure_supported_backend(backend: DbBackend) -> Result<(), ArtifactPermissionAssignmentError> {
    match backend {
        DbBackend::Postgres | DbBackend::Sqlite => Ok(()),
        backend => Err(ArtifactPermissionAssignmentError::Database(format!(
            "artifact permission assignment does not support {backend:?}"
        ))),
    }
}

/// A tenant-scoped key is independent of the actor and target role. Two
/// concurrent commands with the same key may hold different role locks.
/// Never wait on their shared unique-index entry at this late boundary.
/// The unique constraint remains authoritative, including hash collisions.
async fn lock_operation_key(
    tx: &DatabaseTransaction,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<(), ArtifactPermissionAssignmentError> {
    if tx.get_database_backend() != DbBackend::Postgres {
        return Ok(()); // SQLite already holds the writer fence.
    }
    tx.execute_unprepared(
        "LOCK TABLE rbac_artifact_role_permission_operations IN ROW EXCLUSIVE MODE NOWAIT",
    )
    .await
    .map_err(database_error)?;
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_try_advisory_xact_lock(hashtextextended('rustok:rbac-artifact-operation:' || $1::uuid::text || ':' || $2::text, 0)) AS acquired",
        vec![command.tenant_id.into(), command.idempotency_key.clone().into()],
    )).await.map_err(database_error)?
        .ok_or_else(|| database_error("artifact operation fence returned no row"))?;
    if !row
        .try_get::<bool>("", "acquired")
        .map_err(database_error)?
    {
        return Err(ArtifactPermissionAssignmentError::OperationBusy);
    }
    Ok(())
}

/// Replay and creation both require current, unfiltered receipt authority.
async fn reserve_operation_visibility(
    tx: &DatabaseTransaction,
) -> Result<(), ArtifactPermissionAssignmentError> {
    if tx.get_database_backend() == DbBackend::Postgres {
        // The claim trigger inserts into witnesses. Reserve its write mode
        // before any receipt read instead of upgrading below the key fence.
        tx.execute_unprepared(
            "LOCK TABLE rbac_artifact_operation_witnesses IN ROW EXCLUSIVE MODE NOWAIT",
        )
        .await
        .map_err(database_error)?;
        let row = tx.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_setting('transaction_isolation') = 'read committed'
              AND NOT row_security_active('rbac_artifact_role_permission_operations'::regclass)
              AND NOT row_security_active('rbac_artifact_operation_witnesses'::regclass) AS complete",
        )).await.map_err(database_error)?
            .ok_or_else(|| database_error("artifact operation visibility unavailable"))?;
        if !row
            .try_get::<bool>("", "complete")
            .map_err(database_error)?
        {
            return Err(database_error(
                "artifact operation requires current and complete receipt visibility",
            ));
        }
    }
    Ok(())
}

async fn confirm_operation_replay(
    tx: &DatabaseTransaction,
    existing: StoredOperation,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<ArtifactRolePermissionAssignmentResult, ArtifactPermissionAssignmentError> {
    let result = match_operation(existing, artifact_permission, command)?;
    if !operation_key_consumed(tx, command).await? {
        return Err(database_error(
            "artifact operation receipt has no permanent witness",
        ));
    }
    Ok(result)
}

async fn operation_key_consumed(
    tx: &DatabaseTransaction,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<bool, ArtifactPermissionAssignmentError> {
    let backend = tx.get_database_backend();
    if backend == DbBackend::Postgres {
        // This lookup happens after role/definition/key admission. Refuse
        // maintenance DDL instead of waiting on a new late relation lock.
        tx.execute_unprepared(
            "LOCK TABLE rbac_artifact_operation_witnesses IN ACCESS SHARE MODE NOWAIT",
        )
        .await
        .map_err(database_error)?;
    }
    let tenant: sea_orm::Value = match backend {
        DbBackend::Postgres => command.tenant_id.into(),
        _ => command.tenant_id.simple().to_string().into(),
    };
    Ok(tx.query_one_raw(Statement::from_sql_and_values(
        backend,
        placeholders(backend, "SELECT 1 FROM rbac_artifact_operation_witnesses WHERE tenant_id = {tenant_id} AND idempotency_key = {idempotency_key} LIMIT 1"),
        vec![tenant, command.idempotency_key.clone().into()],
    )).await.map_err(database_error)?.is_some())
}

async fn find_operation(
    transaction: &DatabaseTransaction,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<Option<StoredOperation>, ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    let sql = placeholders(
        backend,
        "SELECT id, role_id, artifact_permission_id, permission_scope_key, actor_id, granted FROM rbac_artifact_role_permission_operations WHERE tenant_id = {tenant_id} AND idempotency_key = {idempotency_key} LIMIT 1",
    );
    transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, command.tenant_id),
                command.idempotency_key.clone().into(),
            ],
        ))
        .await
        .map_err(database_error)?
        .map(|row| {
            Ok(StoredOperation {
                id: uuid_from_row(backend, &row, "id")?,
                role_id: uuid_from_row(backend, &row, "role_id")?,
                artifact_permission_id: uuid_from_row(backend, &row, "artifact_permission_id")?,
                permission_scope_key: row
                    .try_get("", "permission_scope_key")
                    .map_err(database_error)?,
                actor_id: uuid_from_row(backend, &row, "actor_id")?,
                granted: row.try_get("", "granted").map_err(database_error)?,
            })
        })
        .transpose()
}

fn match_operation(
    existing: StoredOperation,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<ArtifactRolePermissionAssignmentResult, ArtifactPermissionAssignmentError> {
    if existing.role_id != command.role_id
        || existing.artifact_permission_id != artifact_permission.id
        || existing.permission_scope_key != artifact_permission.scope_key
        || existing.actor_id != command.actor_id
        || existing.granted != command.granted
    {
        return Err(ArtifactPermissionAssignmentError::IdempotencyConflict);
    }
    Ok(ArtifactRolePermissionAssignmentResult { applied: false })
}

async fn insert_operation(
    transaction: &DatabaseTransaction,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<Option<Uuid>, ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    let operation_id = rustok_core::generate_id();
    let sql = placeholders(
        backend,
        "INSERT INTO rbac_artifact_role_permission_operations (id, tenant_id, idempotency_key, role_id, artifact_permission_id, permission_scope_key, actor_id, granted) VALUES ({id}, {tenant_id}, {idempotency_key}, {role_id}, {artifact_permission_id}, {permission_scope_key}, {actor_id}, {granted}) ON CONFLICT (tenant_id, idempotency_key) DO NOTHING",
    );
    let result = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, operation_id),
                uuid_value(backend, command.tenant_id),
                command.idempotency_key.clone().into(),
                uuid_value(backend, command.role_id),
                uuid_value(backend, artifact_permission.id),
                artifact_permission.scope_key.clone().into(),
                uuid_value(backend, command.actor_id),
                command.granted.into(),
            ],
        ))
        .await
        .map_err(database_error)?;
    match result.rows_affected() {
        0 => Ok(None),
        1 => Ok(Some(operation_id)),
        _ => Err(database_error(
            "unexpected artifact operation insert row count",
        )),
    }
}

// Protect actor identity before roles on PostgreSQL, including owner-only
// calls. The authenticated host has already locked and validated the user.
async fn lock_assignment_actor(
    transaction: &DatabaseTransaction,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<(), ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    if backend == DbBackend::Postgres {
        transaction
            .execute_unprepared("LOCK TABLE users IN ROW SHARE MODE NOWAIT")
            .await
            .map_err(database_error)?;
    }
    let sql = placeholders(
        backend,
        match backend {
            DbBackend::Postgres => {
                "SELECT 1 FROM users WHERE id = {actor_id} AND tenant_id = {tenant_id} FOR KEY SHARE NOWAIT"
            }
            _ => "SELECT 1 FROM users WHERE id = {actor_id} AND tenant_id = {tenant_id}",
        },
    );
    if transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, command.actor_id),
                uuid_value(backend, command.tenant_id),
            ],
        ))
        .await
        .map_err(database_error)?
        .is_none()
    {
        return Err(ArtifactPermissionAssignmentError::InvalidCommand(
            "actor does not exist in the requested tenant",
        ));
    }
    Ok(())
}

async fn role_exists(
    transaction: &DatabaseTransaction,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<bool, ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    // Serialize against role deletion even for trusted owner-only callers.
    if backend == DbBackend::Postgres {
        transaction
            .execute_unprepared("LOCK TABLE roles IN ROW SHARE MODE NOWAIT")
            .await
            .map_err(database_error)?;
    }
    let sql = placeholders(
        backend,
        match backend {
            sea_orm::DbBackend::Postgres => {
                "SELECT 1 FROM roles WHERE id = {role_id} AND tenant_id = {tenant_id} FOR UPDATE NOWAIT"
            }
            _ => {
                "UPDATE roles SET id = id WHERE id = {role_id} AND tenant_id = {tenant_id} RETURNING id"
            }
        },
    );
    Ok(transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, command.role_id),
                uuid_value(backend, command.tenant_id),
            ],
        ))
        .await
        .map_err(database_error)?
        .is_some())
}

async fn resolve_artifact_permission_identity(
    transaction: &DatabaseTransaction,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<ArtifactPermissionIdentity, ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    let requested_scope_key = scope_key(command.scope, command.tenant_id);
    if backend == DbBackend::Postgres {
        transaction
            .execute_unprepared(
                "LOCK TABLE rbac_artifact_permission_definitions IN ROW SHARE MODE NOWAIT",
            )
            .await
            .map_err(database_error)?;
    }
    let sql = placeholders(
        backend,
        // Definitions are immutable, but a concurrent delete must not
        // invalidate the exact parent between resolution and receipt/write.
        match backend {
            DbBackend::Postgres => {
                "SELECT id, scope_key, installation_id, permission_key FROM rbac_artifact_permission_definitions WHERE scope_key = {scope_key} AND installation_id = {installation_id} AND permission_key = {permission_key} LIMIT 1 FOR KEY SHARE NOWAIT"
            }
            _ => {
                "SELECT id, scope_key, installation_id, permission_key FROM rbac_artifact_permission_definitions WHERE scope_key = {scope_key} AND installation_id = {installation_id} AND permission_key = {permission_key} LIMIT 1"
            }
        },
    );
    transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                requested_scope_key.into(),
                uuid_value(backend, command.installation_id),
                command.permission_key.clone().into(),
            ],
        ))
        .await
        .map_err(database_error)?
        .map(|row| {
            Ok(ArtifactPermissionIdentity {
                id: uuid_from_row(backend, &row, "id")?,
                scope_key: row.try_get("", "scope_key").map_err(database_error)?,
                installation_id: uuid_from_row(backend, &row, "installation_id")?,
                permission_key: row.try_get("", "permission_key").map_err(database_error)?,
            })
        })
        .transpose()?
        .ok_or(ArtifactPermissionAssignmentError::PermissionNotRegistered)
}

/// The caller already holds the actor/target role and definition fences.
/// Grant writers share the role fence. Reserve the actual DML relation mode
/// and require a current complete view before reading the old state.
async fn reserve_assignment_state_write(
    tx: &DatabaseTransaction,
) -> Result<(), ArtifactPermissionAssignmentError> {
    if tx.get_database_backend() == DbBackend::Postgres {
        tx.execute_unprepared(
            "LOCK TABLE rbac_artifact_role_permissions IN ROW EXCLUSIVE MODE NOWAIT",
        )
        .await
        .map_err(database_error)?;
        let row = tx.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('rbac_artifact_role_permissions'::regclass) AS complete",
        )).await.map_err(database_error)?
            .ok_or_else(|| database_error("artifact grant visibility unavailable"))?;
        if !row
            .try_get::<bool>("", "complete")
            .map_err(database_error)?
        {
            return Err(database_error(
                "artifact grant mutation requires current and complete visibility",
            ));
        }
    }
    Ok(())
}

async fn assignment_state_on(
    tx: &DatabaseTransaction,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<bool, ArtifactPermissionAssignmentError> {
    let backend = tx.get_database_backend();
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend,
        placeholders(backend,
            "SELECT permission_scope_key FROM rbac_artifact_role_permissions WHERE tenant_id = {tenant_id} AND role_id = {role_id} AND artifact_permission_id = {artifact_permission_id}"),
        vec![
            uuid_value(backend, command.tenant_id),
            uuid_value(backend, command.role_id),
            uuid_value(backend, artifact_permission.id),
        ],
    )).await.map_err(database_error)?;
    match row {
        None => Ok(false),
        Some(row) => {
            let scope: String = row
                .try_get("", "permission_scope_key")
                .map_err(database_error)?;
            if scope != artifact_permission.scope_key {
                return Err(database_error(
                    "artifact grant has contradictory permission scope",
                ));
            }
            Ok(true)
        }
    }
}

async fn grant_permission(
    transaction: &DatabaseTransaction,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<bool, ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    let sql = placeholders(
        backend,
        "INSERT INTO rbac_artifact_role_permissions (id, tenant_id, role_id, artifact_permission_id, permission_scope_key, granted_by_actor_id) VALUES ({id}, {tenant_id}, {role_id}, {artifact_permission_id}, {permission_scope_key}, {actor_id}) ON CONFLICT (tenant_id, role_id, artifact_permission_id) DO NOTHING",
    );
    let result = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, rustok_core::generate_id()),
                uuid_value(backend, command.tenant_id),
                uuid_value(backend, command.role_id),
                uuid_value(backend, artifact_permission.id),
                artifact_permission.scope_key.clone().into(),
                uuid_value(backend, command.actor_id),
            ],
        ))
        .await
        .map_err(database_error)?;
    Ok(result.rows_affected() == 1)
}

async fn revoke_permission(
    transaction: &DatabaseTransaction,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> Result<bool, ArtifactPermissionAssignmentError> {
    let backend = transaction.get_database_backend();
    let sql = placeholders(
        backend,
        "DELETE FROM rbac_artifact_role_permissions WHERE tenant_id = {tenant_id} AND role_id = {role_id} AND artifact_permission_id = {artifact_permission_id} AND permission_scope_key = {permission_scope_key}",
    );
    let result = transaction
        .execute_raw(Statement::from_sql_and_values(
            backend,
            sql,
            vec![
                uuid_value(backend, command.tenant_id),
                uuid_value(backend, command.role_id),
                uuid_value(backend, artifact_permission.id),
                artifact_permission.scope_key.clone().into(),
            ],
        ))
        .await
        .map_err(database_error)?;
    Ok(result.rows_affected() == 1)
}

fn assignment_event(
    operation_id: Uuid,
    artifact_permission: &ArtifactPermissionIdentity,
    command: &ArtifactRolePermissionAssignmentCommand,
) -> RbacArtifactPermissionEvent {
    RbacArtifactPermissionEvent::AssignmentChanged {
        operation_id,
        artifact_permission_id: artifact_permission.id,
        role_id: command.role_id,
        installation_id: artifact_permission.installation_id,
        permission_key: artifact_permission.permission_key.clone(),
        granted: command.granted,
    }
}

fn placeholders(backend: DbBackend, template: &str) -> String {
    let mut sql = template.to_string();
    let mut names = Vec::new();
    while let Some(start) = sql.find('{') {
        let Some(offset) = sql[start..].find('}') else {
            break;
        };
        let end = start + offset;
        let name = sql[start + 1..end].to_string();
        let index = match names.iter().position(|known| known == &name) {
            Some(index) => index,
            None => {
                names.push(name);
                names.len() - 1
            }
        };
        let placeholder = match backend {
            DbBackend::Sqlite => format!("?{}", index + 1),
            _ => format!("${}", index + 1),
        };
        sql.replace_range(start..=end, &placeholder);
    }
    sql
}

fn database_error(error: impl std::fmt::Display) -> ArtifactPermissionAssignmentError {
    ArtifactPermissionAssignmentError::Database(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(
        scope: ArtifactPermissionAssignmentScope,
    ) -> ArtifactRolePermissionAssignmentCommand {
        ArtifactRolePermissionAssignmentCommand {
            tenant_id: Uuid::new_v4(),
            role_id: Uuid::new_v4(),
            scope,
            installation_id: Uuid::new_v4(),
            permission_key: "sample.events.handle".to_string(),
            actor_id: Uuid::new_v4(),
            granted: true,
            idempotency_key: "grant-1".to_string(),
        }
    }

    #[test]
    fn assignment_validation_rejects_nil_installation_and_invalid_key() {
        let mut invalid_installation = command(ArtifactPermissionAssignmentScope::Tenant);
        invalid_installation.installation_id = Uuid::nil();
        assert!(matches!(
            validate_command(&invalid_installation),
            Err(ArtifactPermissionAssignmentError::InvalidCommand(
                "tenant, role, installation, and actor identities must be present"
            ))
        ));

        let mut invalid_key = command(ArtifactPermissionAssignmentScope::Tenant);
        invalid_key.permission_key = " sample.events.handle".to_string();
        assert!(matches!(
            validate_command(&invalid_key),
            Err(ArtifactPermissionAssignmentError::InvalidCommand(
                "permission key"
            ))
        ));
    }

    #[test]
    fn assignment_scope_uses_trusted_tenant_without_fallback() {
        let tenant_id = Uuid::new_v4();
        assert_eq!(
            scope_key(ArtifactPermissionAssignmentScope::Platform, tenant_id),
            "platform"
        );
        assert_eq!(
            scope_key(ArtifactPermissionAssignmentScope::Tenant, tenant_id),
            format!("tenant:{tenant_id}")
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_operation_key_fence_rejects_late_same_key_contention() {
        use sea_orm::Database;
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("rbac_operation_fence_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; CREATE TABLE {schema}.rbac_artifact_role_permission_operations (id UUID PRIMARY KEY)"
        )).await.unwrap();

        let original = command(ArtifactPermissionAssignmentScope::Tenant);
        let holder = db.begin().await.unwrap();
        holder
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        lock_operation_key(&holder, &original).await.unwrap();
        lock_operation_key(&holder, &original).await.unwrap();

        let mut competing = original.clone();
        competing.role_id = Uuid::new_v4();
        competing.actor_id = Uuid::new_v4();
        let contender = db.begin().await.unwrap();
        contender
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(
                Duration::from_secs(3),
                lock_operation_key(&contender, &competing)
            )
            .await
            .expect("late receipt fence must not wait"),
            Err(ArtifactPermissionAssignmentError::OperationBusy),
        );
        contender.rollback().await.unwrap();

        let unrelated = db.begin().await.unwrap();
        unrelated
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        competing.tenant_id = Uuid::new_v4();
        lock_operation_key(&unrelated, &competing).await.unwrap();
        competing.tenant_id = original.tenant_id;
        competing.idempotency_key = "different-key".into();
        lock_operation_key(&unrelated, &competing).await.unwrap();
        unrelated.rollback().await.unwrap();
        holder.rollback().await.unwrap();

        let fresh = db.begin().await.unwrap();
        fresh
            .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await
            .unwrap();
        lock_operation_key(&fresh, &original).await.unwrap();
        fresh.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_RBAC_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_runtime_grants_reject_stale_snapshot_and_late_relation_contention() {
        use sea_orm::{Database, IsolationLevel};
        use std::time::Duration;

        let db = Database::connect(std::env::var("RUSTOK_RBAC_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("rbac_runtime_grants_{}", Uuid::new_v4().simple());
        let tenant = Uuid::new_v4();
        let actor = Uuid::new_v4();
        let role = Uuid::new_v4();
        let installation = Uuid::new_v4();
        let permission = Uuid::new_v4();
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = db.begin().await.unwrap();
        setup.execute_unprepared(&format!(
            "SET LOCAL search_path TO {schema};
             CREATE TABLE tenants (id UUID PRIMARY KEY, is_active BOOLEAN NOT NULL);
             CREATE TABLE users (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, status TEXT NOT NULL);
             CREATE TABLE roles (id UUID PRIMARY KEY, tenant_id UUID NOT NULL, slug TEXT NOT NULL, grant_revision BIGINT NOT NULL);
             CREATE TABLE user_roles (user_id UUID NOT NULL, role_id UUID NOT NULL);
             CREATE TABLE rbac_artifact_role_permissions (role_id UUID NOT NULL, tenant_id UUID NOT NULL, artifact_permission_id UUID NOT NULL, permission_scope_key TEXT NOT NULL);
             CREATE TABLE rbac_artifact_permission_definitions (id UUID PRIMARY KEY, scope_key TEXT NOT NULL, installation_id UUID NOT NULL, module_slug TEXT NOT NULL, release_digest TEXT NOT NULL, permission_key TEXT NOT NULL);
             INSERT INTO tenants VALUES ('{tenant}', TRUE);
             INSERT INTO users VALUES ('{actor}', '{tenant}', 'active');
             INSERT INTO roles VALUES ('{role}', '{tenant}', 'custom', 0);
             INSERT INTO user_roles VALUES ('{actor}', '{role}');
             INSERT INTO rbac_artifact_permission_definitions VALUES ('{permission}', 'platform', '{installation}', 'sample', 'digest', 'sample.events.handle');
             INSERT INTO rbac_artifact_role_permissions VALUES ('{role}', '{tenant}', '{permission}', 'platform')"
        )).await.unwrap();
        setup.commit().await.unwrap();

        async fn fence(tx: &DatabaseTransaction, schema: &str, tenant: Uuid, actor: Uuid) {
            tx.execute_unprepared(&format!(
                "SET LOCAL search_path TO {schema}; SELECT id FROM users WHERE id = '{actor}' FOR UPDATE"
            )).await.unwrap();
            crate::lock_actor_role_grants_on(tx, tenant, actor)
                .await
                .unwrap();
        }

        let fresh = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        fence(&fresh, &schema, tenant, actor).await;
        assert_eq!(
            SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
                &fresh,
                tenant,
                actor,
                installation,
                ArtifactPermissionAssignmentScope::Platform,
                "sample",
                "digest",
            )
            .await
            .unwrap(),
            vec!["sample.events.handle".to_string()]
        );
        fresh.rollback().await.unwrap();

        // Establish a stale snapshot without holding row fences, then revoke
        // under the same role lock used by the grant owner. Static revision
        // deliberately does not change.
        let stale = db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await
            .unwrap();
        stale
            .execute_unprepared(&format!(
                "SET LOCAL search_path TO {schema}; SELECT 1 FROM rbac_artifact_role_permissions"
            ))
            .await
            .unwrap();
        let writer = db.begin().await.unwrap();
        writer
            .execute_unprepared(&format!(
            "SET LOCAL search_path TO {schema}; SELECT id FROM roles WHERE id = '{role}' FOR UPDATE;
             DELETE FROM rbac_artifact_role_permissions"
        ))
            .await
            .unwrap();
        writer.commit().await.unwrap();
        fence(&stale, &schema, tenant, actor).await;
        let error = SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
            &stale,
            tenant,
            actor,
            installation,
            ArtifactPermissionAssignmentScope::Platform,
            "sample",
            "digest",
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("current and complete grant visibility"),
            "{error}"
        );
        stale.rollback().await.unwrap();

        let fresh = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        fence(&fresh, &schema, tenant, actor).await;
        let holder = db.begin().await.unwrap();
        holder.execute_unprepared(&format!(
            "SET LOCAL search_path TO {schema}; LOCK TABLE rbac_artifact_permission_definitions IN ACCESS EXCLUSIVE MODE"
        )).await.unwrap();
        fresh
            .execute_unprepared("SET LOCAL lock_timeout = '8s'")
            .await
            .unwrap();
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
                &fresh,
                tenant,
                actor,
                installation,
                ArtifactPermissionAssignmentScope::Platform,
                "sample",
                "digest",
            ),
        )
        .await
        .expect("late definition relation fence must not wait")
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("could not obtain lock on relation"),
            "{error}"
        );
        fresh.rollback().await.unwrap();
        holder.rollback().await.unwrap();

        let fresh = db
            .begin_with_config(Some(IsolationLevel::ReadCommitted), None)
            .await
            .unwrap();
        fence(&fresh, &schema, tenant, actor).await;
        assert!(
            SeaOrmArtifactPermissionAuthorizer::authorized_keys_on(
                &fresh,
                tenant,
                actor,
                installation,
                ArtifactPermissionAssignmentScope::Platform,
                "sample",
                "digest",
            )
            .await
            .unwrap()
            .is_empty()
        );
        fresh.rollback().await.unwrap();
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[test]
    fn exact_operation_retry_is_not_applied_twice() {
        let command = command(ArtifactPermissionAssignmentScope::Tenant);
        let artifact_permission = ArtifactPermissionIdentity {
            id: Uuid::new_v4(),
            scope_key: scope_key(command.scope, command.tenant_id),
            installation_id: command.installation_id,
            permission_key: command.permission_key.clone(),
        };
        let result = match_operation(
            StoredOperation {
                id: Uuid::new_v4(),
                role_id: command.role_id,
                artifact_permission_id: artifact_permission.id,
                permission_scope_key: artifact_permission.scope_key.clone(),
                actor_id: command.actor_id,
                granted: command.granted,
            },
            &artifact_permission,
            &command,
        )
        .expect("exact retry");
        assert!(!result.applied);
    }

    #[test]
    fn assignment_event_retains_operation_and_exact_permission_identity() {
        let command = command(ArtifactPermissionAssignmentScope::Platform);
        let operation_id = Uuid::new_v4();
        let artifact_permission = ArtifactPermissionIdentity {
            id: Uuid::new_v4(),
            scope_key: "platform".to_string(),
            installation_id: command.installation_id,
            permission_key: command.permission_key.clone(),
        };
        assert_eq!(
            assignment_event(operation_id, &artifact_permission, &command),
            RbacArtifactPermissionEvent::AssignmentChanged {
                operation_id,
                artifact_permission_id: artifact_permission.id,
                role_id: command.role_id,
                installation_id: artifact_permission.installation_id,
                permission_key: artifact_permission.permission_key,
                granted: command.granted,
            }
        );
    }
}

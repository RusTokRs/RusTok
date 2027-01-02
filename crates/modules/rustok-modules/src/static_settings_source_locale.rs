//! Explicit authoring-locale provenance for static module Settings.
//!
//! A source locale is never inferred from runtime fallback or a tenant default
//! at read time. An owner command binds one canonical `TenantLocale` to the
//! latest content-free `base_projection` revision. Target-only localized writes
//! may advance the shared owner revision without invalidating that provenance;
//! the next base Settings write does invalidate it until explicitly reaffirmed.

use rustok_api::{PortError, TenantLocale};
use rustok_outbox_storage::idempotency::{self, Admission};
use sea_orm::{ConnectionTrait, DatabaseConnection, Statement, TransactionTrait};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::ModuleCommandContext;
use crate::backend::SupportedBackend;
use crate::data::configure_tenant_scope;
use crate::operation_store::{StaticTenantLifecycleStore, StaticTenantLifecycleStoreError};
use crate::static_settings_localization::{
    StaticSettingsLocalizationError, StaticSettingsLocalizationRegistry,
    StaticSettingsLocalizationService, StaticSettingsLocalizedSourceSnapshot,
};

const OWNER_SLUG: &str = "modules.static_settings_source_locale";
const ASSIGN_OPERATION: &str = "assign_source_locale";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticSettingsSourceLocaleRecord {
    pub tenant_id: Uuid,
    pub module_slug: String,
    pub locale: String,
    /// Owner revision of the content-free `base_projection` change that this
    /// locale assignment describes. It is intentionally not the current shared
    /// owner revision because target-only applies advance that clock too.
    pub base_projection_revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticSettingsSourceLocaleAssignCommand {
    pub tenant_id: Uuid,
    pub locale: String,
    pub expected_owner_revision: u64,
    pub context: ModuleCommandContext,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaticSettingsAuthoritativeSourceSnapshot {
    pub source_locale: String,
    pub source: StaticSettingsLocalizedSourceSnapshot,
}

#[derive(Serialize)]
struct AssignReceiptRequest<'a> {
    module_slug: &'a str,
    locale: &'a str,
    expected_owner_revision: u64,
    // Actor is the replay-principal boundary; trace/correlation are not.
    actor_id: Uuid,
}

#[derive(Debug, Error)]
pub enum StaticSettingsSourceLocaleError {
    #[error("static Settings source-locale ownership requires a valid tenant command identity")]
    InvalidIdentity,
    #[error("static Settings source locale must be an exact canonical tenant locale")]
    InvalidLocale,
    #[error("static Settings source locale is not assigned for `{0}`")]
    SourceLocaleUnassigned(String),
    #[error(
        "static Settings source locale for `{module_slug}` belongs to base projection revision {recorded}, latest base projection revision is {current}"
    )]
    SourceLocaleStale {
        module_slug: String,
        recorded: u64,
        current: u64,
    },
    #[error("static Settings source snapshot changed while locale provenance was being verified")]
    SourceSnapshotUnstable,
    #[error(
        "static Settings owner revision conflict for `{module_slug}`: expected {expected}, current {current}"
    )]
    OwnerRevisionConflict {
        module_slug: String,
        expected: u64,
        current: u64,
    },
    #[error("static Settings owner operation is already active for `{0}`")]
    OwnerOperationInProgress(String),
    #[error("static Settings source locale is blocked by an unresolved module transition")]
    TransitionInProgress,
    #[error("static Settings source-locale owner state is inconsistent: {0}")]
    InconsistentState(String),
    #[error("static Settings source-locale persistence failed: {0}")]
    Database(String),
    #[error(transparent)]
    Localization(#[from] StaticSettingsLocalizationError),
    #[error(transparent)]
    OperationReceipt(PortError),
}

#[derive(Clone)]
pub struct StaticSettingsSourceLocaleService {
    db: DatabaseConnection,
}

impl StaticSettingsSourceLocaleService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    /// Returns the persisted provenance row without pretending that a stale
    /// assignment is authoritative for the latest base projection.
    pub async fn read_source_locale(
        &self,
        tenant_id: Uuid,
        registry: &StaticSettingsLocalizationRegistry,
    ) -> Result<Option<StaticSettingsSourceLocaleRecord>, StaticSettingsSourceLocaleError> {
        validate_tenant(tenant_id)?;
        let transaction = self.db.begin().await.map_err(database_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(|error| database_error(error.to_string()))?;
        let record = load_source_locale(&transaction, tenant_id, registry.module_slug()).await?;
        if let Some(record) = &record {
            ensure_stored_locale_is_canonical(&record.locale)?;
        }
        transaction.commit().await.map_err(database_error)?;
        Ok(record)
    }

    /// Returns localizable Settings copy only when an explicit source locale is
    /// bound to the latest base projection. The shared owner revision still
    /// guards snapshot stability and future apply CAS, but target-only writes do
    /// not make source-locale provenance stale.
    pub async fn authoritative_source_snapshot(
        &self,
        tenant_id: Uuid,
        registry: &StaticSettingsLocalizationRegistry,
    ) -> Result<StaticSettingsAuthoritativeSourceSnapshot, StaticSettingsSourceLocaleError> {
        validate_tenant(tenant_id)?;
        let source = StaticSettingsLocalizationService::new(self.db.clone())
            .source_snapshot(tenant_id, registry)
            .await
            .map_err(StaticSettingsSourceLocaleError::Localization)?;

        let transaction = self.db.begin().await.map_err(database_error)?;
        configure_tenant_scope(&transaction, tenant_id)
            .await
            .map_err(|error| database_error(error.to_string()))?;
        let owner_before =
            StaticTenantLifecycleStore::snapshot(&transaction, tenant_id, registry.module_slug())
                .await
                .map_err(map_owner_error)?;
        if owner_before.active_idempotency_key.is_some() {
            return Err(StaticSettingsSourceLocaleError::OwnerOperationInProgress(
                registry.module_slug().to_string(),
            ));
        }
        if owner_before.revision != source.owner_revision {
            return Err(StaticSettingsSourceLocaleError::SourceSnapshotUnstable);
        }

        let record = load_source_locale(&transaction, tenant_id, registry.module_slug())
            .await?
            .ok_or_else(|| {
                StaticSettingsSourceLocaleError::SourceLocaleUnassigned(
                    registry.module_slug().to_string(),
                )
            })?;
        ensure_stored_locale_is_canonical(&record.locale)?;
        let latest_base_projection_revision =
            load_latest_base_projection_revision(&transaction, tenant_id, registry.module_slug())
                .await?
                .ok_or_else(|| {
                    StaticSettingsSourceLocaleError::InconsistentState(
                        "source-locale provenance exists without base-projection change evidence"
                            .to_string(),
                    )
                })?;
        if record.base_projection_revision != latest_base_projection_revision {
            return Err(StaticSettingsSourceLocaleError::SourceLocaleStale {
                module_slug: registry.module_slug().to_string(),
                recorded: record.base_projection_revision,
                current: latest_base_projection_revision,
            });
        }

        let owner_after =
            StaticTenantLifecycleStore::snapshot(&transaction, tenant_id, registry.module_slug())
                .await
                .map_err(map_owner_error)?;
        if owner_after.active_idempotency_key.is_some()
            || owner_after.revision != owner_before.revision
        {
            return Err(StaticSettingsSourceLocaleError::SourceSnapshotUnstable);
        }
        transaction.commit().await.map_err(database_error)?;

        Ok(StaticSettingsAuthoritativeSourceSnapshot {
            source_locale: record.locale,
            source,
        })
    }

    /// Explicitly assigns one canonical source locale. The assignment itself is
    /// a source-projection invalidation, so it records a content-free
    /// `base_projection` change at the next shared owner revision in the same
    /// transaction. Later target-only applies leave that base-projection clock
    /// untouched; a later base Settings write advances it and makes the locale
    /// assignment stale.
    pub async fn assign_source_locale(
        &self,
        registry: &StaticSettingsLocalizationRegistry,
        command: StaticSettingsSourceLocaleAssignCommand,
    ) -> Result<StaticSettingsSourceLocaleRecord, StaticSettingsSourceLocaleError> {
        validate_assign_command(&command)?;
        let rollout_revision = crate::distribution_rollout::settings_rollout_revision(&self.db)
            .await
            .map_err(map_settings_transition_fence_error)?;
        let locale = canonical_locale(&command.locale)?;
        let receipt_request = AssignReceiptRequest {
            module_slug: registry.module_slug(),
            locale: &locale,
            expected_owner_revision: command.expected_owner_revision,
            actor_id: command.context.actor_id,
        };
        let lease = match idempotency::admit(
            &self.db,
            idempotency::OwnerOperationScope::Tenant(command.tenant_id),
            OWNER_SLUG,
            &command.context.idempotency_key.to_string(),
            ASSIGN_OPERATION,
            &receipt_request,
        )
        .await
        .map_err(StaticSettingsSourceLocaleError::OperationReceipt)?
        {
            Admission::Replay(value) => {
                return serde_json::from_value(value).map_err(|error| {
                    StaticSettingsSourceLocaleError::OperationReceipt(
                        PortError::invariant_violation(
                            "modules.static_settings_source_locale_receipt_corrupt",
                            error.to_string(),
                        ),
                    )
                });
            }
            Admission::ReplayError(error) => {
                return Err(StaticSettingsSourceLocaleError::OperationReceipt(error));
            }
            Admission::Run(lease) => lease,
        };

        if let Err(error) = crate::settings_claim::claim(
            &self.db,
            command.tenant_id,
            registry.module_slug(),
            command.expected_owner_revision,
            lease,
        )
        .await
        .map_err(map_settings_claim_error)
        {
            // A transport error can arrive after the claim was committed.
            // Keep the request fingerprint until ownership is reconciled.
            if !matches!(
                error,
                StaticSettingsSourceLocaleError::Database(_)
                    | StaticSettingsSourceLocaleError::OperationReceipt(_)
                    | StaticSettingsSourceLocaleError::OwnerOperationInProgress(_)
            ) {
                fail_receipt(&self.db, lease, &error).await?;
            }
            return Err(error);
        }

        let transaction = match crate::backend::begin_fenced_transaction(&self.db).await {
            Ok(transaction) => transaction,
            Err(error) => {
                let error = database_error(error);
                abandon_claim_and_fail(&self.db, registry.module_slug(), &command, lease, &error)
                    .await?;
                return Err(error);
            }
        };

        let result = async {
            configure_tenant_scope(&transaction, command.tenant_id)
                .await
                .map_err(|error| database_error(error.to_string()))?;
            crate::settings_claim::lock_receipt(&transaction, lease)
                .await
                .map_err(map_settings_claim_error)?;
            crate::settings_transition_fence::lock_and_check_at(
                &transaction,
                command.tenant_id,
                registry.module_slug(),
                Some(rollout_revision),
            )
            .await
            .map_err(map_settings_transition_fence_error)?;
            let next_owner_revision =
                command
                    .expected_owner_revision
                    .checked_add(1)
                    .ok_or_else(|| {
                        StaticSettingsSourceLocaleError::InconsistentState(
                            "static Settings owner revision overflow".to_string(),
                        )
                    })?;

            persist_source_locale(
                &transaction,
                command.tenant_id,
                registry.module_slug(),
                &locale,
                next_owner_revision,
            )
            .await?;
            persist_source_projection_change(
                &transaction,
                command.tenant_id,
                registry.module_slug(),
                next_owner_revision,
            )
            .await?;

            let advanced_owner_revision = StaticTenantLifecycleStore::advance_settings(
                &transaction,
                command.tenant_id,
                registry.module_slug(),
                command.expected_owner_revision,
                lease.token,
            )
            .await
            .map_err(map_owner_error)?;
            if advanced_owner_revision != next_owner_revision {
                return Err(StaticSettingsSourceLocaleError::InconsistentState(
                    "static Settings owner revision advanced unexpectedly".to_string(),
                ));
            }
            crate::settings_claim::release_in_transaction(
                &transaction,
                command.tenant_id,
                registry.module_slug(),
                lease,
            )
            .await
            .map_err(map_settings_claim_error)?;

            let record = StaticSettingsSourceLocaleRecord {
                tenant_id: command.tenant_id,
                module_slug: registry.module_slug().to_string(),
                locale: locale.clone(),
                base_projection_revision: next_owner_revision,
            };
            idempotency::complete(&transaction, lease, &record)
                .await
                .map_err(StaticSettingsSourceLocaleError::OperationReceipt)?;
            Ok::<_, StaticSettingsSourceLocaleError>(record)
        }
        .await;

        match result {
            Ok(record) => {
                transaction.commit().await.map_err(database_error)?;
                Ok(record)
            }
            Err(error) => {
                if let Err(rollback_err) = transaction.rollback().await {
                    // Outcome is unknown: retain both claim and receipt.
                    return Err(StaticSettingsSourceLocaleError::Database(format!(
                        "{error}; additionally, rollback of static settings source locale failed: {rollback_err}"
                    )));
                }
                abandon_claim_and_fail(&self.db, registry.module_slug(), &command, lease, &error)
                    .await?;
                Err(error)
            }
        }
    }
}

async fn load_source_locale<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<Option<StaticSettingsSourceLocaleRecord>, StaticSettingsSourceLocaleError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(database_error)?;
    connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            match backend {
                SupportedBackend::Postgres => {
                    "SELECT locale, base_projection_revision FROM module_static_settings_source_locales \
                     WHERE tenant_id = $1 AND module_slug = $2 LIMIT 1"
                }
                SupportedBackend::Sqlite => {
                    "SELECT locale, base_projection_revision FROM module_static_settings_source_locales \
                     WHERE tenant_id = ?1 AND module_slug = ?2 LIMIT 1"
                }
            },
            vec![tenant_id.into(), module_slug.into()],
        ))
        .await
        .map_err(database_error)?
        .map(|row| {
            Ok(StaticSettingsSourceLocaleRecord {
                tenant_id,
                module_slug: module_slug.to_string(),
                locale: row.try_get("", "locale").map_err(database_error)?,
                base_projection_revision: positive_revision(&row, "base_projection_revision")?,
            })
        })
        .transpose()
}

async fn load_latest_base_projection_revision<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    module_slug: &str,
) -> Result<Option<u64>, StaticSettingsSourceLocaleError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(database_error)?;
    connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            match backend {
                SupportedBackend::Postgres => {
                    "SELECT owner_revision FROM module_static_settings_changes \
                     WHERE tenant_id = $1 AND module_slug = $2 AND change_kind = 'base_projection' \
                     ORDER BY change_seq DESC LIMIT 1"
                }
                SupportedBackend::Sqlite => {
                    "SELECT owner_revision FROM module_static_settings_changes \
                     WHERE tenant_id = ?1 AND module_slug = ?2 AND change_kind = 'base_projection' \
                     ORDER BY change_seq DESC LIMIT 1"
                }
            },
            vec![tenant_id.into(), module_slug.into()],
        ))
        .await
        .map_err(database_error)?
        .map(|row| positive_revision(&row, "owner_revision"))
        .transpose()
}

async fn persist_source_locale<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    module_slug: &str,
    locale: &str,
    base_projection_revision: u64,
) -> Result<(), StaticSettingsSourceLocaleError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(database_error)?;
    connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            match backend {
                SupportedBackend::Postgres => {
                    "INSERT INTO module_static_settings_source_locales \
                     (tenant_id, module_slug, locale, base_projection_revision, created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, NOW(), NOW()) \
                     ON CONFLICT (tenant_id, module_slug) DO UPDATE SET \
                     locale = EXCLUDED.locale, base_projection_revision = EXCLUDED.base_projection_revision, updated_at = NOW()"
                }
                SupportedBackend::Sqlite => {
                    "INSERT INTO module_static_settings_source_locales \
                     (tenant_id, module_slug, locale, base_projection_revision, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP) \
                     ON CONFLICT (tenant_id, module_slug) DO UPDATE SET \
                     locale = excluded.locale, base_projection_revision = excluded.base_projection_revision, updated_at = CURRENT_TIMESTAMP"
                }
            },
            vec![
                tenant_id.into(),
                module_slug.into(),
                locale.into(),
                revision_value(base_projection_revision)?,
            ],
        ))
        .await
        .map_err(database_error)?;
    Ok(())
}

async fn persist_source_projection_change<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    module_slug: &str,
    owner_revision: u64,
) -> Result<(), StaticSettingsSourceLocaleError> {
    let backend =
        SupportedBackend::new(connection.get_database_backend()).map_err(database_error)?;
    connection
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            match backend {
                SupportedBackend::Postgres => {
                    "INSERT INTO module_static_settings_changes \
                     (tenant_id, module_slug, change_kind, field_id, locale, owner_revision, target_revision, created_at) \
                     VALUES ($1, $2, 'base_projection', NULL, NULL, $3, NULL, NOW())"
                }
                SupportedBackend::Sqlite => {
                    "INSERT INTO module_static_settings_changes \
                     (tenant_id, module_slug, change_kind, field_id, locale, owner_revision, target_revision, created_at) \
                     VALUES (?1, ?2, 'base_projection', NULL, NULL, ?3, NULL, CURRENT_TIMESTAMP)"
                }
            },
            vec![
                tenant_id.into(),
                module_slug.into(),
                revision_value(owner_revision)?,
            ],
        ))
        .await
        .map_err(database_error)?;
    Ok(())
}

async fn abandon_claim_and_fail(
    database: &DatabaseConnection,
    module_slug: &str,
    command: &StaticSettingsSourceLocaleAssignCommand,
    lease: idempotency::Lease,
    error: &StaticSettingsSourceLocaleError,
) -> Result<(), StaticSettingsSourceLocaleError> {
    if let Err(release_error) =
        crate::settings_claim::abandon(database, command.tenant_id, module_slug, lease).await
    {
        // Keep the processing receipt if aggregate cleanup is uncertain.
        return Err(StaticSettingsSourceLocaleError::Database(format!(
            "{error}; additionally, releasing the lifecycle claim failed: {release_error}"
        )));
    }
    if matches!(error, StaticSettingsSourceLocaleError::Database(_)) {
        // Preserve the fingerprint for a later exact-request lease retry.
        return Ok(());
    }
    fail_receipt(database, lease, error)
        .await
        .map_err(|receipt_error| {
            StaticSettingsSourceLocaleError::Database(format!(
                "{error}; additionally, finalizing the operation receipt failed: {receipt_error}"
            ))
        })
}

async fn fail_receipt(
    database: &DatabaseConnection,
    lease: idempotency::Lease,
    error: &StaticSettingsSourceLocaleError,
) -> Result<(), StaticSettingsSourceLocaleError> {
    let port_error = match error {
        StaticSettingsSourceLocaleError::InvalidIdentity
        | StaticSettingsSourceLocaleError::InvalidLocale => PortError::validation(
            "modules.static_settings_source_locale_invalid",
            error.to_string(),
        ),
        StaticSettingsSourceLocaleError::SourceLocaleUnassigned(_)
        | StaticSettingsSourceLocaleError::SourceLocaleStale { .. }
        | StaticSettingsSourceLocaleError::SourceSnapshotUnstable
        | StaticSettingsSourceLocaleError::OwnerRevisionConflict { .. }
        | StaticSettingsSourceLocaleError::OwnerOperationInProgress(_)
        | StaticSettingsSourceLocaleError::TransitionInProgress => PortError::conflict(
            "modules.static_settings_source_locale_conflict",
            error.to_string(),
        ),
        _ => PortError::invariant_violation(
            "modules.static_settings_source_locale_failed",
            error.to_string(),
        ),
    };
    idempotency::fail(database, lease, &port_error)
        .await
        .map_err(StaticSettingsSourceLocaleError::OperationReceipt)
}

fn validate_assign_command(
    command: &StaticSettingsSourceLocaleAssignCommand,
) -> Result<(), StaticSettingsSourceLocaleError> {
    validate_tenant(command.tenant_id)?;
    if command.context.tenant_id != Some(command.tenant_id) || command.context.validate().is_err() {
        return Err(StaticSettingsSourceLocaleError::InvalidIdentity);
    }
    Ok(())
}

fn validate_tenant(tenant_id: Uuid) -> Result<(), StaticSettingsSourceLocaleError> {
    if tenant_id.is_nil() {
        return Err(StaticSettingsSourceLocaleError::InvalidIdentity);
    }
    Ok(())
}

fn canonical_locale(locale: &str) -> Result<String, StaticSettingsSourceLocaleError> {
    let canonical =
        TenantLocale::new(locale).map_err(|_| StaticSettingsSourceLocaleError::InvalidLocale)?;
    if canonical.as_str() != locale {
        return Err(StaticSettingsSourceLocaleError::InvalidLocale);
    }
    Ok(canonical.into_inner())
}

fn ensure_stored_locale_is_canonical(locale: &str) -> Result<(), StaticSettingsSourceLocaleError> {
    canonical_locale(locale).map(|_| ()).map_err(|_| {
        StaticSettingsSourceLocaleError::InconsistentState(
            "stored source locale is not canonical TenantLocale data".to_string(),
        )
    })
}

fn positive_revision(
    row: &sea_orm::QueryResult,
    column: &str,
) -> Result<u64, StaticSettingsSourceLocaleError> {
    let revision: i64 = row.try_get("", column).map_err(database_error)?;
    if revision <= 0 {
        return Err(StaticSettingsSourceLocaleError::InconsistentState(format!(
            "{column} must be positive"
        )));
    }
    u64::try_from(revision).map_err(|_| {
        StaticSettingsSourceLocaleError::InconsistentState(format!(
            "{column} exceeds supported revision range"
        ))
    })
}

fn revision_value(revision: u64) -> Result<sea_orm::Value, StaticSettingsSourceLocaleError> {
    i64::try_from(revision).map(Into::into).map_err(|_| {
        StaticSettingsSourceLocaleError::InconsistentState(
            "revision exceeds storage range".to_string(),
        )
    })
}

fn map_settings_transition_fence_error(
    error: crate::settings_transition_fence::SettingsTransitionFenceError,
) -> StaticSettingsSourceLocaleError {
    match error {
        crate::settings_transition_fence::SettingsTransitionFenceError::TransitionInProgress => {
            StaticSettingsSourceLocaleError::TransitionInProgress
        }
        crate::settings_transition_fence::SettingsTransitionFenceError::DistributionRolloutInProgress => {
            StaticSettingsSourceLocaleError::OperationReceipt(crate::settings_transition_fence::distribution_rollout_error())
        }
        crate::settings_transition_fence::SettingsTransitionFenceError::Database(message) => {
            StaticSettingsSourceLocaleError::Database(message)
        }
    }
}

fn map_settings_claim_error(
    error: crate::settings_claim::SettingsClaimError,
) -> StaticSettingsSourceLocaleError {
    match error {
        crate::settings_claim::SettingsClaimError::Receipt(error) => {
            StaticSettingsSourceLocaleError::OperationReceipt(error)
        }
        crate::settings_claim::SettingsClaimError::Owner(error) => map_owner_error(error),
        crate::settings_claim::SettingsClaimError::Database(error) => {
            StaticSettingsSourceLocaleError::Database(error)
        }
    }
}

fn map_owner_error(error: StaticTenantLifecycleStoreError) -> StaticSettingsSourceLocaleError {
    match error {
        StaticTenantLifecycleStoreError::RevisionConflict {
            module_slug,
            expected,
            current,
        } => StaticSettingsSourceLocaleError::OwnerRevisionConflict {
            module_slug,
            expected,
            current,
        },
        StaticTenantLifecycleStoreError::OperationInProgress { module_slug } => {
            StaticSettingsSourceLocaleError::OwnerOperationInProgress(module_slug)
        }
        StaticTenantLifecycleStoreError::RevisionOverflow(module_slug) => {
            StaticSettingsSourceLocaleError::InconsistentState(format!(
                "owner revision overflow for `{module_slug}`"
            ))
        }
        StaticTenantLifecycleStoreError::InconsistentState(module_slug) => {
            StaticSettingsSourceLocaleError::InconsistentState(format!(
                "owner aggregate is inconsistent for `{module_slug}`"
            ))
        }
        StaticTenantLifecycleStoreError::Database(error) => {
            StaticSettingsSourceLocaleError::Database(error)
        }
    }
}

fn database_error(error: impl std::fmt::Display) -> StaticSettingsSourceLocaleError {
    StaticSettingsSourceLocaleError::Database(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn uncertain_claim_preserves_source_locale_receipt_identity() {
        let tenant = Uuid::new_v4();
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant]).await;
        let registry = StaticSettingsLocalizationRegistry::new(
            "storefront",
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .unwrap();
        let mut command = StaticSettingsSourceLocaleAssignCommand {
            tenant_id: tenant,
            locale: "en".into(),
            expected_owner_revision: 0,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(tenant),
                trace_id: "test".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let service = StaticSettingsSourceLocaleService::new(db);
        // No lifecycle tables: the claim outcome is treated as uncertain.
        assert!(matches!(
            service
                .assign_source_locale(&registry, command.clone())
                .await,
            Err(StaticSettingsSourceLocaleError::Database(message))
                if message.contains("no such table: module_static_tenant_lifecycle")
        ));
        assert!(
            matches!(service.assign_source_locale(&registry, command.clone()).await,
            Err(StaticSettingsSourceLocaleError::OperationReceipt(error))
            if error.code == "outbox.operation_receipt_in_progress")
        );
        command.locale = "fr".into();
        assert!(
            matches!(service.assign_source_locale(&registry, command).await,
            Err(StaticSettingsSourceLocaleError::OperationReceipt(error))
            if error.code == "outbox.operation_receipt_conflict")
        );
    }

    #[tokio::test]
    async fn source_locale_cleanup_failure_does_not_finalize_receipt() {
        let tenant = Uuid::new_v4();
        let db = crate::settings_claim::sqlite_settings_receipt_fixture(&[tenant]).await;
        let command = StaticSettingsSourceLocaleAssignCommand {
            tenant_id: tenant,
            locale: "en".into(),
            expected_owner_revision: 0,
            context: ModuleCommandContext {
                actor_id: Uuid::new_v4(),
                tenant_id: Some(tenant),
                trace_id: "test".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
        };
        let request = serde_json::json!({"fixture": true});
        let scope = idempotency::OwnerOperationScope::Tenant(tenant);
        let key = command.context.idempotency_key.to_string();
        let lease =
            match idempotency::admit(&db, scope, OWNER_SLUG, &key, ASSIGN_OPERATION, &request)
                .await
                .unwrap()
            {
                Admission::Run(lease) => lease,
                _ => panic!("first admission must run"),
            };
        let error = StaticSettingsSourceLocaleError::SourceSnapshotUnstable;
        assert!(
            matches!(abandon_claim_and_fail(&db, "storefront", &command, lease, &error).await,
            Err(StaticSettingsSourceLocaleError::Database(message)) if message.contains("snapshot") && message.contains("releasing the lifecycle claim failed"))
        );
        assert!(
            matches!(idempotency::admit(&db, scope, OWNER_SLUG, &key, ASSIGN_OPERATION, &request).await,
            Err(error) if error.code == "outbox.operation_receipt_in_progress")
        );
    }

    #[test]
    fn source_locale_requires_exact_canonical_tenant_locale() {
        assert_eq!(canonical_locale("en").expect("canonical"), "en");
        assert_eq!(canonical_locale("pt-BR").expect("canonical"), "pt-BR");
        assert!(canonical_locale("pt_br").is_err());
        assert!(canonical_locale("und").is_err());
    }
}

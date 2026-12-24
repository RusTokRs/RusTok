//! Governance transitions for release yanking and ownership transfer.

use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value};

use super::helpers::*;
use super::mapping::*;
use super::receipts::*;
use super::*;

impl SeaOrmModuleGovernanceService {
    pub async fn yank_release(
        &self,
        command: ModuleReleaseYankCommand,
    ) -> Result<ModuleReleaseYankResult, ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        // Match execution admission: platform slug before registry rows.
        // Do not consult the lifecycle journal claim for a registry mutation.
        crate::installation::acquire_artifact_activation_lock(
            &tx,
            &crate::ModuleInstallationScope::Platform,
            &command.slug,
        )
        .await
        .map_err(store_error)?;
        crate::installation::acquire_registry_release_authority_fence(
            &tx,
            &command.slug,
            &command.version,
        )
        .await
        .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let release_lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        let release = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT id, request_id, status, CAST(publisher_principal AS TEXT) AS publisher_principal \
                     FROM registry_module_releases WHERE slug = {} AND version = {}{release_lock}",
                    mark(1),
                    mark(2),
                ),
                vec![command.slug.clone().into(), command.version.clone().into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::ReleaseNotFound)?;
        let release_id: String = required_column(&release, "id")?;
        let request_id: Option<String> = optional_column(&release, "request_id")?;
        let status: String = required_column(&release, "status")?;
        let publisher = required_json_text(&release, "publisher_principal")?;
        let receipt = ReleaseYankReceipt {
            release_id: &release_id,
            context: &command.context,
            expected_revision: command.expected_revision,
            actor_principal: &command.actor_principal,
            actor_can_manage_modules: command.actor_can_manage_modules,
            reason: &command.reason,
            reason_code: &command.reason_code,
        };
        let owner_principal = if command.actor_can_manage_modules {
            None
        } else {
            governance_owner_principal_for_slug(&tx, backend, &command.slug, true).await?
        };
        if !governance_actor_can_manage_release(
            &publisher,
            owner_principal.as_ref(),
            &command.actor_principal,
            command.actor_can_manage_modules,
        ) {
            return Err(ModuleGovernanceError::ReleaseYankUnauthorized);
        }
        let current_revision =
            release_authority_revision(&tx, backend, &command.slug, &command.version).await?;
        if tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT 1 AS found FROM registry_release_unyank_operations WHERE release_id = {} AND idempotency_key = {}", mark(1), mark(2)),
            vec![release_id.clone().into(), backend.uuid_value(command.context.idempotency_key)],
        )).await.map_err(store_error)?.is_some() {
            return Err(ModuleGovernanceError::ReleaseYankIdempotencyConflict);
        }
        if release_yank_replay(&tx, backend, &receipt).await? {
            tx.commit().await.map_err(store_error)?;
            return Ok(ModuleReleaseYankResult {
                request_id,
                status: "yanked".to_string(),
            });
        }
        require_reviewed_revision(command.expected_revision, current_revision)?;
        if status == "yanked" {
            return Err(ModuleGovernanceError::ReleaseCannotBeYanked(status));
        }
        if status != "active" {
            return Err(ModuleGovernanceError::ReleaseCannotBeYanked(status));
        }
        let update = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE registry_module_releases SET status = 'yanked', yanked_reason = {}, \
                     yanked_by_principal = {}, yanked_at = {now}, updated_at = {now} WHERE id = {}",
                    mark(1),
                    mark(2),
                    mark(3),
                ),
                vec![
                    command.reason.clone().into(),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    release_id.clone().into(),
                ],
            ))
            .await
            .map_err(store_error)?;
        if update.rows_affected() != 1 {
            return Err(ModuleGovernanceError::ReleaseNotFound);
        }
        require_reviewed_revision(
            command.expected_revision + 1,
            release_authority_revision(&tx, backend, &command.slug, &command.version).await?,
        )?;
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_governance_events \
                 (id, slug, request_id, release_id, event_type, actor_principal, \
                  publisher_principal, details, created_at) \
                 VALUES ({}, {}, {}, {}, 'release_yanked', {}, {}, {}, {now})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5),
                mark(6),
                mark(7),
            ),
            vec![
                self.infrastructure.prefixed_id("rge").into(),
                command.slug.clone().into(),
                request_id.clone().into(),
                release_id.clone().into(),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(publisher))),
                Value::Json(Some(Box::new(serde_json::json!({
                    "version": command.version.clone(),
                    "status": "yanked",
                    "reason_code": command.reason_code.clone(),
                    "reason": command.reason.clone(),
                })))),
            ],
        ))
        .await
        .map_err(store_error)?;
        record_release_yank_receipt(&self.infrastructure, &tx, backend, now, &receipt).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleReleaseYankResult {
            request_id,
            status: "yanked".to_string(),
        })
    }

    pub async fn unyank_release(
        &self,
        command: ModuleReleaseUnyankCommand,
    ) -> Result<ModuleReleaseUnyankResult, ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(store_error)?;
        // Match execution admission: platform slug before registry rows.
        // Do not consult the lifecycle journal claim for a registry mutation.
        crate::installation::acquire_artifact_activation_lock(
            &tx,
            &crate::ModuleInstallationScope::Platform,
            &command.slug,
        )
        .await
        .map_err(store_error)?;
        crate::installation::acquire_registry_release_authority_fence(
            &tx,
            &command.slug,
            &command.version,
        )
        .await
        .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let release_lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        let release = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT id, request_id, status, \
                     CAST(publisher_principal AS TEXT) AS publisher_principal, yanked_reason, \
                     CAST(yanked_by_principal AS TEXT) AS yanked_by_principal, \
                     CAST(yanked_at AS TEXT) AS yanked_at \
                     FROM registry_module_releases WHERE slug = {} AND version = {}{release_lock}",
                    mark(1),
                    mark(2),
                ),
                vec![command.slug.clone().into(), command.version.clone().into()],
            ))
            .await
            .map_err(store_error)?
            .ok_or(ModuleGovernanceError::ReleaseNotFound)?;
        let release_id: String = required_column(&release, "id")?;
        let request_id: Option<String> = optional_column(&release, "request_id")?;
        let status: String = required_column(&release, "status")?;
        let publisher = required_json_text(&release, "publisher_principal")?;
        let previous_yanked_reason: Option<String> = optional_column(&release, "yanked_reason")?;
        let previous_yanked_by = optional_json_text(&release, "yanked_by_principal")?;
        let previous_yanked_at: Option<String> = optional_column(&release, "yanked_at")?;
        let receipt = ReleaseUnyankReceipt {
            release_id: &release_id,
            context: &command.context,
            expected_revision: command.expected_revision,
            actor_principal: &command.actor_principal,
            actor_can_manage_modules: command.actor_can_manage_modules,
            reason: &command.reason,
            reason_code: &command.reason_code,
        };
        let owner_principal = if command.actor_can_manage_modules {
            None
        } else {
            governance_owner_principal_for_slug(&tx, backend, &command.slug, true).await?
        };
        if !governance_actor_can_manage_release(
            &publisher,
            owner_principal.as_ref(),
            &command.actor_principal,
            command.actor_can_manage_modules,
        ) {
            return Err(ModuleGovernanceError::ReleaseUnyankUnauthorized);
        }
        let current_revision =
            release_authority_revision(&tx, backend, &command.slug, &command.version).await?;
        if tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT 1 AS found FROM registry_release_yank_operations WHERE release_id = {} AND idempotency_key = {}", mark(1), mark(2)),
            vec![release_id.clone().into(), backend.uuid_value(command.context.idempotency_key)],
        )).await.map_err(store_error)?.is_some() {
            return Err(ModuleGovernanceError::ReleaseUnyankIdempotencyConflict);
        }
        if release_unyank_replay(&tx, backend, &receipt).await? {
            tx.commit().await.map_err(store_error)?;
            return Ok(ModuleReleaseUnyankResult {
                request_id,
                status: "active".to_string(),
            });
        }
        require_reviewed_revision(command.expected_revision, current_revision)?;
        if status != "yanked" {
            return Err(ModuleGovernanceError::ReleaseCannotBeUnyanked(status));
        }
        let update = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE registry_module_releases SET status = 'active', yanked_reason = NULL, \
                     yanked_by_principal = NULL, yanked_at = NULL, updated_at = {now} \
                     WHERE id = {} AND status = 'yanked'",
                    mark(1),
                ),
                vec![release_id.clone().into()],
            ))
            .await
            .map_err(store_error)?;
        if update.rows_affected() != 1 {
            return Err(ModuleGovernanceError::ReleaseCannotBeUnyanked(status));
        }
        require_reviewed_revision(
            command.expected_revision + 1,
            release_authority_revision(&tx, backend, &command.slug, &command.version).await?,
        )?;
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_governance_events \
                 (id, slug, request_id, release_id, event_type, actor_principal, \
                  publisher_principal, details, created_at) \
                 VALUES ({}, {}, {}, {}, 'release_unyanked', {}, {}, {}, {now})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5),
                mark(6),
                mark(7),
            ),
            vec![
                self.infrastructure.prefixed_id("rge").into(),
                command.slug.clone().into(),
                request_id.clone().into(),
                release_id.clone().into(),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(publisher))),
                Value::Json(Some(Box::new(serde_json::json!({
                    "version": command.version.clone(),
                    "status": "active",
                    "reason_code": command.reason_code.clone(),
                    "reason": command.reason.clone(),
                    "previous_yank": {
                        "reason": previous_yanked_reason,
                        "by_principal": previous_yanked_by,
                        "at": previous_yanked_at,
                    },
                })))),
            ],
        ))
        .await
        .map_err(store_error)?;
        record_release_unyank_receipt(&self.infrastructure, &tx, backend, now, &receipt).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(ModuleReleaseUnyankResult {
            request_id,
            status: "active".to_string(),
        })
    }

    /// Owner-authorized read point for a dry-run target availability check.
    /// Does not inspect users, reserve a key, mutate the binding or authorize
    /// a later transfer. Current owner authority precedes all target IO.
    pub async fn preview_owner_transfer(
        &self,
        slug: &str,
        actor: &ModuleGovernanceActorContext,
        new_owner: &serde_json::Value,
        expected_revision: Option<i64>,
    ) -> Result<(), ModuleGovernanceError> {
        if slug.is_empty()
            || slug.trim() != slug
            || !governance_principal_user_id(&actor.principal)
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .is_some_and(|id| !id.is_nil())
            || !governance_principal_user_id(new_owner)
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .is_some_and(|id| !id.is_nil())
            || expected_revision.is_some_and(|revision| !(1..i64::MAX).contains(&revision))
        {
            return Err(ModuleGovernanceError::InvalidOwnerTransferCommand);
        }
        let binding = self
            .owner_binding_snapshot(slug)
            .await?
            .ok_or(ModuleGovernanceError::OwnerBindingNotFound)?;
        validate_owner_transfer_binding(
            &binding.owner_principal,
            binding.revision,
            &actor.principal,
            actor.can_manage_modules,
            new_owner,
            expected_revision,
        )
    }

    /// Check exact immutable replay before any external target lookup. A
    /// historical replay is a confirmed result, even if the actor relinquished
    /// ownership or the original target is no longer active. Fresh transfers
    /// must prove current owner and revision before the host samples target
    /// availability, then execute the normal locked write/replay.
    pub async fn owner_transfer_preflight_replay(
        &self,
        command: &ModuleOwnerTransferCommand,
    ) -> Result<bool, ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let binding = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT revision, CAST(owner_principal AS TEXT) AS owner_principal FROM registry_module_owners WHERE slug = {}", backend.placeholder(1)),
            [command.slug.clone().into()],
        )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::OwnerBindingNotFound)?;
        let previous_owner = required_json_text(&binding, "owner_principal")?;
        let current_revision = required_column::<i64>(&binding, "revision")?;
        let receipt = OwnerTransferReceipt {
            slug: &command.slug,
            context: &command.context,
            expected_revision: command.expected_revision,
            previous_owner_principal: &previous_owner,
            new_owner_principal: &command.new_owner_principal,
            actor_principal: &command.actor_principal,
            actor_can_manage_modules: command.actor_can_manage_modules,
            reason: &command.reason,
            reason_code: &command.reason_code,
        };
        let replay = owner_transfer_replay(&tx, backend, &receipt).await?;
        if !replay {
            validate_owner_transfer_binding(
                &previous_owner,
                current_revision,
                &command.actor_principal,
                command.actor_can_manage_modules,
                &command.new_owner_principal,
                Some(command.expected_revision),
            )?;
        }
        tx.commit().await.map_err(store_error)?;
        Ok(replay)
    }

    /// Transfers a registry slug binding and records its immutable audit fact
    /// in the same transaction.
    pub async fn transfer_owner(
        &self,
        command: ModuleOwnerTransferCommand,
    ) -> Result<(), ModuleGovernanceError> {
        command.validate()?;
        let tx = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(store_error)?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let lock = if backend == SupportedBackend::Postgres {
            " FOR UPDATE"
        } else {
            ""
        };
        let binding = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT revision, CAST(owner_principal AS TEXT) AS owner_principal FROM registry_module_owners WHERE slug = {}{lock}", mark(1)),
            vec![command.slug.clone().into()],
        )).await.map_err(store_error)?.ok_or(ModuleGovernanceError::OwnerBindingNotFound)?;
        let current_revision: i64 = required_column(&binding, "revision")?;
        let previous_owner = required_json_text(&binding, "owner_principal")?;
        let receipt = OwnerTransferReceipt {
            slug: &command.slug,
            context: &command.context,
            expected_revision: command.expected_revision,
            previous_owner_principal: &previous_owner,
            new_owner_principal: &command.new_owner_principal,
            actor_principal: &command.actor_principal,
            actor_can_manage_modules: command.actor_can_manage_modules,
            reason: &command.reason,
            reason_code: &command.reason_code,
        };
        if owner_transfer_replay(&tx, backend, &receipt).await? {
            tx.commit().await.map_err(store_error)?;
            return Ok(());
        }
        validate_owner_transfer_binding(
            &previous_owner,
            current_revision,
            &command.actor_principal,
            command.actor_can_manage_modules,
            &command.new_owner_principal,
            Some(command.expected_revision),
        )?;

        let update = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE registry_module_owners \
                     SET owner_principal = {}, bound_by_principal = {}, \
                         bound_at = {now}, updated_at = {now}, revision = revision + 1 \
                     WHERE slug = {} AND revision = {}",
                    mark(1),
                    mark(2),
                    mark(3),
                    mark(4),
                ),
                vec![
                    Value::Json(Some(Box::new(command.new_owner_principal.clone()))),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    command.slug.clone().into(),
                    command.expected_revision.into(),
                ],
            ))
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        if update.rows_affected() != 1 {
            return Err(ModuleGovernanceError::OwnerBindingNotFound);
        }
        tx.execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO registry_governance_events \
                 (id, slug, request_id, release_id, event_type, actor_principal, \
                  publisher_principal, details, created_at) \
                 VALUES ({}, {}, NULL, NULL, 'owner_transferred', {}, {}, {}, {now})",
                mark(1),
                mark(2),
                mark(3),
                mark(4),
                mark(5),
            ),
            vec![
                self.infrastructure.prefixed_id("rge").into(),
                command.slug.clone().into(),
                Value::Json(Some(Box::new(command.actor_principal.clone()))),
                Value::Json(Some(Box::new(command.new_owner_principal.clone()))),
                Value::Json(Some(Box::new(serde_json::json!({
                    "owner_transition": {
                        "previous_owner": previous_owner.clone(),
                        "new_owner": command.new_owner_principal.clone(),
                        "bound_by": command.actor_principal.clone(),
                    },
                    "reason": command.reason.clone(),
                    "reason_code": command.reason_code.clone(),
                })))),
            ],
        ))
        .await
        .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        record_owner_transfer_receipt(&self.infrastructure, &tx, backend, now, &receipt).await?;
        tx.commit()
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        Ok(())
    }
}

fn validate_owner_transfer_binding(
    previous_owner: &serde_json::Value,
    current_revision: i64,
    actor: &serde_json::Value,
    actor_can_manage_modules: bool,
    new_owner: &serde_json::Value,
    expected_revision: Option<i64>,
) -> Result<(), ModuleGovernanceError> {
    if !governance_actor_can_transfer_owner(previous_owner, actor, actor_can_manage_modules) {
        return Err(ModuleGovernanceError::OwnerTransferUnauthorized);
    }
    if let Some(expected) = expected_revision {
        require_reviewed_revision(expected, current_revision)?;
    }
    if principal_matches_governance_actor(Some(previous_owner), new_owner) {
        return Err(ModuleGovernanceError::OwnerUnchanged);
    }
    Ok(())
}

fn require_reviewed_revision(expected: i64, current: i64) -> Result<(), ModuleGovernanceError> {
    if current != expected {
        return Err(ModuleGovernanceError::RegistryGovernanceRevisionConflict {
            expected,
            current,
        });
    }
    Ok(())
}

/// The permanent release authority witness is already locked by the existing
/// platform/release fence; use its monotonic revision, not a wall clock.
async fn release_authority_revision(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    slug: &str,
    version: &str,
) -> Result<i64, ModuleGovernanceError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT revision FROM registry_release_authority_revisions WHERE slug = {} AND version = {}", backend.placeholder(1), backend.placeholder(2)),
        vec![slug.to_string().into(), version.to_string().into()],
    )).await.map_err(store_error)?.ok_or_else(|| ModuleGovernanceError::Store("Missing registry release authority witness".into()))?;
    let revision: i64 = required_column(&row, "revision")?;
    if revision <= 0 {
        return Err(ModuleGovernanceError::Store(
            "Invalid registry release authority witness".into(),
        ));
    }
    Ok(revision)
}

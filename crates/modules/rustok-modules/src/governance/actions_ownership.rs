//! Governance transitions for release yanking and ownership transfer.

use sea_orm::{ConnectionTrait, Statement, TransactionTrait, Value};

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
            actor_principal: &command.actor_principal,
            actor_can_manage_modules: command.actor_can_manage_modules,
            reason: &command.reason,
            reason_code: &command.reason_code,
        };
        if release_yank_replay(&tx, backend, &receipt).await? {
            tx.commit().await.map_err(store_error)?;
            return Ok(ModuleReleaseYankResult {
                request_id,
                status: "yanked".to_string(),
            });
        }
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
            actor_principal: &command.actor_principal,
            actor_can_manage_modules: command.actor_can_manage_modules,
            reason: &command.reason,
            reason_code: &command.reason_code,
        };
        if release_unyank_replay(&tx, backend, &receipt).await? {
            tx.commit().await.map_err(store_error)?;
            return Ok(ModuleReleaseUnyankResult {
                request_id,
                status: "active".to_string(),
            });
        }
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

    /// Transfers a registry slug binding and records its immutable audit fact
    /// in the same transaction.
    pub async fn transfer_owner(
        &self,
        command: ModuleOwnerTransferCommand,
    ) -> Result<(), ModuleGovernanceError> {
        command.validate()?;
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        crate::backend::set_platform_scope(&tx)
            .await
            .map_err(|e| ModuleGovernanceError::Store(e.to_string()))?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let mark = |n| backend.placeholder(n);
        let now = backend.now_sql();
        let previous_owner = governance_owner_principal_for_slug(&tx, backend, &command.slug, true)
            .await?
            .ok_or(ModuleGovernanceError::OwnerBindingNotFound)?;
        let receipt = OwnerTransferReceipt {
            slug: &command.slug,
            context: &command.context,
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
        if !governance_actor_can_transfer_owner(
            &previous_owner,
            &command.actor_principal,
            command.actor_can_manage_modules,
        ) {
            return Err(ModuleGovernanceError::OwnerTransferUnauthorized);
        }
        if previous_owner == command.new_owner_principal {
            return Err(ModuleGovernanceError::OwnerUnchanged);
        }

        let update = tx
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE registry_module_owners \
                     SET owner_principal = {}, bound_by_principal = {}, \
                         bound_at = {now}, updated_at = {now} \
                     WHERE slug = {}",
                    mark(1),
                    mark(2),
                    mark(3),
                ),
                vec![
                    Value::Json(Some(Box::new(command.new_owner_principal.clone()))),
                    Value::Json(Some(Box::new(command.actor_principal.clone()))),
                    command.slug.clone().into(),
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

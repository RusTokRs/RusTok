use std::time::Duration;

use async_trait::async_trait;
use rustok_api::{HostAuthority, current_host_authority};
use rustok_backup_ports::{
    BackupScheduleChangeRequest, BackupScheduleConfiguration, BackupScheduleError,
    BackupSchedulePort, BackupScheduleReceipt, BackupScheduleSettings,
};
use sea_orm::{AccessMode, ConnectionTrait, IsolationLevel, TransactionTrait};
use uuid::Uuid;

use crate::{
    BackupSchedule, ControlDatabaseConfig, LedgerError, RecoveryLedger, ScheduleChange, schedule,
    stmt, verify_pin,
};

/// Serving-side admission only. This provider cannot invoke the archive worker.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackupScheduleManager;

fn manage_actor() -> Result<Uuid, BackupScheduleError> {
    current_host_authority()
        .filter(|authority| authority.allows(HostAuthority::Manage))
        .map(|authority| authority.actor_id())
        .ok_or(BackupScheduleError::Forbidden)
}

fn configuration(schedule: BackupSchedule) -> BackupScheduleConfiguration {
    BackupScheduleConfiguration {
        revision: schedule.revision.to_string(),
        enabled: schedule.change.enabled,
        first_due_epoch: schedule.change.first_due_epoch.to_string(),
        interval_hours: schedule.change.interval_hours,
        vault_id: schedule.change.vault_id,
    }
}

fn public_error(error: LedgerError) -> BackupScheduleError {
    match error {
        LedgerError::Invalid => BackupScheduleError::InvalidRequest,
        LedgerError::Conflict => BackupScheduleError::Conflict,
        _ => BackupScheduleError::Unavailable,
    }
}

#[async_trait]
impl BackupSchedulePort for BackupScheduleManager {
    async fn settings(&self) -> Result<BackupScheduleSettings, BackupScheduleError> {
        read_settings(ControlDatabaseConfig::from_env).await
    }

    async fn change_schedule(
        &self,
        request: BackupScheduleChangeRequest,
    ) -> Result<BackupScheduleReceipt, BackupScheduleError> {
        change(request, ControlDatabaseConfig::from_env).await
    }
}

async fn read_settings(
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupScheduleSettings, BackupScheduleError> {
    manage_actor()?;
    let config = config().map_err(|_| BackupScheduleError::Unavailable)?;
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let outcome = ledger.operator_schedule_settings().await;
        ledger.close().await?;
        outcome
    })
    .await;
    result
        .map_err(|_| BackupScheduleError::Unavailable)?
        .map_err(public_error)
}

async fn change(
    request: BackupScheduleChangeRequest,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupScheduleReceipt, BackupScheduleError> {
    let actor_id = manage_actor()?;
    let (expected_revision, first_due_epoch) = request.validated_numbers()?;
    let change = ScheduleChange {
        request_id: request.request_id,
        actor_id,
        expected_revision,
        enabled: request.enabled,
        first_due_epoch,
        interval_hours: request.interval_hours,
        vault_id: request.vault_id,
    };
    let config = config().map_err(|_| BackupScheduleError::Unavailable)?;
    // The ledger bounds its lock and statement waits. A timeout/close failure
    // may lose the response after commit; return unavailable, never retry here.
    let result = tokio::time::timeout(Duration::from_secs(30), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let outcome = ledger.change_schedule(&change).await;
        ledger.close().await?;
        outcome
    })
    .await;
    let schedule = result
        .map_err(|_| BackupScheduleError::Unavailable)?
        .map_err(public_error)?;
    Ok(BackupScheduleReceipt {
        request_id: schedule.change.request_id,
        schedule: configuration(schedule),
        capture_authorized: false,
        restore_authorized: false,
    })
}

impl RecoveryLedger {
    async fn operator_schedule_settings(&self) -> crate::Result<BackupScheduleSettings> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let outcome: crate::Result<BackupScheduleSettings> = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared(
                "SET LOCAL lock_timeout = '2s'; SET LOCAL statement_timeout = '3s'",
            )
            .await?;
            let status = schedule::read_schedule_status(&tx).await?;
            // No paths, device/inode, credentials or invented labels. Never
            // present an incomplete list as the full set of available choices.
            let rows = tx
                .query_all_raw(stmt(
                    "SELECT vault_id FROM backup_control.vaults ORDER BY vault_id LIMIT 101",
                    [],
                ))
                .await?;
            if rows.len() > 100 {
                return Err(LedgerError::Placement);
            }
            let enrolled_vault_ids = rows
                .into_iter()
                .map(|row| row.try_get::<Uuid>("", "vault_id"))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(BackupScheduleSettings {
                schedule: status.schedule.map(configuration),
                observed_epoch: status.observed_epoch.to_string(),
                enrolled_vault_ids,
                capture_authorized: false,
                restore_authorized: false,
            })
        }
        .await;
        schedule::finish_tx(tx, outcome).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{HostAuthorityContext, with_host_authority_scope};

    #[tokio::test]
    async fn schedule_manage_scope_precedes_validation_and_configuration() {
        let request = BackupScheduleChangeRequest {
            request_id: Uuid::new_v4(),
            expected_revision: "0".into(),
            enabled: true,
            first_due_epoch: "1".into(),
            interval_hours: 24,
            vault_id: Uuid::new_v4(),
        };
        for scope in [None, HostAuthorityContext::read(Uuid::new_v4())] {
            with_host_authority_scope(scope, async {
                assert_eq!(
                    read_settings(|| panic!("unauthorized settings read")).await,
                    Err(BackupScheduleError::Forbidden)
                );
                assert_eq!(
                    change(request.clone(), || panic!("unauthorized configuration")).await,
                    Err(BackupScheduleError::Forbidden)
                );
            })
            .await;
        }
        with_host_authority_scope(HostAuthorityContext::manage(Uuid::new_v4()), async {
            for invalid in [
                BackupScheduleChangeRequest {
                    expected_revision: "00".into(),
                    ..request.clone()
                },
                BackupScheduleChangeRequest {
                    expected_revision: i64::MAX.to_string(),
                    ..request.clone()
                },
                BackupScheduleChangeRequest {
                    first_due_epoch: "253402300800".into(),
                    ..request.clone()
                },
                BackupScheduleChangeRequest {
                    interval_hours: 169,
                    ..request.clone()
                },
                BackupScheduleChangeRequest {
                    request_id: Uuid::nil(),
                    ..request.clone()
                },
                BackupScheduleChangeRequest {
                    vault_id: Uuid::nil(),
                    ..request.clone()
                },
            ] {
                assert_eq!(
                    change(invalid, || panic!("invalid request configuration")).await,
                    Err(BackupScheduleError::InvalidRequest)
                );
            }
            assert_eq!(
                read_settings(|| Err(LedgerError::Configuration)).await,
                Err(BackupScheduleError::Unavailable)
            );
            assert_eq!(
                change(request, || Err(LedgerError::Configuration)).await,
                Err(BackupScheduleError::Unavailable)
            );
        })
        .await;
    }
}

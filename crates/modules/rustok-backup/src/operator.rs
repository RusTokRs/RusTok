use std::time::Duration;

use async_trait::async_trait;
use rustok_api::{HostAuthority, current_host_authority};
use rustok_backup_ports::{
    BackupArchiveSummary, BackupClaimSummary, BackupOverview, BackupOverviewRequest,
    BackupReadError, BackupReadPort, BackupScheduleSummary,
};
use sea_orm::{AccessMode, ConnectionTrait, IsolationLevel, TransactionTrait};

use crate::{ControlDatabaseConfig, RecoveryLedger, catalog, schedule, verify_pin};

/// Embedded installation-wide read provider. Resolves no secrets before
/// canonical host admission. Does not mint authority or run a worker.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackupReader;

#[async_trait]
impl BackupReadPort for BackupReader {
    async fn overview(
        &self,
        request: BackupOverviewRequest,
    ) -> Result<BackupOverview, BackupReadError> {
        read_overview(request, ControlDatabaseConfig::from_env).await
    }
}

#[async_trait]
impl rustok_backup_ports::BackupRecoveryStatusPort for BackupReader {
    async fn recovery_status(
        &self,
        operation_id: uuid::Uuid,
    ) -> Result<
        rustok_backup_ports::BackupRecoveryStatus,
        rustok_backup_ports::BackupRecoveryStatusError,
    > {
        read_recovery_status(operation_id, ControlDatabaseConfig::from_env).await
    }
}

async fn read_recovery_status(
    operation_id: uuid::Uuid,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<rustok_backup_ports::BackupRecoveryStatus, rustok_backup_ports::BackupRecoveryStatusError>
{
    use rustok_backup_ports::{
        BackupRecoveryCheckpoint, BackupRecoveryPhase, BackupRecoveryStatus,
        BackupRecoveryStatusError, validate_recovery_status,
    };
    if !current_host_authority().is_some_and(|authority| authority.allows(HostAuthority::Read)) {
        return Err(BackupRecoveryStatusError::Forbidden);
    }
    if operation_id.is_nil() {
        return Err(BackupRecoveryStatusError::InvalidRequest);
    }
    let config = config().map_err(|_| BackupRecoveryStatusError::Unavailable)?;
    let operation = tokio::time::timeout(Duration::from_secs(5), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let result = ledger.status(operation_id).await;
        ledger.close().await?;
        result
    })
    .await
    .map_err(|_| BackupRecoveryStatusError::Unavailable)?
    .map_err(|_| BackupRecoveryStatusError::Unavailable)?
    .ok_or(BackupRecoveryStatusError::NotFound)?;

    validate_recovery_status(
        BackupRecoveryStatus {
            operation_id: operation.binding.operation_id,
            archive_sha256: operation.binding.archive_sha256,
            checkpoints: operation
                .events
                .into_iter()
                .map(|event| BackupRecoveryCheckpoint {
                    phase: match event.phase {
                        crate::RecoveryPhase::Reviewed => BackupRecoveryPhase::Reviewed,
                        crate::RecoveryPhase::Migrated => BackupRecoveryPhase::Migrated,
                        crate::RecoveryPhase::Verified => BackupRecoveryPhase::Verified,
                    },
                    evidence_sha256: event.evidence_sha256,
                    recorded_at: event.recorded_at,
                })
                .collect(),
            restore_authorized: false,
            serving_authorized: operation.serving_authorized,
        },
        operation_id,
    )
}

async fn read_overview(
    request: BackupOverviewRequest,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupOverview, BackupReadError> {
    if !current_host_authority().is_some_and(|authority| authority.allows(HostAuthority::Read)) {
        return Err(BackupReadError::Forbidden);
    }
    request.validate()?;
    let config = config().map_err(|_| BackupReadError::Unavailable)?;
    let limit = u16::try_from(request.limit).map_err(|_| BackupReadError::InvalidPage)?;
    match tokio::time::timeout(Duration::from_secs(5), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let result = ledger
            .operator_snapshot(request.after.as_deref(), limit)
            .await;
        ledger.close().await?;
        result
    })
    .await
    {
        Ok(Ok(overview)) => Ok(overview),
        // Deliberately never leak DB driver messages, physical IDs, paths or configuration.
        _ => Err(BackupReadError::Unavailable),
    }
}

impl RecoveryLedger {
    async fn operator_snapshot(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> crate::Result<BackupOverview> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let result: crate::Result<BackupOverview> = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared(
                "SET LOCAL lock_timeout = '2s'; SET LOCAL statement_timeout = '3s'",
            )
            .await?;
            // One immutable catalog/schedule snapshot. No schedule advisory lock:
            // this observation cannot claim a firing or block the active worker.
            let page = catalog::read_archives(&tx, after, limit).await?;
            let status = schedule::read_schedule_status(&tx).await?;
            Ok(BackupOverview {
                records: page
                    .records
                    .into_iter()
                    .map(|record| BackupArchiveSummary {
                        archive_sha256: record.facts.archive_sha256,
                        archive_bytes: record.facts.archive_bytes.to_string(),
                        registered_at: record.registered_at,
                        format_version: record.facts.format_version,
                        postgres_major: record.facts.postgres_major,
                        module_count: record.facts.module_count,
                        object_count: record.facts.object_count,
                    })
                    .collect(),
                next_after: page.next_after,
                schedule: status.schedule.map(|schedule| BackupScheduleSummary {
                    revision: schedule.revision.to_string(),
                    enabled: schedule.change.enabled,
                    first_due_epoch: schedule.change.first_due_epoch.to_string(),
                    interval_hours: schedule.change.interval_hours,
                }),
                observed_epoch: status.observed_epoch.to_string(),
                due_epoch: status.due_epoch.map(|value| value.to_string()),
                outstanding: status.outstanding.and_then(|claim| match claim.origin {
                    crate::CaptureOrigin::Scheduled { due_epoch, .. } => Some(BackupClaimSummary {
                        claim_id: claim.claim_id,
                        due_epoch: due_epoch.to_string(),
                    }),
                    crate::CaptureOrigin::Manual { .. } => None,
                }),
                capture_authorized: false,
                restore_authorized: false,
            })
        }
        .await;
        schedule::finish_tx(tx, result).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_api::{HostAuthorityContext, with_host_authority_scope};
    use uuid::Uuid;

    #[tokio::test]
    async fn read_requires_host_scope_before_configuration_and_validates_bounds() {
        let request = BackupOverviewRequest {
            after: None,
            limit: 1,
        };
        assert_eq!(
            read_overview(request.clone(), || panic!(
                "unauthorized configuration read"
            ))
            .await,
            Err(BackupReadError::Forbidden)
        );
        use rustok_backup_ports::BackupRecoveryStatusError;
        let operation_id = Uuid::new_v4();
        assert_eq!(
            read_recovery_status(operation_id, || panic!("unauthorized configuration read")).await,
            Err(BackupRecoveryStatusError::Forbidden)
        );
        let host = HostAuthorityContext::read(Uuid::new_v4()).unwrap();
        with_host_authority_scope(Some(host), async {
            assert_eq!(
                read_recovery_status(Uuid::nil(), || panic!("invalid configuration read")).await,
                Err(BackupRecoveryStatusError::InvalidRequest)
            );
            assert_eq!(
                read_recovery_status(operation_id, || Err(crate::LedgerError::Configuration)).await,
                Err(BackupRecoveryStatusError::Unavailable)
            );
            for invalid in [
                BackupOverviewRequest {
                    after: None,
                    limit: 0,
                },
                BackupOverviewRequest {
                    after: None,
                    limit: 101,
                },
                BackupOverviewRequest {
                    after: Some("wrong".into()),
                    limit: 1,
                },
            ] {
                assert_eq!(
                    read_overview(invalid, || panic!("invalid configuration read")).await,
                    Err(BackupReadError::InvalidPage)
                );
            }
            assert_eq!(
                read_overview(request, || Err(crate::LedgerError::Configuration)).await,
                Err(BackupReadError::Unavailable)
            );
        })
        .await;
    }
}

//! Connected manual intent admission. This provider has no executor, source
//! credentials, archive bytes, writer controls or worker claim authority.
use std::time::Duration;

use async_trait::async_trait;
use rustok_api::{HostAuthority, current_host_authority};
use rustok_backup_ports::{
    BackupManualCaptureError, BackupManualCapturePort, BackupManualCaptureRequest,
    BackupManualCaptureSettings, BackupManualCaptureStatus,
};
use sea_orm::{AccessMode, ConnectionTrait, IsolationLevel, TransactionTrait};
use uuid::Uuid;

use crate::{
    ControlDatabaseConfig, LedgerError, ManualCaptureIntent, ManualCaptureRequest, RecoveryLedger,
    schedule, stmt, verify_pin,
};

/// Serving-side admission to the independent immutable request ledger.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackupManualCaptureManager;

fn manage_actor() -> Result<Uuid, BackupManualCaptureError> {
    current_host_authority()
        .filter(|authority| authority.allows(HostAuthority::Manage))
        .map(|authority| authority.actor_id())
        .ok_or(BackupManualCaptureError::Forbidden)
}

fn configured_manual_vault() -> crate::Result<Uuid> {
    // Explicit deployment opt-in, distinct from the schedule and from the
    // worker's privileged mount. The deployer attests the worker target; this
    // setting never attests worker liveness or allows physical I/O.
    let raw =
        std::env::var("RUSTOK_BACKUP_MANUAL_VAULT_ID").map_err(|_| LedgerError::Configuration)?;
    Uuid::parse_str(&raw)
        .ok()
        .filter(|id| !id.is_nil() && id.to_string() == raw)
        .ok_or(LedgerError::Configuration)
}

fn public_error(error: LedgerError) -> BackupManualCaptureError {
    match error {
        LedgerError::Invalid => BackupManualCaptureError::InvalidRequest,
        LedgerError::Conflict => BackupManualCaptureError::Conflict,
        LedgerError::Missing => BackupManualCaptureError::NotFound,
        _ => BackupManualCaptureError::Unavailable,
    }
}

fn status(record: ManualCaptureRequest) -> BackupManualCaptureStatus {
    BackupManualCaptureStatus {
        request_id: record.intent.request_id,
        vault_id: record.intent.vault_id,
        accepted_epoch: record.accepted_epoch.to_string(),
        expires_epoch: record.expires_epoch.to_string(),
        state: record.state,
        resolved_epoch: record.resolved_epoch.map(|value| value.to_string()),
        claim_id: record.claim_id,
        claimed_epoch: record.claimed_epoch.map(|value| value.to_string()),
        archive_sha256: record.archive_sha256,
        capture_authorized: false,
        restore_authorized: false,
    }
}

async fn settings(
    vault: impl FnOnce() -> crate::Result<Uuid>,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupManualCaptureSettings, BackupManualCaptureError> {
    manage_actor()?;
    let vault_id = vault().map_err(public_error)?;
    let config = config().map_err(public_error)?;
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let outcome = ledger.operator_manual_destination(vault_id).await;
        ledger.close().await?;
        outcome
    })
    .await
    .map_err(|_| BackupManualCaptureError::Unavailable)?
    .map_err(public_error)?;
    Ok(result)
}

async fn request(
    request: BackupManualCaptureRequest,
    vault: impl FnOnce() -> crate::Result<Uuid>,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    let actor_id = manage_actor()?;
    request.validate()?;
    if vault().map_err(public_error)? != request.vault_id {
        return Err(BackupManualCaptureError::InvalidRequest);
    }
    let config = config().map_err(public_error)?;
    let intent = ManualCaptureIntent {
        request_id: request.request_id,
        actor_id,
        vault_id: request.vault_id,
    };
    let record = tokio::time::timeout(Duration::from_secs(30), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let outcome = ledger.request_manual_capture_for_operator(&intent).await;
        ledger.close().await?;
        outcome
    })
    .await
    .map_err(|_| BackupManualCaptureError::Unavailable)?
    .map_err(public_error)?;
    Ok(status(record))
}

fn validate_id(id: Uuid) -> Result<(), BackupManualCaptureError> {
    if id.is_nil() {
        return Err(BackupManualCaptureError::InvalidRequest);
    }
    Ok(())
}

async fn observe(
    id: Uuid,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    manage_actor()?;
    validate_id(id)?;
    let config = config().map_err(public_error)?;
    let record = tokio::time::timeout(Duration::from_secs(5), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let outcome = ledger.manual_capture_status(id).await;
        ledger.close().await?;
        outcome
    })
    .await
    .map_err(|_| BackupManualCaptureError::Unavailable)?
    .map_err(public_error)?;
    record.map(status).ok_or(BackupManualCaptureError::NotFound)
}

async fn cancel(
    id: Uuid,
    config: impl FnOnce() -> crate::Result<ControlDatabaseConfig>,
) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
    let actor = manage_actor()?;
    validate_id(id)?;
    let config = config().map_err(public_error)?;
    let record = tokio::time::timeout(Duration::from_secs(30), async {
        let ledger = RecoveryLedger::connect(config).await?;
        let outcome = ledger.cancel_manual_capture(id, actor).await;
        ledger.close().await?;
        outcome
    })
    .await
    .map_err(|_| BackupManualCaptureError::Unavailable)?
    .map_err(public_error)?;
    Ok(status(record))
}

#[async_trait]
impl BackupManualCapturePort for BackupManualCaptureManager {
    async fn manual_settings(
        &self,
    ) -> Result<BackupManualCaptureSettings, BackupManualCaptureError> {
        settings(configured_manual_vault, ControlDatabaseConfig::from_env).await
    }

    async fn request_capture(
        &self,
        input: BackupManualCaptureRequest,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
        request(
            input,
            configured_manual_vault,
            ControlDatabaseConfig::from_env,
        )
        .await
    }

    async fn capture_status(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
        observe(request_id, ControlDatabaseConfig::from_env).await
    }

    async fn cancel_capture(
        &self,
        request_id: Uuid,
    ) -> Result<BackupManualCaptureStatus, BackupManualCaptureError> {
        cancel(request_id, ControlDatabaseConfig::from_env).await
    }
}

impl RecoveryLedger {
    async fn operator_manual_destination(
        &self,
        vault_id: Uuid,
    ) -> crate::Result<BackupManualCaptureSettings> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let outcome = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared(
                "SET LOCAL lock_timeout = '2s'; SET LOCAL statement_timeout = '3s'",
            )
            .await?;
            crate::catalog::require_passport_schema(&tx).await?;
            if !crate::manual::manual_claim_schema_present(&tx).await? {
                return Err(LedgerError::Prerequisite);
            }
            if tx
                .query_one_raw(stmt(
                    "SELECT 1 FROM backup_control.vaults WHERE vault_id=$1",
                    [vault_id.into()],
                ))
                .await?
                .is_none()
            {
                return Err(LedgerError::Prerequisite);
            }
            Ok(BackupManualCaptureSettings {
                vault_id,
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
    async fn manual_manage_scope_and_deployment_gate_precede_access() {
        let input = BackupManualCaptureRequest {
            request_id: Uuid::new_v4(),
            vault_id: Uuid::new_v4(),
        };
        for scope in [None, HostAuthorityContext::read(Uuid::new_v4())] {
            with_host_authority_scope(scope, async {
                assert_eq!(
                    settings(
                        || panic!("unauthorized vault"),
                        || panic!("unauthorized config")
                    )
                    .await,
                    Err(BackupManualCaptureError::Forbidden)
                );
                assert_eq!(
                    request(
                        input.clone(),
                        || panic!("unauthorized vault"),
                        || panic!("unauthorized config")
                    )
                    .await,
                    Err(BackupManualCaptureError::Forbidden)
                );
                assert_eq!(
                    observe(input.request_id, || panic!("unauthorized config")).await,
                    Err(BackupManualCaptureError::Forbidden)
                );
                assert_eq!(
                    cancel(input.request_id, || panic!("unauthorized config")).await,
                    Err(BackupManualCaptureError::Forbidden)
                );
            })
            .await;
        }
        with_host_authority_scope(HostAuthorityContext::manage(Uuid::new_v4()), async {
            assert_eq!(
                request(
                    BackupManualCaptureRequest {
                        request_id: Uuid::nil(),
                        ..input.clone()
                    },
                    || panic!("invalid input"),
                    || panic!("invalid input")
                )
                .await,
                Err(BackupManualCaptureError::InvalidRequest)
            );
            assert_eq!(
                request(
                    input.clone(),
                    || Ok(Uuid::new_v4()),
                    || panic!("wrong vault")
                )
                .await,
                Err(BackupManualCaptureError::InvalidRequest)
            );
            assert_eq!(
                request(
                    input.clone(),
                    || Err(LedgerError::Configuration),
                    || panic!("no deployment opt-in")
                )
                .await,
                Err(BackupManualCaptureError::Unavailable)
            );
            assert_eq!(
                settings(
                    || Err(LedgerError::Configuration),
                    || panic!("no deployment opt-in")
                )
                .await,
                Err(BackupManualCaptureError::Unavailable)
            );
            assert_eq!(
                observe(Uuid::nil(), || panic!("invalid input")).await,
                Err(BackupManualCaptureError::InvalidRequest)
            );
            assert_eq!(
                cancel(Uuid::nil(), || panic!("invalid input")).await,
                Err(BackupManualCaptureError::InvalidRequest)
            );
        })
        .await;
    }
}

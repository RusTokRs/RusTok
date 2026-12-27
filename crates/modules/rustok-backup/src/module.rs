use async_trait::async_trait;
use rustok_core::{HealthStatus, MigrationSource, ModuleKind, RusToKModule};
use sea_orm_migration::MigrationTrait;
use std::time::Duration;

use crate::{ControlDatabaseConfig, RecoveryLedger};

/// Mandatory installation-wide owner. Scheduling/capture is executed by
/// the separate offline worker, never by tenant lifecycle or a web request.
#[derive(Debug, Clone, Copy, Default)]
pub struct BackupModule;

impl BackupModule {
    pub fn new() -> Self {
        Self
    }

    /// Coarse, bounded diagnostic only. Never returns control credentials,
    /// archive metadata, operator IDs, or permission to run/restore a backup.
    pub async fn control_health(config: Option<ControlDatabaseConfig>) -> HealthStatus {
        let Some(config) = config else {
            return HealthStatus::Degraded;
        };
        match tokio::time::timeout(Duration::from_secs(3), async {
            let ledger = RecoveryLedger::connect(config).await?;
            let result = ledger.probe_control_schema().await;
            ledger.close().await?;
            result
        })
        .await
        {
            Ok(Ok(())) => HealthStatus::Healthy,
            _ => HealthStatus::Degraded,
        }
    }
}

impl MigrationSource for BackupModule {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        // Independent control schema is provisioned explicitly, never in the
        // application database, and is not imported from an archive.
        Vec::new()
    }
}

#[async_trait]
impl RusToKModule for BackupModule {
    fn slug(&self) -> &'static str {
        "backup"
    }

    fn name(&self) -> &'static str {
        "Backup"
    }

    fn description(&self) -> &'static str {
        "Installation-wide independent backup and recovery control plane"
    }

    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    fn kind(&self) -> ModuleKind {
        ModuleKind::Core
    }

    async fn health(&self) -> HealthStatus {
        Self::control_health(ControlDatabaseConfig::from_env().ok()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn backup_is_core_even_without_control_configuration() {
        let module = BackupModule::new();
        assert_eq!(module.kind(), ModuleKind::Core);
        assert_eq!(module.slug(), "backup");
        assert!(module.migrations().is_empty());
        assert!(module.permissions().is_empty());
        assert!(matches!(
            BackupModule::control_health(None).await,
            HealthStatus::Degraded
        ));
    }
}

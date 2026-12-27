//! Read-only comparison of the verified archive's diagnostic passport and
//! the current host's native registry. Never reads a vault or a tenant DB.
use std::{collections::BTreeMap, time::Duration};

use async_trait::async_trait;
use rustok_api::{HostAuthority, current_host_authority};
use rustok_backup_ports::{
    BackupRestoreModuleReview, BackupRestoreReview, BackupRestoreReviewError,
    BackupRestoreReviewPort, BackupRestoreVersionRelation, valid_archive_digest,
    validate_restore_review,
};
use rustok_core::{ModuleKind, ModuleRegistry};

use crate::{ArchivePassport, ControlDatabaseConfig, LedgerError, RecoveryLedger};

/// The native registry is supplied by trusted host composition, never input.
pub struct BackupRestoreReader {
    registry: ModuleRegistry,
}

impl BackupRestoreReader {
    pub fn new(registry: ModuleRegistry) -> Self {
        Self { registry }
    }
}

#[async_trait]
impl BackupRestoreReviewPort for BackupRestoreReader {
    async fn review_restore(
        &self,
        archive_sha256: String,
    ) -> Result<BackupRestoreReview, BackupRestoreReviewError> {
        if !current_host_authority().is_some_and(|authority| authority.allows(HostAuthority::Read))
        {
            return Err(BackupRestoreReviewError::Forbidden);
        }
        if !valid_archive_digest(&archive_sha256) {
            return Err(BackupRestoreReviewError::InvalidRequest);
        }
        // A missing/empty registry is unavailable, not an empty composition.
        if !self.registry.is_core("backup") || self.registry.list().len() > 256 {
            return Err(BackupRestoreReviewError::Unavailable);
        }
        let config =
            ControlDatabaseConfig::from_env().map_err(|_| BackupRestoreReviewError::Unavailable)?;
        let passport = tokio::time::timeout(Duration::from_secs(5), async {
            let ledger = RecoveryLedger::connect(config).await?;
            let result = ledger.archive_passport(&archive_sha256).await;
            ledger.close().await?;
            result
        })
        .await
        .map_err(|_| BackupRestoreReviewError::Unavailable)?
        .map_err(|error| match error {
            LedgerError::Prerequisite => BackupRestoreReviewError::PassportRequired,
            _ => BackupRestoreReviewError::Unavailable,
        })?
        .ok_or(BackupRestoreReviewError::NotFound)?;
        compare_registry(passport, &self.registry)
    }
}

fn compare_registry(
    passport: ArchivePassport,
    registry: &ModuleRegistry,
) -> Result<BackupRestoreReview, BackupRestoreReviewError> {
    let mut rows = BTreeMap::new();
    for source in passport.modules {
        rows.insert(
            source.slug.clone(),
            BackupRestoreModuleReview {
                slug: source.slug,
                source_always_on: Some(source.always_on),
                source_default_enabled: source.enabled_by_default,
                source_declared_version: source.declared_version,
                source_registry_version: source.registry_version,
                target_always_on: None,
                target_registry_version: None,
                version_relation: BackupRestoreVersionRelation::NotComparable,
            },
        );
    }
    for target in registry.list() {
        let slug = target.slug();
        let version = target.version();
        let row = rows
            .entry(slug.to_owned())
            .or_insert_with(|| BackupRestoreModuleReview {
                slug: slug.to_owned(),
                source_always_on: None,
                source_default_enabled: None,
                source_declared_version: None,
                source_registry_version: None,
                target_always_on: None,
                target_registry_version: None,
                version_relation: BackupRestoreVersionRelation::NotComparable,
            });
        row.target_always_on = Some(target.kind() == ModuleKind::Core);
        row.target_registry_version = Some(version.to_owned());
        row.version_relation = row.expected_version_relation();
    }
    let modules: Vec<_> = rows.into_values().collect();
    let requested = passport.archive_sha256.clone();
    validate_restore_review(
        BackupRestoreReview {
            archive_sha256: passport.archive_sha256,
            source_composition_sha256: passport.composition_sha256,
            migration_journal_sha256: passport.migration_journal_sha256,
            migration_count: passport.migration_count,
            membership_complete: modules
                .iter()
                .all(|row| row.source_always_on.is_none() || row.target_always_on.is_some()),
            modules,
            migration_compatibility_verified: false,
            restore_authorized: false,
        },
        &requested,
    )
}

//! Read-only handoff from a verified full or partial import to the target distribution's
//! canonical restored-phase CLI. This is operator review evidence, not release
//! authentication, DDL authority for a live database, or serving admission.

use crate::{
    CompositionPassport, IdentityEvidence, ReviewedDatabaseRestore,
    pack::open_regular,
    preview_identity, preview_migration_names,
    restore_db::staged_database_name,
    reviewed_import::{ArchiveDigestReader, ImportMode, plan_import},
    verify,
};
use anyhow::{Context, Result, ensure};
use rustok_migrations::{
    MigrationOwner,
    execution::{
        CapturedMigration, InstallationBindingTransition, RestoredExecutionPhase,
        RestoredPhasePreview, RestoredPhaseRequest,
    },
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};

fn read_bytes(path: &Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    open_regular(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "restored request evidence too large"
    );
    Ok(bytes)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read_bytes(path)?).context("parse restored request evidence")
}

pub fn prepare_full_migration_request(
    reader: impl Read,
    staged: &Path,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
) -> Result<RestoredPhasePreview> {
    prepare_migration_request(
        reader,
        staged,
        target,
        target_plan,
        target_evidence_dir,
        ImportMode::Full,
    )
}

pub fn prepare_partial_migration_request(
    reader: impl Read,
    staged: &Path,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
) -> Result<RestoredPhasePreview> {
    prepare_migration_request(
        reader,
        staged,
        target,
        target_plan,
        target_evidence_dir,
        ImportMode::Partial,
    )
}

fn prepare_migration_request(
    reader: impl Read,
    staged: &Path,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
    mode: ImportMode,
) -> Result<RestoredPhasePreview> {
    ensure!(
        fs::symlink_metadata(staged)?.is_dir(),
        "reviewed import evidence must be in a real private staging directory"
    );
    let receipt: ReviewedDatabaseRestore = read_json(&staged.join(mode.receipt_file()))?;
    receipt.database_identity.validate()?;
    ensure!(
        receipt.outcome == mode.outcome()
            && staged_database_name(staged)? == receipt.database
            && !receipt.migration_authorized
            && !receipt.serving_authorized
            && !receipt.storage_imported
            && fs::canonicalize(&receipt.staging)? == fs::canonicalize(staged)?,
        "reviewed import receipt does not identify this isolated staging directory"
    );

    let mut reader = ArchiveDigestReader::new(reader);
    let manifest = verify(&mut reader)?;
    let archive_sha256 = reader.finish();
    let reviewed = plan_import(
        &manifest,
        archive_sha256.clone(),
        target,
        mode,
        &receipt.excluded_modules,
    )?;
    let persisted: serde_json::Value = read_json(&staged.join(mode.plan_file()))?;
    ensure!(
        reviewed.acknowledgement_sha256 == receipt.acknowledgement_sha256
            && receipt.archive_migration_journal_sha256
                == manifest.migration_journal.entries_sha256
            && serde_json::to_value(&reviewed)? == persisted,
        "archive/target/exclusion evidence differs from acknowledged isolated import"
    );

    let names = preview_migration_names(&manifest.migration_journal, target_plan)?;
    match names.installation_binding_review.transition {
        InstallationBindingTransition::SameDeclaration => {}
        InstallationBindingTransition::StandardScopeChange => anyhow::bail!(
            "installation schema/composition binding differs; explicit rebinding is required"
        ),
        InstallationBindingTransition::UnsupportedLayoutChange => {
            anyhow::bail!("installation schema layout conversion is unsupported")
        }
    }
    ensure!(
        names.target_nontransactional_pending.is_empty(),
        "target contains unsupported nontransactional pending steps"
    );

    let source = manifest
        .identity_evidence
        .as_ref()
        .context("source registry and migration contributor evidence required")?;
    let candidate = IdentityEvidence::read(
        target_evidence_dir,
        Some(target_plan),
        &manifest.migration_journal,
    )?
    .context("target registry and migration contributor evidence required")?;
    let source_applied = source
        .applied_migrations
        .as_ref()
        .context("source migration contributor report required")?;
    let target_applied = candidate
        .applied_migrations
        .as_ref()
        .context("target migration contributor report required")?;
    ensure!(
        target_applied.inventory_sha256 == names.target_inventory_sha256,
        "target evidence differs from reviewed inventory"
    );
    let identity = preview_identity(
        &manifest.composition,
        target,
        &manifest.migration_journal,
        Some(source),
        Some(&candidate),
    )?;
    ensure!(
        identity.missing_source_registry_versions.is_empty()
            && identity.missing_target_registry_versions.is_empty()
            && identity.source_registry_extra_modules.is_empty()
            && identity.target_registry_extra_modules.is_empty()
            && identity.source_migration_owners_without_registry.is_empty()
            && identity.target_migration_owners_without_registry.is_empty(),
        "complete and consistent source/target registry and contributor evidence is required"
    );

    // The actual target runner also compares its compiled inventory
    // digest. Refuse steps contributed by modules outside the target review.
    let bytes = read_bytes(target_plan)?;
    ensure!(
        hex::encode(Sha256::digest(&bytes)) == names.target_inventory_sha256,
        "target inventory changed during request preparation"
    );
    let declarations: serde_json::Value = serde_json::from_slice(&bytes)?;
    let active: BTreeSet<_> = target
        .modules
        .iter()
        .map(|module| module.slug.as_str())
        .collect();
    let entries = declarations["entries"]
        .as_array()
        .context("target inventory declarations missing")?;
    for entry in entries {
        let owner = &entry["owner"];
        ensure!(
            match owner["kind"].as_str() {
                Some("platform") => true,
                Some("module") => owner["slug"]
                    .as_str()
                    .is_some_and(|slug| active.contains(slug)),
                _ => false,
            },
            "target inventory contains a migration contributor outside the reviewed target composition"
        );
    }

    let omitted: BTreeSet<_> = receipt
        .excluded_modules
        .iter()
        .map(String::as_str)
        .collect();
    let absent: BTreeSet<_> = names
        .applied_missing_from_target
        .iter()
        .map(String::as_str)
        .collect();
    let from = source_applied
        .entries
        .iter()
        .map(|entry| (entry.migration.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    let to = target_applied
        .entries
        .iter()
        .map(|entry| (entry.migration.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    let mut captured = Vec::new();
    for row in &manifest.migration_journal.entries {
        let evidence = from
            .get(row.version.as_str())
            .context("applied migration lacks source contributor evidence")?;
        let owner = match &evidence.owner {
            crate::MigrationOwner::Platform => MigrationOwner::Platform,
            crate::MigrationOwner::Module { slug } => MigrationOwner::Module { slug: slug.clone() },
        };
        if absent.contains(row.version.as_str()) {
            ensure!(
                matches!(&owner, MigrationOwner::Module { slug } if omitted.contains(slug.as_str())),
                "missing applied migration is not attributable to an acknowledged excluded module"
            );
        } else {
            let next = to
                .get(row.version.as_str())
                .context("applied migration lacks target contributor evidence")?;
            ensure!(
                evidence.owner == next.owner
                    && evidence.local_links_checked
                    && next.local_links_checked
                    && evidence.local_source_sha256.is_some()
                    && evidence.local_source_sha256 == next.local_source_sha256,
                "applied migration contributor or local source evidence differs or is incomplete"
            );
        }
        captured.push(CapturedMigration {
            version: row.version.clone(),
            applied_at: row.applied_at,
            owner,
        });
    }

    RestoredPhasePreview::new(RestoredPhaseRequest {
        archive_sha256,
        target_manifest_sha256: target.declared_manifest_sha256.clone(),
        import_acknowledgement_sha256: receipt.acknowledgement_sha256,
        target_inventory_sha256: names.target_inventory_sha256,
        phase: RestoredExecutionPhase {
            isolated_database: receipt.database,
            database_identity: receipt.database_identity,
            captured,
            excluded_modules: receipt.excluded_modules,
            steps: names.target_not_applied,
        },
    })
    .context("construct reviewed restored migration request")
}

//! Read-only handoff from a verified full or partial import to the target distribution's
//! canonical restored-phase CLI. This is operator review evidence, not release
//! authentication, DDL authority for a live database, or serving admission.

use crate::{
    CompositionPassport, IdentityEvidence, Manifest, ReviewedDatabaseRestore,
    ReviewedRestorePreview,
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
        RestoredHistoryCandidate, RestoredHistoryRequest, RestoredPhasePreview,
        RestoredPhaseRequest, RestoredTargetModule, installation_binding,
        resolve_schema_only_contributors,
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
        false,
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
        false,
    )
}

/// Prepare a digest-bound, non-executable candidate for the linked
/// migration owner's separate read-only Standard scope review.
pub fn prepare_standard_scope_review(
    reader: impl Read,
    staged: &Path,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
    partial: bool,
) -> Result<RestoredPhasePreview> {
    let mode = if partial {
        ImportMode::Partial
    } else {
        ImportMode::Full
    };
    prepare_migration_request(
        reader,
        staged,
        target,
        target_plan,
        target_evidence_dir,
        mode,
        true,
    )
}

fn prepare_migration_request(
    reader: impl Read,
    staged: &Path,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
    mode: ImportMode,
    review_scope_change: bool,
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
        archive_sha256,
        target,
        mode,
        &receipt.excluded_modules,
    )?;
    let persisted: serde_json::Value = read_json(&staged.join(mode.plan_file()))?;
    ensure!(
        reviewed.acknowledgement_sha256 == receipt.acknowledgement_sha256
            && receipt.archive_migration_journal_sha256
                == manifest.migration_journal.entries_sha256
            && receipt.excluded_modules.iter().eq(reviewed
                .plan
                .excluded_modules
                .iter()
                .map(|module| &module.slug))
            && serde_json::to_value(&reviewed)? == persisted,
        "archive/target/exclusion evidence differs from acknowledged isolated import"
    );

    let history = derive_history_request(
        &manifest,
        &reviewed,
        target,
        target_plan,
        target_evidence_dir,
        review_scope_change,
    )?;
    RestoredPhasePreview::new(RestoredPhaseRequest {
        archive_sha256: history.archive_sha256,
        target_manifest_sha256: history.target_manifest_sha256,
        import_acknowledgement_sha256: history.import_acknowledgement_sha256,
        target_inventory_sha256: history.target_inventory_sha256,
        phase: RestoredExecutionPhase {
            isolated_database: receipt.database,
            database_identity: receipt.database_identity,
            captured: history.captured,
            excluded_modules: history.excluded_modules,
            steps: history.steps,
        },
    })
    .context("construct reviewed restored migration request")
}

/// Review integrity and declared history against the exact target files
/// before creating a database. A linked target still has to run its canonical
/// migration planner and separately verify release and authority.
pub fn preview_restored_history(
    reader: impl Read,
    expected_archive_sha256: &str,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
    excluded_modules: Option<&[String]>,
    review_scope_change: bool,
) -> Result<RestoredHistoryCandidate> {
    ensure!(
        expected_archive_sha256.len() == 64
            && expected_archive_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "invalid expected archive digest"
    );
    let mut reader = ArchiveDigestReader::new(reader);
    let manifest = verify(&mut reader)?;
    let archive_sha256 = reader.finish();
    ensure!(
        archive_sha256 == expected_archive_sha256,
        "archive digest mismatch"
    );
    let mode = if excluded_modules.is_some() {
        ImportMode::Partial
    } else {
        ImportMode::Full
    };
    let reviewed = plan_import(
        &manifest,
        archive_sha256,
        target,
        mode,
        excluded_modules.unwrap_or_default(),
    )?;
    RestoredHistoryCandidate::new(derive_history_request(
        &manifest,
        &reviewed,
        target,
        target_plan,
        target_evidence_dir,
        review_scope_change,
    )?)
    .context("construct pre-import migration history candidate")
}

fn derive_history_request(
    manifest: &Manifest,
    reviewed: &ReviewedRestorePreview,
    target: &CompositionPassport,
    target_plan: &Path,
    target_evidence_dir: &Path,
    review_scope_change: bool,
) -> Result<RestoredHistoryRequest> {
    let names = preview_migration_names(&manifest.migration_journal, target_plan)?;
    match names.installation_binding_review.transition {
        InstallationBindingTransition::SameDeclaration if !review_scope_change => {}
        InstallationBindingTransition::SameDeclaration => {
            anyhow::bail!("Standard scope review requires a changed Standard binding")
        }
        InstallationBindingTransition::StandardScopeChange if review_scope_change => {}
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
        .map(|module| module.slug.clone())
        .collect();
    let mut contributors = BTreeSet::new();
    let entries = declarations["entries"]
        .as_array()
        .context("target inventory declarations missing")?;
    for entry in entries {
        let owner = &entry["owner"];
        if review_scope_change
            && entry["migration"]
                .as_str()
                .is_some_and(installation_binding)
        {
            ensure!(
                owner["kind"] == "platform",
                "target Standard binding must be a platform contributor"
            );
        }
        match owner["kind"].as_str() {
            Some("platform") => {}
            Some("module") => {
                let slug = owner["slug"]
                    .as_str()
                    .context("target migration contributor missing")?;
                ensure!(
                    rustok_manifest::is_valid_module_slug(slug),
                    "invalid target migration contributor"
                );
                contributors.insert(slug.to_owned());
            }
            _ => anyhow::bail!("target migration contributor has unknown kind"),
        }
    }

    ensure!(
        contributors
            .iter()
            .eq(target_applied.inventory_contributors.iter()),
        "target contributor roster differs from reviewed inventory"
    );
    let target_schema_only_contributors = resolve_schema_only_contributors(
        &contributors,
        &target_applied.schema_only_contributors,
        &active,
    )?;
    ensure!(
        target_schema_only_contributors == identity.target_schema_only_contributors,
        "target schema-only contributors differ from reviewed registry/inventory"
    );
    let target_registry = candidate
        .module_registry
        .as_ref()
        .context("target registry evidence required")?;
    let target_modules = target_registry
        .modules
        .iter()
        .zip(&target.modules)
        .map(|(observed, declared)| {
            ensure!(
                observed.slug == declared.slug
                    && (observed.kind == "core")
                        == (declared.required || declared.runtime == "extension"),
                "target registry classification differs from reviewed target declaration"
            );
            Ok(RestoredTargetModule {
                slug: observed.slug.clone(),
                version: observed.version.clone(),
                always_on: observed.kind == "core",
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let excluded_modules: Vec<String> = reviewed
        .plan
        .excluded_modules
        .iter()
        .map(|module| module.slug.clone())
        .collect();
    ensure!(
        identity
            .source_schema_only_contributors
            .iter()
            .chain(&target_schema_only_contributors)
            .all(|slug| !excluded_modules.contains(slug)),
        "a schema-only contributor cannot be a missing optional runtime exclusion"
    );
    let omitted: BTreeSet<_> = excluded_modules.iter().map(String::as_str).collect();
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
        if absent.contains(row.version.as_str())
            && review_scope_change
            && installation_binding(&row.version)
        {
            ensure!(
                owner == MigrationOwner::Platform
                    && evidence.local_links_checked
                    && evidence.local_source_sha256.is_some(),
                "historical Standard binding requires local platform contributor evidence"
            );
        } else if absent.contains(row.version.as_str()) {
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

    Ok(RestoredHistoryRequest {
        archive_sha256: reviewed.plan.archive_sha256.clone(),
        target_manifest_sha256: target.declared_manifest_sha256.clone(),
        import_acknowledgement_sha256: reviewed.acknowledgement_sha256.clone(),
        target_inventory_sha256: names.target_inventory_sha256,
        installation_binding: names.installation_binding_review,
        target_modules,
        source_schema_only_contributors: identity.source_schema_only_contributors,
        target_schema_only_contributors,
        captured,
        excluded_modules,
        steps: names
            .target_not_applied
            .into_iter()
            .filter(|name| !review_scope_change || !installation_binding(name))
            .collect(),
    })
}

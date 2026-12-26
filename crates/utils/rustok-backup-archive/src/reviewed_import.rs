//! Target-reviewed *isolated* database import, with explicit partial policy.
//! No data is removed, migrations are not run, and nothing admits serving.

use crate::{CompositionPassport, Manifest, verify};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
};

/// The exact archive bytes are hashed while the existing verifier reads them.
/// Valid verification consumes all bytes including the bounded tar trailer.
pub(crate) struct ArchiveDigestReader<R> {
    inner: R,
    digest: Sha256,
    bytes_read: u64,
}

impl<R> ArchiveDigestReader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self {
            inner,
            digest: Sha256::new(),
            bytes_read: 0,
        }
    }

    #[cfg(feature = "catalog-control")]
    pub(crate) fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    pub(crate) fn finish(self) -> String {
        hex::encode(self.digest.finalize())
    }
}

impl<R: Read> Read for ArchiveDigestReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.bytes_read = self
            .bytes_read
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("archive byte count overflow"))?;
        self.digest.update(&buffer[..count]);
        Ok(count)
    }
}

#[derive(Debug, Serialize)]
pub struct ExcludedOptionalModule {
    pub slug: String,
    pub declared_version: Option<String>,
    pub observed_version: Option<String>,
    /// Contributing source report names only; the report may be incomplete.
    pub recorded_migration_names: Vec<String>,
    /// No generic table/row attribution is inferred from a module slug.
    pub data_status: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ReviewedRestorePlan {
    pub operation: &'static str,
    pub archive_sha256: String,
    pub source_manifest_sha256: String,
    pub target_manifest_sha256: String,
    pub archive_migration_journal_sha256: String,
    pub excluded_modules: Vec<ExcludedOptionalModule>,
    pub applied_migrations_without_contributor_evidence: Vec<String>,
    pub historical_contributors_without_source_module: Vec<String>,
    pub warning: &'static str,
    pub data_retention: &'static str,
    pub migration_authorized: bool,
    pub serving_authorized: bool,
}

#[derive(Debug, Serialize)]
pub struct ReviewedRestorePreview {
    pub plan: ReviewedRestorePlan,
    /// Explicit acknowledgement binds to the exact verified archive, target
    /// composition and named exclusions. It is not a signature or live authority.
    pub acknowledgement_sha256: String,
}

#[derive(Clone, Copy)]
pub(crate) enum ImportMode {
    Full,
    Partial,
}

impl ImportMode {
    pub(crate) fn outcome(self) -> &'static str {
        match self {
            Self::Full => "isolated_full_database_import",
            Self::Partial => "isolated_partial_database_import",
        }
    }

    pub(crate) fn plan_file(self) -> &'static str {
        match self {
            Self::Full => "full-restore-plan.json",
            Self::Partial => "partial-restore-plan.json",
        }
    }

    pub(crate) fn receipt_file(self) -> &'static str {
        match self {
            Self::Full => "full-import-receipt.json",
            Self::Partial => "partial-import-receipt.json",
        }
    }
}

/// Default reviewed import requires every source module; extra target modules
/// are allowed. No source owner may be silently omitted.
pub fn preview_full_restore(
    reader: impl Read,
    target: &CompositionPassport,
) -> Result<ReviewedRestorePreview> {
    let mut reader = ArchiveDigestReader::new(reader);
    let manifest = verify(&mut reader)?;
    plan_import(&manifest, reader.finish(), target, ImportMode::Full, &[])
}

/// Read-only preview; the operator must name precisely the absent optional
/// native modules, even when their retained data is unknown.
pub fn preview_partial_restore(
    reader: impl Read,
    target: &CompositionPassport,
    excluded: &[String],
) -> Result<ReviewedRestorePreview> {
    let mut reader = ArchiveDigestReader::new(reader);
    let manifest = verify(&mut reader)?;
    plan_import(
        &manifest,
        reader.finish(),
        target,
        ImportMode::Partial,
        excluded,
    )
}

pub(crate) fn plan_import(
    manifest: &Manifest,
    archive_sha256: String,
    target: &CompositionPassport,
    mode: ImportMode,
    excluded: &[String],
) -> Result<ReviewedRestorePreview> {
    ensure!(
        archive_sha256.len() == 64
            && archive_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "invalid verified archive digest"
    );
    manifest.composition.validate()?;
    target.validate()?;
    manifest.migration_journal.validate()?;
    if let Some(evidence) = &manifest.identity_evidence {
        evidence.validate(&manifest.migration_journal)?;
    }
    let selected: BTreeMap<_, _> = manifest
        .composition
        .modules
        .iter()
        .map(|m| (m.slug.as_str(), m))
        .collect();
    let target_modules: BTreeSet<_> = target.modules.iter().map(|m| m.slug.as_str()).collect();
    let missing: BTreeSet<_> = selected
        .keys()
        .copied()
        .filter(|slug| !target_modules.contains(*slug))
        .collect();
    let named: BTreeSet<_> = excluded.iter().map(String::as_str).collect();
    match mode {
        ImportMode::Full => ensure!(
            named.is_empty() && excluded.is_empty() && missing.is_empty(),
            "full recovery requires every source module; use an explicit partial review for missing optional modules"
        ),
        ImportMode::Partial => {
            ensure!(
                !named.is_empty() && named.len() == excluded.len(),
                "name distinct missing optional modules for partial recovery"
            );
            ensure!(
                named == missing,
                "partial recovery exclusions must exactly match missing source modules"
            );
        }
    }

    let registry: BTreeMap<_, _> = manifest
        .identity_evidence
        .as_ref()
        .and_then(|e| e.module_registry.as_ref())
        .into_iter()
        .flat_map(|r| &r.modules)
        .map(|m| (m.slug.as_str(), m))
        .collect();
    // An observed owner outside the declaration cannot be accounted for by
    // either reviewed mode.
    ensure!(
        registry.keys().all(|slug| selected.contains_key(slug)),
        "archived registry contains undeclared modules"
    );
    let mut contributors: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut attributed = BTreeSet::new();
    if let Some(evidence) = manifest
        .identity_evidence
        .as_ref()
        .and_then(|e| e.applied_migrations.as_ref())
    {
        for entry in &evidence.entries {
            attributed.insert(entry.migration.as_str());
            if let crate::MigrationOwner::Module { slug } = &entry.owner {
                contributors
                    .entry(slug.as_str())
                    .or_default()
                    .push(entry.migration.clone());
            }
        }
    }
    let historical_contributors_without_source_module = contributors
        .keys()
        .filter(|slug| !selected.contains_key(*slug))
        .map(|slug| (*slug).to_owned())
        .collect();
    for target_module in &target.modules {
        if let Some(source_module) = selected.get(target_module.slug.as_str()) {
            ensure!(
                !source_module.required || target_module.required,
                "target reclassifies required source module {}",
                source_module.slug
            );
        }
    }
    let mut modules = Vec::new();
    for slug in &named {
        let module = selected
            .get(slug)
            .context("missing source module for named exception")?;
        ensure!(
            !module.required
                && module.runtime == "module"
                && !registry.get(slug).is_some_and(|m| m.kind == "core"),
            "partial recovery cannot exclude required Core or deployment extension module {slug}"
        );
        for retained in selected
            .values()
            .filter(|m| !named.contains(m.slug.as_str()))
        {
            ensure!(
                !retained
                    .dependencies
                    .iter()
                    .any(|dependency| dependency.as_str() == *slug),
                "retained source module {} depends on excluded module {slug}",
                retained.slug
            );
        }
        modules.push(ExcludedOptionalModule {
            slug: (*slug).to_owned(),
            declared_version: module.version.clone(),
            observed_version: registry.get(slug).map(|m| m.version.clone()),
            recorded_migration_names: contributors.remove(slug).unwrap_or_default(),
            data_status: "unknown",
        });
    }
    let plan = ReviewedRestorePlan {
        operation: mode.outcome(),
        archive_sha256,
        source_manifest_sha256: manifest.composition.declared_manifest_sha256.clone(),
        target_manifest_sha256: target.declared_manifest_sha256.clone(),
        archive_migration_journal_sha256: manifest.migration_journal.entries_sha256.clone(),
        excluded_modules: modules,
        applied_migrations_without_contributor_evidence: manifest
            .migration_journal
            .entries
            .iter()
            .filter(|row| !attributed.contains(row.version.as_str()))
            .map(|row| row.version.clone())
            .collect(),
        historical_contributors_without_source_module,
        warning: match mode {
            ImportMode::Full => {
                "All declared source modules are present. Data ownership and cross-owner compatibility remain unverified. This imports all database data only into a new isolated target; no migration or serving is authorized."
            }
            ImportMode::Partial => {
                "Excluded functionality is unavailable. Data ownership and cross-owner compatibility remain unverified. This imports all database data only into a new isolated target; no migration or serving is authorized."
            }
        },
        data_retention: "retain_entire_dump_journal_and_staged_objects",
        migration_authorized: false,
        serving_authorized: false,
    };
    let acknowledgement_sha256 = hex::encode(Sha256::digest(serde_json::to_vec(&plan)?));
    Ok(ReviewedRestorePreview {
        plan,
        acknowledgement_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppliedMigration, MigrationJournal, Payload};

    fn composition(toml: &str) -> CompositionPassport {
        CompositionPassport::parse(toml.as_bytes()).unwrap()
    }

    fn manifest(source: &str) -> Manifest {
        Manifest {
            format_version: crate::FORMAT_VERSION,
            source_release: None,
            postgres_major: 16,
            composition: composition(source),
            migration_journal: MigrationJournal::new(vec![AppliedMigration {
                version: "m_fixture".into(),
                applied_at: 1,
            }])
            .unwrap(),
            identity_evidence: None,
            database: Payload {
                bytes: 5,
                sha256: "a".repeat(64),
            },
            objects: vec![],
        }
    }

    fn plan_partial(
        manifest: &Manifest,
        archive_sha256: String,
        target: &CompositionPassport,
        excluded: &[String],
    ) -> Result<ReviewedRestorePreview> {
        plan_import(
            manifest,
            archive_sha256,
            target,
            ImportMode::Partial,
            excluded,
        )
    }

    #[test]
    fn full_plan_requires_all_source_modules_and_binds_exact_target() {
        let source = manifest(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nbusiness_plus={crate='rustok-business-plus'}",
        );
        let target = composition(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nbusiness_plus={crate='rustok-business-plus'}\nextra={crate='rustok-extra'}",
        );
        let full = plan_import(&source, "a".repeat(64), &target, ImportMode::Full, &[]).unwrap();
        assert_eq!(full.plan.operation, "isolated_full_database_import");
        assert!(full.plan.excluded_modules.is_empty());
        assert!(!full.plan.migration_authorized && !full.plan.serving_authorized);
        let changed = plan_import(&source, "b".repeat(64), &target, ImportMode::Full, &[]).unwrap();
        assert_ne!(full.acknowledgement_sha256, changed.acknowledgement_sha256);
        let missing = composition("schema=2\n[modules]\nbase={crate='rustok-base',required=true}");
        assert!(plan_import(&source, "a".repeat(64), &missing, ImportMode::Full, &[]).is_err());
        assert!(
            plan_import(
                &source,
                "a".repeat(64),
                &missing,
                ImportMode::Full,
                &["business_plus".into()]
            )
            .is_err()
        );
        assert!(plan_import(&source, "a".repeat(64), &target, ImportMode::Partial, &[]).is_err());
        let partial = plan_import(
            &source,
            "a".repeat(64),
            &missing,
            ImportMode::Partial,
            &["business_plus".into()],
        )
        .unwrap();
        assert_ne!(full.acknowledgement_sha256, partial.acknowledgement_sha256);
        let reclassified = composition(
            "schema=2\n[modules]\nbase={crate='rustok-base'}\nbusiness_plus={crate='rustok-business-plus'}",
        );
        assert!(
            plan_import(
                &source,
                "a".repeat(64),
                &reclassified,
                ImportMode::Full,
                &[]
            )
            .is_err()
        );
    }

    #[test]
    fn partial_plan_binds_archive_target_and_exact_optional_exception() {
        let source = manifest(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nbusiness_plus={crate='rustok-business-plus',depends_on=['base']}",
        );
        let target = composition("schema=2\n[modules]\nbase={crate='rustok-base',required=true}");
        let names = vec!["business_plus".to_owned()];
        let preview = plan_partial(&source, "a".repeat(64), &target, &names).unwrap();
        assert_eq!(preview.plan.excluded_modules[0].data_status, "unknown");
        assert!(!preview.plan.serving_authorized && !preview.plan.migration_authorized);
        assert_eq!(
            preview.plan.applied_migrations_without_contributor_evidence,
            ["m_fixture"]
        );
        assert!(plan_partial(&source, "a".repeat(64), &target, &[]).is_err());
        assert!(plan_partial(&source, "a".repeat(64), &target, &["base".into()]).is_err());
        assert!(
            plan_partial(
                &source,
                "a".repeat(64),
                &target,
                &[names[0].clone(), names[0].clone()]
            )
            .is_err()
        );
        let changed_target = composition(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nextra={crate='rustok-extra'}",
        );
        let changed = plan_partial(&source, "a".repeat(64), &changed_target, &names).unwrap();
        assert_ne!(
            preview.acknowledgement_sha256,
            changed.acknowledgement_sha256
        );
        let different_archive = plan_partial(&source, "b".repeat(64), &target, &names).unwrap();
        assert_ne!(
            preview.acknowledgement_sha256,
            different_archive.acknowledgement_sha256
        );

        let missing_core = composition("schema=2\n[modules]\nextra={crate='rustok-extra'}");
        assert!(
            plan_partial(
                &source,
                "a".repeat(64),
                &missing_core,
                &["base".into(), "business_plus".into()]
            )
            .is_err()
        );
        let dependent = manifest(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nbusiness_plus={crate='rustok-business-plus'}\nconsumer={crate='rustok-consumer',depends_on=['business_plus']}",
        );
        let target = composition(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nconsumer={crate='rustok-consumer'}",
        );
        assert!(plan_partial(&dependent, "a".repeat(64), &target, &names).is_err());
        let extension = manifest(
            "schema=2\n[modules]\nbase={crate='rustok-base',required=true}\nbusiness_plus={crate='rustok-business-plus',runtime='extension'}",
        );
        assert!(plan_partial(&extension, "a".repeat(64), &target, &names).is_err());
    }
}

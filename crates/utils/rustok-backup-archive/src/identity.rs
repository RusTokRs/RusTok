//! Data-free projections of operator-staged canonical registry and migration
//! source reports. They are comparison evidence, not runtime attestation,
//! source ownership authority, or permission to execute migrations.

use crate::{CompositionPassport, MigrationJournal, pack::open_regular, valid_label};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::Path,
};

const MAX_REPORT_BYTES: u64 = 16 * 1024 * 1024;
const MAX_MODULES: usize = 256;
const MAX_MIGRATIONS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityEvidence {
    pub module_registry: Option<RegistryEvidence>,
    pub applied_migrations: Option<MigrationSourceEvidence>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryEvidence {
    pub report_sha256: String,
    pub snapshot: String,
    pub modules: Vec<RegistryModule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryModule {
    pub slug: String,
    pub version: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationSourceEvidence {
    pub report_sha256: String,
    pub inventory_sha256: String,
    // Old immutable backups lacked this declaration. No exception is
    // inferred from their omission; the selected target must account for
    // every unregistered historical contributor separately.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schema_only_contributors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inventory_contributors: Vec<String>,
    pub entries: Vec<MigrationIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationIdentity {
    pub migration: String,
    pub owner: MigrationOwner,
    /// Digest of the declared local migration source inputs in the canonical
    /// bound report, not a verified executable or transitive source digest.
    pub local_source_sha256: Option<String>,
    pub local_links_checked: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MigrationOwner {
    Platform,
    Module { slug: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryPage {
    rows: Vec<RegistryPageRow>,
    snapshot: String,
    total_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegistryPageRow {
    module_slug: String,
    version: String,
    kind: String,
}

#[derive(Deserialize)]
struct ExportedPlan {
    schema_version: u32,
    migrations: Vec<String>,
    entries: Vec<serde_json::Value>,
    #[serde(default)]
    schema_only_contributors: Vec<String>,
}

#[derive(Deserialize)]
struct BoundReport {
    schema_version: u32,
    scope: String,
    inventory_sha256: String,
    entries: Vec<BoundEntry>,
}

#[derive(Deserialize)]
struct BoundEntry {
    declaration: serde_json::Value,
    source: Option<BoundSource>,
}

#[derive(Deserialize)]
struct Declaration {
    migration: String,
    owner: MigrationOwner,
}

#[derive(Deserialize)]
struct BoundSource {
    migration: String,
    sha256: String,
    files: Vec<BoundSourceFile>,
    checked_local_sources: Option<Vec<String>>,
}

#[derive(Deserialize, Serialize)]
struct BoundSourceFile {
    path: String,
    mode: String,
    sha256: String,
}

fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn valid_version(value: &str) -> bool {
    valid_label(value, 128)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_'))
}

fn read(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_regular(path)?
        .take(MAX_REPORT_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_REPORT_BYTES,
        "identity evidence report too large"
    );
    Ok(bytes)
}

fn optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(read(path)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("inspect identity evidence"),
    }
}

impl RegistryEvidence {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let pages: Vec<RegistryPage> =
            serde_json::from_slice(bytes).context("parse complete static registry pages")?;
        ensure!(
            !pages.is_empty() && pages.len() <= MAX_MODULES,
            "invalid registry page count"
        );
        let count = pages[0].total_count;
        let snapshot = pages[0].snapshot.clone();
        ensure!(
            count > 0 && count <= MAX_MODULES,
            "invalid registry total count"
        );
        let mut modules = Vec::with_capacity(count);
        for page in pages {
            ensure!(
                page.snapshot == snapshot
                    && page.total_count == count
                    && !page.rows.is_empty()
                    && page.rows.len() <= 100,
                "inconsistent registry pages"
            );
            for row in page.rows {
                ensure!(modules.len() < count, "too many registry rows");
                modules.push(RegistryModule {
                    slug: row.module_slug,
                    version: row.version,
                    kind: row.kind,
                });
            }
        }
        ensure!(
            modules.len() == count,
            "incomplete static registry observation"
        );
        let evidence = Self {
            report_sha256: digest(bytes),
            snapshot,
            modules,
        };
        evidence.validate()?;
        Ok(evidence)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            valid_digest(&self.report_sha256)
                && self
                    .snapshot
                    .strip_prefix("sha256:")
                    .is_some_and(valid_digest)
                && !self.modules.is_empty()
                && self.modules.len() <= MAX_MODULES,
            "invalid registry evidence"
        );
        ensure!(
            self.modules
                .windows(2)
                .all(|rows| rows[0].slug < rows[1].slug)
                && self
                    .modules
                    .iter()
                    .all(|row| rustok_manifest::is_valid_module_slug(&row.slug)
                        && valid_version(&row.version)
                        && matches!(row.kind.as_str(), "core" | "optional")),
            "invalid or duplicate registry module evidence"
        );
        Ok(())
    }
}

impl MigrationSourceEvidence {
    fn parse(plan: &[u8], report: &[u8], journal: &MigrationJournal) -> Result<Self> {
        let plan_digest = digest(plan);
        let plan: ExportedPlan =
            serde_json::from_slice(plan).context("parse exported migration inventory")?;
        let bound: BoundReport =
            serde_json::from_slice(report).context("parse bound local migration source report")?;
        ensure!(
            plan.schema_version == 1
                && bound.schema_version == 1
                && bound.scope == "local-executable-inventory-source-inputs"
                && bound.inventory_sha256 == plan_digest,
            "source report is not bound to supplied migration inventory"
        );
        ensure!(
            !plan.migrations.is_empty()
                && plan.migrations.len() <= MAX_MIGRATIONS
                && plan.migrations.len() == plan.entries.len()
                && plan.entries.len() == bound.entries.len(),
            "incomplete bound migration inventory"
        );
        let applied: BTreeSet<&str> = journal
            .entries
            .iter()
            .map(|row| row.version.as_str())
            .collect();
        let mut seen = BTreeSet::new();
        let mut contributor_slugs = BTreeSet::new();
        let mut entries = Vec::new();
        for ((name, declaration), entry) in
            plan.migrations.iter().zip(&plan.entries).zip(bound.entries)
        {
            ensure!(
                entry.declaration == *declaration
                    && seen.insert(name.as_str())
                    && ["owner", "after", "safety", "use_transaction"]
                        .iter()
                        .all(|field| declaration.get(*field).is_some()),
                "misaligned or duplicate bound migration declaration"
            );
            let declaration: Declaration = serde_json::from_value(entry.declaration)
                .context("read canonical migration owner")?;
            ensure!(
                declaration.migration == *name && valid_label(name, 1024) && name.trim() == name,
                "invalid migration declaration identity"
            );
            let (local_source_sha256, local_links_checked) = match entry.source {
                Some(source) => {
                    ensure!(
                        source.migration == *name
                            && valid_digest(&source.sha256)
                            && !source.files.is_empty()
                            && source
                                .files
                                .windows(2)
                                .all(|pair| pair[0].path < pair[1].path)
                            && source.files.iter().all(|file| valid_digest(&file.sha256)
                                && matches!(file.mode.as_str(), "100644" | "100755")),
                        "invalid bound migration source identity"
                    );
                    ensure!(
                        source.sha256 == digest(&serde_json::to_vec(&source.files)?),
                        "bound migration source metadata digest mismatch"
                    );
                    if let Some(paths) = &source.checked_local_sources {
                        ensure!(
                            !paths.is_empty()
                                && paths.windows(2).all(|pair| pair[0] < pair[1])
                                && paths.iter().all(|path| source
                                    .files
                                    .binary_search_by(|file| file.path.cmp(path))
                                    .is_ok()),
                            "invalid checked migration source links"
                        );
                    }
                    (Some(source.sha256), source.checked_local_sources.is_some())
                }
                None => (None, false),
            };
            if let MigrationOwner::Module { slug } = &declaration.owner {
                ensure!(
                    rustok_manifest::is_valid_module_slug(slug),
                    "invalid bound migration contributor"
                );
                contributor_slugs.insert(slug.clone());
            }
            if applied.contains(name.as_str()) {
                entries.push(MigrationIdentity {
                    migration: name.clone(),
                    owner: declaration.owner,
                    local_source_sha256,
                    local_links_checked,
                });
            }
        }
        ensure!(
            plan.schema_only_contributors
                .iter()
                .all(|slug| contributor_slugs.contains(slug)),
            "schema-only declaration has no contributed migration"
        );
        entries.sort_by(|a, b| a.migration.cmp(&b.migration));
        let evidence = Self {
            report_sha256: digest(report),
            inventory_sha256: plan_digest,
            schema_only_contributors: plan.schema_only_contributors,
            inventory_contributors: contributor_slugs.into_iter().collect(),
            entries,
        };
        evidence.validate(journal)?;
        Ok(evidence)
    }

    fn validate(&self, journal: &MigrationJournal) -> Result<()> {
        ensure!(
            valid_digest(&self.report_sha256)
                && valid_digest(&self.inventory_sha256)
                && self.entries.len() <= journal.entries.len()
                && self.schema_only_contributors.len() <= MAX_MODULES
                && self
                    .schema_only_contributors
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
                && self
                    .schema_only_contributors
                    .iter()
                    .all(|slug| rustok_manifest::is_valid_module_slug(slug))
                && self.inventory_contributors.len() <= MAX_MODULES
                && self
                    .inventory_contributors
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
                && self
                    .inventory_contributors
                    .iter()
                    .all(|slug| rustok_manifest::is_valid_module_slug(slug))
                && self
                    .schema_only_contributors
                    .iter()
                    .all(|slug| self.inventory_contributors.contains(slug)),
            "invalid migration source evidence"
        );
        ensure!(
            self.entries
                .windows(2)
                .all(|rows| rows[0].migration < rows[1].migration),
            "invalid or duplicate migration source evidence"
        );
        let applied: BTreeSet<&str> = journal
            .entries
            .iter()
            .map(|row| row.version.as_str())
            .collect();
        for entry in &self.entries {
            ensure!(
                applied.contains(entry.migration.as_str())
                    && entry
                        .local_source_sha256
                        .as_deref()
                        .is_none_or(valid_digest)
                    && (!entry.local_links_checked || entry.local_source_sha256.is_some())
                    && match &entry.owner {
                        MigrationOwner::Platform => true,
                        MigrationOwner::Module { slug } =>
                            rustok_manifest::is_valid_module_slug(slug)
                                && (self.inventory_contributors.is_empty()
                                    || self.inventory_contributors.contains(slug)),
                    },
                "invalid applied migration identity projection"
            );
        }
        Ok(())
    }
}

impl IdentityEvidence {
    /// Optional evidence may be unavailable after a disaster. Do not prevent
    /// data capture in that case; report missing comparisons explicitly.
    /// Supplied malformed evidence is never silently discarded.
    pub fn read(
        directory: &Path,
        migration_plan: Option<&Path>,
        journal: &MigrationJournal,
    ) -> Result<Option<Self>> {
        journal.validate()?;
        ensure!(
            fs::symlink_metadata(directory)?.is_dir(),
            "identity evidence directory must be a real directory"
        );
        let registry = optional(&directory.join("module-registry.json"))?
            .map(|bytes| RegistryEvidence::parse(&bytes))
            .transpose()?;
        let migration = optional(&directory.join("migration-source-report.json"))?
            .map(|report| {
                let plan = match migration_plan {
                    Some(path) => read(path)?,
                    None => read(&directory.join("migration-plan.json"))?,
                };
                MigrationSourceEvidence::parse(&plan, &report, journal)
            })
            .transpose()?;
        if registry.is_none() && migration.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            module_registry: registry,
            applied_migrations: migration,
        }))
    }

    pub(crate) fn validate(&self, journal: &MigrationJournal) -> Result<()> {
        ensure!(
            self.module_registry.is_some() || self.applied_migrations.is_some(),
            "empty identity evidence"
        );
        if let Some(registry) = &self.module_registry {
            registry.validate()?;
        }
        if let Some(migrations) = &self.applied_migrations {
            migrations.validate(journal)?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
pub struct IdentityPreview {
    pub missing_source_registry_versions: Vec<String>,
    pub missing_target_registry_versions: Vec<String>,
    pub changed_module_versions: Vec<ModuleVersionChange>,
    pub source_registry_extra_modules: Vec<String>,
    pub target_registry_extra_modules: Vec<String>,
    /// Unexplained absent owners, distinct from contributors explicitly
    /// accounted for by the selected target's schema declaration.
    pub source_migration_owners_without_registry: Vec<String>,
    pub source_schema_only_contributors: Vec<String>,
    pub target_migration_owners_without_registry: Vec<String>,
    pub target_schema_only_contributors: Vec<String>,
    pub migration_owner_changes: Vec<String>,
    pub migration_local_source_changes: Vec<String>,
    pub migrations_without_comparable_source_evidence: Vec<String>,
    pub restore_authorized: bool,
}

#[derive(Debug, Serialize)]
pub struct ModuleVersionChange {
    pub slug: String,
    pub source_version: String,
    pub target_version: String,
}

pub fn preview_identity(
    source_composition: &CompositionPassport,
    target_composition: &CompositionPassport,
    journal: &MigrationJournal,
    source: Option<&IdentityEvidence>,
    target: Option<&IdentityEvidence>,
) -> Result<IdentityPreview> {
    source_composition.validate()?;
    target_composition.validate()?;
    journal.validate()?;
    if let Some(evidence) = source {
        evidence.validate(journal)?;
    }
    if let Some(evidence) = target {
        evidence.validate(journal)?;
    }
    let registry = |evidence: Option<&IdentityEvidence>| -> BTreeMap<String, RegistryModule> {
        evidence
            .and_then(|e| e.module_registry.as_ref())
            .into_iter()
            .flat_map(|r| &r.modules)
            .map(|m| (m.slug.clone(), m.clone()))
            .collect()
    };
    let migrations = |evidence: Option<&IdentityEvidence>| -> BTreeMap<String, MigrationIdentity> {
        evidence
            .and_then(|e| e.applied_migrations.as_ref())
            .into_iter()
            .flat_map(|r| &r.entries)
            .map(|m| (m.migration.clone(), m.clone()))
            .collect()
    };
    let source_registry = registry(source);
    let target_registry = registry(target);
    let source_modules: BTreeSet<&str> = source_composition
        .modules
        .iter()
        .map(|m| m.slug.as_str())
        .collect();
    let target_modules: BTreeSet<&str> = target_composition
        .modules
        .iter()
        .map(|m| m.slug.as_str())
        .collect();
    let source_migrations = migrations(source);
    let target_migrations = migrations(target);
    let target_schema_only_declared: BTreeSet<&str> = target
        .and_then(|e| e.applied_migrations.as_ref())
        .into_iter()
        .flat_map(|e| &e.schema_only_contributors)
        .map(String::as_str)
        .collect();
    let source_unregistered: BTreeSet<_> = source_migrations
        .values()
        .filter_map(|m| match &m.owner {
            MigrationOwner::Module { slug } if !source_registry.contains_key(slug) => {
                Some(slug.as_str())
            }
            _ => None,
        })
        .collect();
    let target_unregistered: BTreeSet<_> = target
        .and_then(|e| e.applied_migrations.as_ref())
        .into_iter()
        .flat_map(|e| &e.inventory_contributors)
        .map(String::as_str)
        .chain(
            target_migrations
                .values()
                .filter_map(|entry| match &entry.owner {
                    MigrationOwner::Module { slug } => Some(slug.as_str()),
                    MigrationOwner::Platform => None,
                }),
        )
        .filter(|slug| !target_registry.contains_key(*slug))
        .collect();
    let mut report = IdentityPreview {
        missing_source_registry_versions: source_modules
            .iter()
            .filter(|slug| !source_registry.contains_key(**slug))
            .map(|s| (*s).to_owned())
            .collect(),
        missing_target_registry_versions: target_modules
            .iter()
            .filter(|slug| !target_registry.contains_key(**slug))
            .map(|s| (*s).to_owned())
            .collect(),
        changed_module_versions: vec![],
        source_registry_extra_modules: source_registry
            .keys()
            .filter(|slug| !source_modules.contains(slug.as_str()))
            .cloned()
            .collect(),
        target_registry_extra_modules: target_registry
            .keys()
            .filter(|slug| !target_modules.contains(slug.as_str()))
            .cloned()
            .collect(),
        source_migration_owners_without_registry: source_unregistered
            .difference(&target_schema_only_declared)
            .map(|s| (*s).to_owned())
            .collect(),
        source_schema_only_contributors: source_unregistered
            .intersection(&target_schema_only_declared)
            .map(|s| (*s).to_owned())
            .collect(),
        target_migration_owners_without_registry: target_unregistered
            .difference(&target_schema_only_declared)
            .map(|s| (*s).to_owned())
            .collect(),
        target_schema_only_contributors: target_schema_only_declared
            .iter()
            .filter(|slug| !target_registry.contains_key(**slug))
            .map(|slug| (*slug).to_owned())
            .collect(),
        migration_owner_changes: vec![],
        migration_local_source_changes: vec![],
        migrations_without_comparable_source_evidence: vec![],
        restore_authorized: false,
    };
    for slug in source_modules.intersection(&target_modules) {
        if let (Some(from), Some(to)) = (source_registry.get(*slug), target_registry.get(*slug)) {
            if from.version != to.version {
                report.changed_module_versions.push(ModuleVersionChange {
                    slug: (*slug).to_owned(),
                    source_version: from.version.clone(),
                    target_version: to.version.clone(),
                });
            }
        }
    }
    for entry in &journal.entries {
        let (Some(from), Some(to)) = (
            source_migrations.get(&entry.version),
            target_migrations.get(&entry.version),
        ) else {
            report
                .migrations_without_comparable_source_evidence
                .push(entry.version.clone());
            continue;
        };
        if from.owner != to.owner {
            report.migration_owner_changes.push(entry.version.clone());
        }
        match (&from.local_source_sha256, &to.local_source_sha256) {
            (Some(a), Some(b)) if a != b => report
                .migration_local_source_changes
                .push(entry.version.clone()),
            (Some(_), Some(_)) if from.local_links_checked && to.local_links_checked => {}
            _ => report
                .migrations_without_comparable_source_evidence
                .push(entry.version.clone()),
        }
    }
    Ok(report)
}

/// Read-only gates for reviewing an exact forward phase of the existing
/// StepRunner. No staged evidence is an authority to execute DDL.
#[derive(Debug, Serialize)]
pub struct ForwardReview {
    pub blockers: Vec<ForwardBlocker>,
    pub candidate_available: bool,
    pub declared_history_current: bool,
    pub execution_authorized: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardBlocker {
    MissingSourceModules,
    MissingTargetInventory,
    MissingAppliedHistory,
    NonPrefixHistory,
    NontransactionalPending,
    InstallationBindingChanged,
    RegistryEvidenceIncomplete,
    MigrationOwnerChanged,
    MigrationSourceChanged,
    MigrationEvidenceIncomplete,
}

pub fn review_forward(
    composition: &crate::RestoreCompositionPreview,
    names: Option<&crate::MigrationNamePreview>,
    identity: &IdentityPreview,
) -> ForwardReview {
    let mut blockers = Vec::new();
    if !composition.membership_complete {
        blockers.push(ForwardBlocker::MissingSourceModules);
    }
    match names {
        None => blockers.push(ForwardBlocker::MissingTargetInventory),
        Some(names) => {
            if !names.journal_membership_complete {
                blockers.push(ForwardBlocker::MissingAppliedHistory);
            } else if names.ordered_applied_prefix.is_none() {
                blockers.push(ForwardBlocker::NonPrefixHistory);
            }
            if !names.installation_bindings_changed.is_empty() {
                blockers.push(ForwardBlocker::InstallationBindingChanged);
            }
            if !names.target_nontransactional_pending.is_empty() {
                blockers.push(ForwardBlocker::NontransactionalPending);
            }
        }
    }
    if !identity.missing_source_registry_versions.is_empty()
        || !identity.missing_target_registry_versions.is_empty()
        || !identity.source_registry_extra_modules.is_empty()
        || !identity.target_registry_extra_modules.is_empty()
        || !identity.source_migration_owners_without_registry.is_empty()
        || !identity.target_migration_owners_without_registry.is_empty()
    {
        blockers.push(ForwardBlocker::RegistryEvidenceIncomplete);
    }
    if !identity.migration_owner_changes.is_empty() {
        blockers.push(ForwardBlocker::MigrationOwnerChanged);
    }
    if !identity.migration_local_source_changes.is_empty() {
        blockers.push(ForwardBlocker::MigrationSourceChanged);
    }
    if !identity
        .migrations_without_comparable_source_evidence
        .is_empty()
    {
        blockers.push(ForwardBlocker::MigrationEvidenceIncomplete);
    }
    ForwardReview {
        candidate_available: blockers.is_empty()
            && names.is_some_and(|n| !n.target_not_applied.is_empty()),
        declared_history_current: blockers.is_empty()
            && names.is_some_and(|n| n.target_not_applied.is_empty()),
        execution_authorized: false,
        blockers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn journal() -> MigrationJournal {
        MigrationJournal::new(vec![crate::AppliedMigration {
            version: "m_fixture".into(),
            applied_at: 1,
        }])
        .unwrap()
    }

    #[test]
    fn rejects_incomplete_or_inconsistent_registry_pages() {
        let snapshot = format!("sha256:{}", "a".repeat(64));
        let pages = json!([{ "snapshot":snapshot, "totalCount":2, "rows":[{"moduleSlug":"blog","version":"0.1.0","kind":"optional"}]}]);
        assert!(RegistryEvidence::parse(&serde_json::to_vec(&pages).unwrap()).is_err());
        let pages = json!([
            {"snapshot":snapshot,"totalCount":2,"rows":[{"moduleSlug":"blog","version":"0.1.0","kind":"optional"}]},
            {"snapshot":format!("sha256:{}", "b".repeat(64)),"totalCount":2,"rows":[{"moduleSlug":"media","version":"0.1.0","kind":"optional"}]}
        ]);
        assert!(RegistryEvidence::parse(&serde_json::to_vec(&pages).unwrap()).is_err());
        let pages = json!([
            {"snapshot":snapshot,"totalCount":2,"rows":[{"moduleSlug":"blog","version":"0.1.0","kind":"optional"}]},
            {"snapshot":snapshot,"totalCount":2,"rows":[{"moduleSlug":"blog","version":"0.1.0","kind":"optional"}]}
        ]);
        assert!(RegistryEvidence::parse(&serde_json::to_vec(&pages).unwrap()).is_err());
    }

    #[test]
    fn binds_report_to_exact_inventory_and_source_metadata() {
        let composition =
            CompositionPassport::parse(b"schema=2\n[modules]\nblog={crate='rustok-blog'}").unwrap();
        let unknown = preview_identity(&composition, &composition, &journal(), None, None).unwrap();
        assert_eq!(unknown.missing_source_registry_versions, ["blog"]);
        assert_eq!(unknown.missing_target_registry_versions, ["blog"]);
        assert_eq!(
            unknown.migrations_without_comparable_source_evidence,
            ["m_fixture"]
        );
        assert!(!unknown.restore_authorized);
        let declaration = json!({"migration":"m_fixture","owner":{"kind":"module","slug":"blog"},"after":[],"safety":null,"use_transaction":null});
        let plan = serde_json::to_vec(
            &json!({"schema_version":1,"migrations":["m_fixture"],"entries":[declaration]}),
        )
        .unwrap();
        let files = vec![BoundSourceFile {
            path: "private/source.rs".into(),
            mode: "100644".into(),
            sha256: "a".repeat(64),
        }];
        let local_digest = digest(&serde_json::to_vec(&files).unwrap());
        let mut report = json!({"schema_version":1,"scope":"local-executable-inventory-source-inputs","inventory_sha256":digest(&plan),
            "entries":[{"declaration":declaration,"source":{"migration":"m_fixture","sha256":local_digest,"files":files,"checked_local_sources":["private/source.rs"]}}]});
        let evidence = MigrationSourceEvidence::parse(
            &plan,
            &serde_json::to_vec(&report).unwrap(),
            &journal(),
        )
        .unwrap();
        assert_eq!(
            evidence.entries[0].owner,
            MigrationOwner::Module {
                slug: "blog".into()
            }
        );
        assert_eq!(
            evidence.entries[0].local_source_sha256.as_deref(),
            Some(local_digest.as_str())
        );
        assert!(
            !serde_json::to_string(&evidence)
                .unwrap()
                .contains("private/source.rs")
        );
        report["entries"][0]["source"]["files"][0]["sha256"] = "b".repeat(64).into();
        assert!(
            MigrationSourceEvidence::parse(
                &plan,
                &serde_json::to_vec(&report).unwrap(),
                &journal()
            )
            .is_err()
        );
        report["entries"][0]["source"] = serde_json::Value::Null;
        let partial = MigrationSourceEvidence::parse(
            &plan,
            &serde_json::to_vec(&report).unwrap(),
            &journal(),
        )
        .unwrap();
        assert!(partial.entries[0].local_source_sha256.is_none());
        report["inventory_sha256"] = "b".repeat(64).into();
        assert!(
            MigrationSourceEvidence::parse(
                &plan,
                &serde_json::to_vec(&report).unwrap(),
                &journal()
            )
            .is_err()
        );
    }
}

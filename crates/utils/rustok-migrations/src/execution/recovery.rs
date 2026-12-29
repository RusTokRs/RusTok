//! Explicit restored-journal execution boundary. This is not a relaxed
//! ordinary migration prefix; it carries the complete captured journal
//! and checks the contributing owner against the actual target inventory.

use super::{ExecutionError, Result, Step};
use crate::{MigrationInventory, MigrationOwner};
use sea_orm_migration::{
    prelude::MigrationName,
    sea_orm::{ConnectionTrait, DatabaseConnection},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
};

pub use rustok_core::migrations::{RESTORED_DATABASE_OBSERVATION_SQL, RestoredDatabaseIdentity};
pub(super) use rustok_core::migrations::{observe_isolated_database, valid_isolated_database};
const MAX_HISTORY: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturedMigration {
    pub version: String,
    pub applied_at: i64,
    #[serde(deserialize_with = "deserialize_owner")]
    pub owner: MigrationOwner,
}

/// Complete observed target registry, including owners without migrations.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredTargetModule {
    pub slug: String,
    pub version: String,
    pub always_on: bool,
}

/// Exact pre-import history candidate; no database identity or execution
/// permit exists yet. The archive owner derives it from verified bytes and
/// reviewed source evidence. It must be checked against the linked inventory.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredHistoryRequest {
    pub archive_sha256: String,
    pub target_manifest_sha256: String,
    pub import_acknowledgement_sha256: String,
    pub target_inventory_sha256: String,
    pub installation_binding: RestoredInstallationBindingReview,
    pub target_modules: Vec<RestoredTargetModule>,
    pub source_schema_only_contributors: Vec<String>,
    pub target_schema_only_contributors: Vec<String>,
    pub captured: Vec<CapturedMigration>,
    pub excluded_modules: Vec<String>,
    pub steps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredHistoryCandidate {
    pub request: RestoredHistoryRequest,
    pub acknowledgement_sha256: String,
    pub execution_authorized: bool,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

impl RestoredHistoryCandidate {
    pub fn new(request: RestoredHistoryRequest) -> Result<Self> {
        if ![
            &request.archive_sha256,
            &request.target_manifest_sha256,
            &request.import_acknowledgement_sha256,
            &request.target_inventory_sha256,
        ]
        .iter()
        .all(|value| valid_digest(value))
            || request.installation_binding.execution_authorized
            || request.installation_binding.transition
                == InstallationBindingTransition::UnsupportedLayoutChange
            || request.captured.is_empty()
            || request.captured.len().saturating_add(request.steps.len()) > MAX_HISTORY
            || request.target_modules.is_empty()
            || request.target_modules.len() > 256
            || request
                .target_modules
                .windows(2)
                .any(|pair| pair[0].slug >= pair[1].slug)
            || request.target_modules.iter().any(|module| {
                !rustok_manifest::is_valid_module_slug(&module.slug)
                    || module.version.is_empty()
                    || module.version.len() > 128
                    || !module.version.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-' | b'_')
                    })
            })
            || !canonical_contributor_slugs(&request.source_schema_only_contributors)
            || !canonical_contributor_slugs(&request.target_schema_only_contributors)
            || request.target_schema_only_contributors.iter().any(|slug| {
                request
                    .target_modules
                    .iter()
                    .any(|module| module.slug == *slug)
            })
            || request
                .source_schema_only_contributors
                .iter()
                .chain(&request.target_schema_only_contributors)
                .any(|slug| request.excluded_modules.contains(slug))
            || request.excluded_modules.len() > 256
            || request
                .excluded_modules
                .windows(2)
                .any(|pair| pair[0] >= pair[1])
            || request.excluded_modules.iter().any(|slug| {
                !rustok_manifest::is_valid_module_slug(slug)
                    || request
                        .target_modules
                        .iter()
                        .any(|module| module.slug == *slug)
            })
        {
            return Err(invalid("invalid pre-import history candidate"));
        }
        let acknowledgement_sha256 = digest(&serde_json::to_vec(&request)?);
        Ok(Self {
            request,
            acknowledgement_sha256,
            execution_authorized: false,
            restore_authorized: false,
            serving_authorized: false,
        })
    }

    pub fn read(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        const LIMIT: u64 = 8 * 1024 * 1024;
        reader.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid("pre-import history candidate too large"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

fn canonical_contributor_slugs(slugs: &[String]) -> bool {
    slugs.len() <= 256
        && slugs.windows(2).all(|pair| pair[0] < pair[1])
        && slugs
            .iter()
            .all(|slug| rustok_manifest::is_valid_module_slug(slug))
}

/// Derive actual schema-only contributors from the inventory's explicit
/// permission and complete registered roster. An unexplained absent owner
/// is never considered a schema-only contributor just because it has DDL.
pub fn resolve_schema_only_contributors(
    contributors: &BTreeSet<String>,
    declared: &[String],
    registered: &BTreeSet<String>,
) -> Result<Vec<String>> {
    if !canonical_contributor_slugs(declared)
        || contributors.len() > 256
        || contributors
            .iter()
            .any(|slug| !rustok_manifest::is_valid_module_slug(slug))
        || declared.iter().any(|slug| !contributors.contains(slug))
    {
        return Err(invalid("invalid schema-only inventory declaration"));
    }
    let absent: Vec<_> = contributors.difference(registered).cloned().collect();
    let unexplained: Vec<_> = absent
        .iter()
        .filter(|slug| !declared.contains(slug))
        .cloned()
        .collect();
    if !unexplained.is_empty() {
        return Err(ExecutionError::UnregisteredTargetContributors(unexplained));
    }
    Ok(absent)
}

/// A linked target's read-only review is not release/source provenance,
/// current operator authorization, a database observation, or a restore permit.
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct RestoredHistoryReview {
    pub acknowledgement_sha256: String,
    pub archive_sha256: String,
    pub target_manifest_sha256: String,
    pub import_acknowledgement_sha256: String,
    pub target_inventory_sha256: String,
    pub installation_binding: RestoredInstallationBindingReview,
    pub target_modules: Vec<RestoredTargetModule>,
    pub source_schema_only_contributors: Vec<String>,
    pub target_schema_only_contributors: Vec<String>,
    pub excluded_modules: Vec<String>,
    pub migration_plan: RestoredMigrationPlan,
    pub execution_authorized: bool,
    pub restore_authorized: bool,
    pub serving_authorized: bool,
}

/// Compare the candidate's exact captured owners, history, prerequisites and
/// pending steps to the actual linked inventory, without a database connection.
pub fn review_restored_history_candidate(
    inventory: &MigrationInventory,
    candidate: &RestoredHistoryCandidate,
    expected_archive_sha256: &str,
    expected_target_manifest_sha256: &str,
    acknowledgement: &str,
) -> Result<RestoredHistoryReview> {
    let canonical = RestoredHistoryCandidate::new(candidate.request.clone())?;
    let request = &candidate.request;
    if candidate.execution_authorized
        || candidate.restore_authorized
        || candidate.serving_authorized
        || canonical.acknowledgement_sha256 != acknowledgement
        || candidate.acknowledgement_sha256 != acknowledgement
        || request.archive_sha256 != expected_archive_sha256
        || request.target_manifest_sha256 != expected_target_manifest_sha256
        || restored_inventory_sha256(inventory)? != request.target_inventory_sha256
    {
        return Err(invalid(
            "pre-import candidate differs from selected archive, target or linked inventory",
        ));
    }
    let contributors: BTreeSet<_> = inventory
        .entries()
        .iter()
        .filter_map(|entry| match &entry.owner {
            MigrationOwner::Module { slug } => Some(slug.clone()),
            MigrationOwner::Platform => None,
        })
        .collect();
    let target_schema_only = resolve_schema_only_contributors(
        &contributors,
        inventory.schema_only_contributors(),
        &request
            .target_modules
            .iter()
            .map(|module| module.slug.clone())
            .collect(),
    )?;
    if target_schema_only != request.target_schema_only_contributors
        || request.source_schema_only_contributors.iter().any(|slug| {
            !inventory.schema_only_contributors().contains(slug)
                || !request.captured.iter().any(|row| matches!(&row.owner, MigrationOwner::Module {slug: owner} if owner == slug))
        })
    {
        return Err(invalid("reviewed schema-only contributors differ from linked inventory or captured history"));
    }
    let binding = assess_restored_installation_binding(
        request.captured.iter().map(|row| row.version.as_str()),
        inventory.migrations().iter().map(String::as_str),
    )?;
    if binding != request.installation_binding {
        return Err(invalid(
            "pre-import installation binding differs from linked inventory or captured history",
        ));
    }
    let migration_plan = match binding.transition {
        InstallationBindingTransition::SameDeclaration => {
            plan_restored_migrations(inventory, &request.captured, &request.excluded_modules)?
        }
        InstallationBindingTransition::StandardScopeChange => {
            review_standard_scope_migrations(
                inventory,
                &request.captured,
                &request.excluded_modules,
            )?
            .migration_plan
        }
        InstallationBindingTransition::UnsupportedLayoutChange => {
            return Err(invalid(
                "installation schema layout conversion is unsupported",
            ));
        }
    };
    if migration_plan.pending != request.steps {
        return Err(invalid(
            "pre-import steps differ from exact linked target plan",
        ));
    }
    Ok(RestoredHistoryReview {
        acknowledgement_sha256: canonical.acknowledgement_sha256,
        archive_sha256: request.archive_sha256.clone(),
        target_manifest_sha256: request.target_manifest_sha256.clone(),
        import_acknowledgement_sha256: request.import_acknowledgement_sha256.clone(),
        target_inventory_sha256: request.target_inventory_sha256.clone(),
        installation_binding: binding,
        target_modules: request.target_modules.clone(),
        source_schema_only_contributors: request.source_schema_only_contributors.clone(),
        target_schema_only_contributors: target_schema_only,
        excluded_modules: request.excluded_modules.clone(),
        migration_plan,
        execution_authorized: false,
        restore_authorized: false,
        serving_authorized: false,
    })
}

/// Untrusted operational restriction. The recovery owner must independently
/// admit the exact target, archive, source code/schema, and optional exclusions.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredExecutionPhase {
    pub isolated_database: String,
    pub database_identity: RestoredDatabaseIdentity,
    pub captured: Vec<CapturedMigration>,
    pub excluded_modules: Vec<String>,
    pub steps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RestoredMigrationPlan {
    pub selected_applied: Vec<String>,
    pub retained_excluded: Vec<CapturedMigration>,
    /// Scope marker preserved as captured history, never marked as an omitted owner.
    pub retained_source_binding: Option<CapturedMigration>,
    /// Fresh-only target marker deliberately not part of data DDL.
    pub deferred_target_binding: Option<String>,
    pub pending: Vec<String>,
}

// Deserialize the existing canonical inventory owner representation at the
// request boundary; the protected inventory exporter remains unchanged.
fn deserialize_owner<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<MigrationOwner, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    enum Input {
        Platform,
        Module { slug: String },
    }
    Ok(
        match <Input as serde::Deserialize>::deserialize(deserializer)? {
            Input::Platform => MigrationOwner::Platform,
            Input::Module { slug } => MigrationOwner::Module { slug },
        },
    )
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredPhaseRequest {
    pub archive_sha256: String,
    pub target_manifest_sha256: String,
    pub import_acknowledgement_sha256: String,
    /// SHA-256 of the exact canonical export-migration-plan JSON, including
    /// its trailing newline. The target CLI re-exports its own inventory.
    pub target_inventory_sha256: String,
    pub phase: RestoredExecutionPhase,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredPhasePreview {
    pub request: RestoredPhaseRequest,
    pub acknowledgement_sha256: String,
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

impl RestoredPhasePreview {
    pub fn new(request: RestoredPhaseRequest) -> Result<Self> {
        if ![
            &request.archive_sha256,
            &request.target_manifest_sha256,
            &request.import_acknowledgement_sha256,
            &request.target_inventory_sha256,
        ]
        .iter()
        .all(|value| valid_digest(value))
            || !valid_isolated_database(&request.phase.isolated_database)
        {
            return Err(invalid("invalid restored phase request identity"));
        }
        request.phase.database_identity.validate()?;
        let acknowledgement_sha256 = digest(&serde_json::to_vec(&request)?);
        Ok(Self {
            request,
            acknowledgement_sha256,
        })
    }

    pub fn validate_acknowledgement(&self, acknowledgement: &str) -> Result<()> {
        let canonical = Self::new(self.request.clone())?;
        if acknowledgement != canonical.acknowledgement_sha256
            || self.acknowledgement_sha256 != canonical.acknowledgement_sha256
        {
            return Err(invalid(
                "restored phase acknowledgement does not match request",
            ));
        }
        Ok(())
    }

    pub fn read(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        const LIMIT: u64 = 8 * 1024 * 1024;
        reader.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid("restored phase request too large"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

/// Exact byte convention of the existing migration export CLI. This compares
/// declarations/order of the linked inventory, not the executable code digest.
pub fn restored_inventory_json(inventory: &MigrationInventory) -> Result<String> {
    Ok(format!("{}\n", serde_json::to_string_pretty(inventory)?))
}

pub fn restored_inventory_sha256(inventory: &MigrationInventory) -> Result<String> {
    Ok(digest(restored_inventory_json(inventory)?.as_bytes()))
}

fn invalid(reason: &'static str) -> ExecutionError {
    ExecutionError::InvalidRestoredHistory(reason)
}

/// Plan all missing steps of the exact compiled target, preserving every
/// original journal row. Added independent migrations may interleave with
/// history, but an already-applied step cannot acquire an unmet prerequisite.
pub fn plan_restored_migrations(
    inventory: &MigrationInventory,
    captured: &[CapturedMigration],
    excluded_modules: &[String],
) -> Result<RestoredMigrationPlan> {
    plan_restored_migrations_inner(inventory, captured, excluded_modules, false)
}

/// Read-only plan for the *different Standard scope* case. This is never
/// accepted by the ordinary restored-phase executor and authorizes no DDL.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RestoredStandardScopeReview {
    pub binding: RestoredInstallationBindingReview,
    pub migration_plan: RestoredMigrationPlan,
    pub execution_authorized: bool,
    pub serving_authorized: bool,
}

pub fn review_standard_scope_migrations(
    inventory: &MigrationInventory,
    captured: &[CapturedMigration],
    excluded_modules: &[String],
) -> Result<RestoredStandardScopeReview> {
    let migration_plan =
        plan_restored_migrations_inner(inventory, captured, excluded_modules, true)?;
    let binding = assess_restored_installation_binding(
        captured.iter().map(|row| row.version.as_str()),
        inventory.migrations().iter().map(String::as_str),
    )?;
    Ok(RestoredStandardScopeReview {
        binding,
        migration_plan,
        execution_authorized: false,
        serving_authorized: false,
    })
}

/// Re-derive the candidate against the actual linked inventory. The ordinary
/// isolated write command rejects changed binding even with this digest.
pub fn review_standard_scope_request(
    inventory: &MigrationInventory,
    preview: &RestoredPhasePreview,
    acknowledgement: &str,
) -> Result<RestoredStandardScopeReview> {
    preview.validate_acknowledgement(acknowledgement)?;
    if restored_inventory_sha256(inventory)? != preview.request.target_inventory_sha256 {
        return Err(invalid(
            "compiled target migration inventory differs from reviewed export",
        ));
    }
    let phase = &preview.request.phase;
    let review =
        review_standard_scope_migrations(inventory, &phase.captured, &phase.excluded_modules)?;
    if review.migration_plan.pending != phase.steps {
        return Err(invalid(
            "restored steps differ from exact Standard scope plan",
        ));
    }
    Ok(review)
}

fn plan_restored_migrations_inner(
    inventory: &MigrationInventory,
    captured: &[CapturedMigration],
    excluded_modules: &[String],
    review_scope_change: bool,
) -> Result<RestoredMigrationPlan> {
    if captured.is_empty()
        || captured.len() > MAX_HISTORY
        || inventory.entries().is_empty()
        || inventory.entries().len() > MAX_HISTORY
        || captured
            .windows(2)
            .any(|rows| rows[0].version >= rows[1].version)
        || captured.iter().any(|row| {
            row.version.is_empty() || row.version.trim() != row.version || row.applied_at < 0
        })
    {
        return Err(invalid("invalid captured journal"));
    }
    let excluded: BTreeSet<&str> = excluded_modules.iter().map(String::as_str).collect();
    if excluded.len() != excluded_modules.len()
        || excluded
            .iter()
            .any(|slug| slug.is_empty() || slug.trim() != *slug)
    {
        return Err(invalid("invalid named owner exclusions"));
    }
    let target = inventory
        .entries()
        .iter()
        .map(|entry| (entry.migration.as_str(), entry))
        .collect::<BTreeMap<_, _>>();
    if target.values().any(|entry| matches!(&entry.owner, MigrationOwner::Module { slug } if excluded.contains(slug.as_str()))) {
        return Err(invalid("excluded owner has a migration in the target inventory"));
    }
    let binding = assess_restored_installation_binding(
        captured.iter().map(|row| row.version.as_str()),
        inventory.migrations().iter().map(String::as_str),
    )?;
    if captured
        .iter()
        .any(|row| installation_binding(&row.version) && row.owner != MigrationOwner::Platform)
        || inventory.entries().iter().any(|entry| {
            installation_binding(&entry.migration) && entry.owner != MigrationOwner::Platform
        })
    {
        return Err(invalid(
            "installation binding must be a platform contributor",
        ));
    }
    match binding.transition {
        InstallationBindingTransition::SameDeclaration if !review_scope_change => {}
        InstallationBindingTransition::SameDeclaration => {
            return Err(invalid(
                "Standard scope review requires a changed Standard binding",
            ));
        }
        InstallationBindingTransition::StandardScopeChange if review_scope_change => {}
        InstallationBindingTransition::StandardScopeChange => {
            return Err(invalid(
                "installation schema/composition binding differs; explicit rebinding is required",
            ));
        }
        InstallationBindingTransition::UnsupportedLayoutChange => {
            return Err(invalid(
                "installation schema layout conversion is unsupported",
            ));
        }
    }
    let mut retained_source_binding = None;
    let mut deferred_target_binding = None;
    if review_scope_change
        && let DeclaredInstallationBinding::StandardScoped { marker } = &binding.target
    {
        let entry = target
            .get(marker.as_str())
            .ok_or_else(|| invalid("target scope marker missing"))?;
        // Omitting a fresh-only marker must not bypass *any* declared
        // prerequisite or hide unsupported transaction semantics.
        if entry.use_transaction != Some(true)
            || !entry.after.is_empty()
            || inventory
                .entries()
                .iter()
                .any(|step| step.after.contains(marker))
        {
            return Err(invalid(
                "target scope marker participates in migration prerequisites or unsupported execution",
            ));
        }
        deferred_target_binding = Some(marker.clone());
    }
    let mut retained_excluded = Vec::new();
    let mut selected = BTreeSet::new();
    for row in captured {
        match target.get(row.version.as_str()) {
            Some(entry) if entry.owner == row.owner => {
                selected.insert(row.version.as_str());
            }
            Some(_) => return Err(invalid("applied migration contributor changed")),
            None if installation_binding(&row.version) && review_scope_change => {
                retained_source_binding = Some(row.clone());
            }
            None if installation_binding(&row.version) => {
                return Err(invalid(
                    "installation schema/composition binding differs; explicit rebinding is required",
                ));
            }
            None => match &row.owner {
                MigrationOwner::Module { slug } if excluded.contains(slug.as_str()) => {
                    retained_excluded.push(row.clone())
                }
                _ => return Err(invalid("unaccounted applied migration outside target")),
            },
        }
    }

    let mut selected_applied = Vec::new();
    let mut pending = Vec::new();
    for entry in inventory.entries() {
        if deferred_target_binding.as_deref() == Some(entry.migration.as_str()) {
            continue;
        }
        if selected.contains(entry.migration.as_str()) {
            if entry
                .after
                .iter()
                .any(|dependency| !selected.contains(dependency.as_str()))
            {
                return Err(invalid(
                    "applied migration has an unapplied target prerequisite",
                ));
            }
            selected_applied.push(entry.migration.clone());
        } else {
            if installation_binding(&entry.migration) {
                return Err(invalid(
                    "installation schema/composition binding differs; explicit rebinding is required",
                ));
            }
            if entry.use_transaction == Some(false) {
                return Err(ExecutionError::UnsupportedRecovery(entry.migration.clone()));
            }
            pending.push(entry.migration.clone());
        }
    }
    if captured.len().saturating_add(pending.len()) > MAX_HISTORY {
        return Err(invalid("terminal journal exceeds observation bounds"));
    }
    Ok(RestoredMigrationPlan {
        selected_applied,
        retained_excluded,
        retained_source_binding,
        deferred_target_binding,
        pending,
    })
}

const STANDARD_SCOPE_PREFIX: &str = "m20250101_000000_bind_standard_scope_";
const IGGY_BINDING: &str = "m20250101_000000_bind_iggy_installation_schema";

/// A declaration observed in the source journal or target inventory. Absence
/// of a marker is the historical unmarked Standard *candidate*, not proof
/// of schema compatibility or of the actual backend.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeclaredInstallationBinding {
    Unmarked,
    StandardScoped { marker: String },
    Iggy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationBindingTransition {
    SameDeclaration,
    StandardScopeChange,
    UnsupportedLayoutChange,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredInstallationBindingReview {
    pub source: DeclaredInstallationBinding,
    pub target: DeclaredInstallationBinding,
    pub transition: InstallationBindingTransition,
    /// This review never authorizes isolated migration or serving.
    pub execution_authorized: bool,
}

/// Compare complete binding declarations, not just their symmetric
/// difference. Reject ambiguous and malformed reserved names even when
/// identical in source and target. No ordinary journal admission is changed.
pub fn assess_restored_installation_binding<'a>(
    source: impl IntoIterator<Item = &'a str>,
    target: impl IntoIterator<Item = &'a str>,
) -> Result<RestoredInstallationBindingReview> {
    let source = declared_binding(source)?;
    let target = declared_binding(target)?;
    let transition = if source == target {
        InstallationBindingTransition::SameDeclaration
    } else if matches!(source, DeclaredInstallationBinding::Iggy)
        || matches!(target, DeclaredInstallationBinding::Iggy)
    {
        InstallationBindingTransition::UnsupportedLayoutChange
    } else {
        InstallationBindingTransition::StandardScopeChange
    };
    Ok(RestoredInstallationBindingReview {
        source,
        target,
        transition,
        execution_authorized: false,
    })
}

fn declared_binding<'a>(
    versions: impl IntoIterator<Item = &'a str>,
) -> Result<DeclaredInstallationBinding> {
    let mut binding = DeclaredInstallationBinding::Unmarked;
    for name in versions {
        let candidate = if name == IGGY_BINDING {
            DeclaredInstallationBinding::Iggy
        } else if let Some(suffix) = name.strip_prefix(STANDARD_SCOPE_PREFIX) {
            if !valid_digest(suffix) {
                return Err(invalid("malformed Standard composition binding"));
            }
            DeclaredInstallationBinding::StandardScoped {
                marker: name.to_owned(),
            }
        } else if name.starts_with("m20250101_000000_bind_") {
            return Err(invalid("unknown reserved installation binding"));
        } else {
            continue;
        };
        if binding != DeclaredInstallationBinding::Unmarked {
            return Err(invalid("multiple or conflicting installation bindings"));
        }
        binding = candidate;
    }
    Ok(binding)
}

/// Recognized historical installation binding identities, not ordinary data
/// migrations. Rebinding is a separate owner operation; never fake either row.
pub fn installation_binding(name: &str) -> bool {
    name == IGGY_BINDING
        || name
            .strip_prefix(STANDARD_SCOPE_PREFIX)
            .is_some_and(valid_digest)
}

/// Structural defense in depth, not proof of network isolation, trust or
/// serving admission. Recheck on the exact locked PostgreSQL connection.
pub(super) async fn check_database(
    database: &impl ConnectionTrait,
    expected: &str,
    identity: &RestoredDatabaseIdentity,
) -> Result<()> {
    identity.validate()?;
    let (name, observed) = observe_isolated_database(database).await?;
    if name != expected || &observed != identity {
        return Err(invalid(
            "target must match the reviewed PostgreSQL cluster and database OID and be the named isolated non-public database owned by the non-superuser operator",
        ));
    }
    Ok(())
}

/// Compare the whole observed journal against the exact captured rows and
/// the committed prefix of the *pending* target steps. Never install or
/// rewrite a journal to make the comparison pass.
pub(super) async fn observed_progress(
    database: &DatabaseConnection,
    captured: &[CapturedMigration],
    pending: &[Step],
) -> Result<usize> {
    let rows = rustok_core::migrations::observe_postgres_migration_journal(database).await?;
    validate_observed_progress(&rows, captured, pending)
}

pub(super) fn validate_observed_progress(
    rows: &[(String, i64)],
    captured: &[CapturedMigration],
    pending: &[Step],
) -> Result<usize> {
    let actual: BTreeMap<_, _> = rows
        .iter()
        .map(|(name, timestamp)| (name.as_str(), *timestamp))
        .collect();
    if actual.len() != rows.len()
        || actual.len() < captured.len()
        || captured
            .iter()
            .any(|row| actual.get(row.version.as_str()) != Some(&row.applied_at))
    {
        return Err(invalid("captured migration row or timestamp changed"));
    }
    let completed = actual.len() - captured.len();
    if completed > pending.len()
        || !pending[..completed]
            .iter()
            .all(|step| actual.contains_key(step.name()))
    {
        return Err(invalid(
            "restored journal contains an unknown or out-of-phase row",
        ));
    }
    Ok(completed)
}

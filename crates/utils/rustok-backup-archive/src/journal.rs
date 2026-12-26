//! Read-only PostgreSQL migration journal evidence for an offline archive.
//! The SeaORM journal is authoritative for recorded application history;
//! names/timestamps alone do not establish owner identity or source digests.

use crate::{pack::open_regular, valid_label};
use anyhow::{Context, Result, ensure};
use rustok_migrations::execution::{
    RestoredInstallationBindingReview, assess_restored_installation_binding,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::Read,
    path::Path,
    process::{Command, Stdio},
};

// Match the bounded installed-journal observation in rustok_core::migrations.
// The libpq adapter keeps psql/pg_dump on the same connection settings.
const MAX_ROWS: usize = 4096;
const MAX_VERSION_BYTES: usize = 1024;
const MAX_JOURNAL_BYTES: u64 = 8 * 1024 * 1024;

const OBSERVE_SQL: &str = r#"
SELECT COALESCE(json_agg(json_build_object(
    'version', CASE WHEN octet_length(version) <= 1024 THEN version ELSE NULL END,
    'applied_at', applied_at
) ORDER BY version COLLATE "C"), '[]'::json)
FROM (
    SELECT version, applied_at
    FROM public.seaql_migrations
    ORDER BY version COLLATE "C"
    LIMIT 4097
) AS installed_journal
"#;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppliedMigration {
    pub version: String,
    pub applied_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationJournal {
    pub entries: Vec<AppliedMigration>,
    /// Digest of the exact ordered rows, not a digest of migration code.
    pub entries_sha256: String,
}

impl MigrationJournal {
    pub fn new(entries: Vec<AppliedMigration>) -> Result<Self> {
        let journal = Self {
            entries_sha256: hex::encode(Sha256::digest(serde_json::to_vec(&entries)?)),
            entries,
        };
        journal.validate()?;
        Ok(journal)
    }

    pub fn read(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        open_regular(path)?
            .take(MAX_JOURNAL_BYTES + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= MAX_JOURNAL_BYTES,
            "migration journal evidence too large"
        );
        let journal: Self =
            serde_json::from_slice(&bytes).context("parse staged migration journal")?;
        journal.validate()?;
        Ok(journal)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.entries.is_empty() && self.entries.len() <= MAX_ROWS,
            "migration journal is empty or exceeds observation bounds"
        );
        ensure!(
            self.entries.iter().all(|entry| {
                valid_label(&entry.version, MAX_VERSION_BYTES)
                    && entry.version.trim() == entry.version
                    && entry.applied_at >= 0
            }),
            "invalid migration journal entry"
        );
        ensure!(
            self.entries
                .windows(2)
                .all(|rows| rows[0].version < rows[1].version),
            "noncanonical or duplicate migration journal identity"
        );
        ensure!(
            self.entries_sha256 == hex::encode(Sha256::digest(serde_json::to_vec(&self.entries)?)),
            "migration journal digest mismatch"
        );
        Ok(())
    }
}

/// Membership comparison against the migration owner's exported executable
/// inventory. This intentionally does not implement a migration planner,
/// verify code digests, assert source ownership or authorize DDL.
#[derive(Debug, Serialize)]
pub struct MigrationNamePreview {
    pub target_inventory_sha256: String,
    pub applied_missing_from_target: Vec<String>,
    pub target_not_applied: Vec<String>,
    pub journal_membership_complete: bool,
    /// Ordered prerequisite prefix of the target inventory, when the
    /// complete applied history actually matches one. Membership alone is insufficient.
    pub ordered_applied_prefix: Option<Vec<String>>,
    pub target_nontransactional_pending: Vec<String>,
    pub installation_bindings_changed: Vec<String>,
    pub installation_binding_review: RestoredInstallationBindingReview,
    pub migration_authorized: bool,
}

#[derive(Deserialize)]
struct ExportedInventory {
    schema_version: u32,
    migrations: Vec<String>,
    entries: Vec<ExportedEntry>,
}

#[derive(Deserialize)]
struct ExportedEntry {
    migration: String,
    use_transaction: Option<bool>,
}

pub fn preview_migration_names(
    journal: &MigrationJournal,
    path: &Path,
) -> Result<MigrationNamePreview> {
    let mut bytes = Vec::new();
    open_regular(path)?
        .take(MAX_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)?;
    preview_inventory(journal, &bytes)
}

fn preview_inventory(journal: &MigrationJournal, bytes: &[u8]) -> Result<MigrationNamePreview> {
    journal.validate()?;
    ensure!(
        bytes.len() as u64 <= MAX_JOURNAL_BYTES,
        "target migration inventory too large"
    );
    let inventory: ExportedInventory =
        serde_json::from_slice(bytes).context("parse migration owner inventory")?;
    ensure!(
        inventory.schema_version == 1,
        "unsupported migration inventory schema"
    );
    ensure!(
        !inventory.migrations.is_empty()
            && inventory.migrations.len() <= MAX_ROWS
            && inventory.entries.len() == inventory.migrations.len(),
        "invalid migration inventory size"
    );
    let mut selected = BTreeSet::new();
    for (name, entry) in inventory.migrations.iter().zip(&inventory.entries) {
        ensure!(
            valid_label(name, MAX_VERSION_BYTES) && name.trim() == name && entry.migration == *name,
            "invalid migration inventory identity or projection"
        );
        ensure!(
            selected.insert(name.as_str()),
            "duplicate target migration identity"
        );
    }
    let applied = journal
        .entries
        .iter()
        .map(|row| row.version.as_str())
        .collect::<BTreeSet<_>>();
    let installation_binding_review = assess_restored_installation_binding(
        applied.iter().copied(),
        inventory.migrations.iter().map(String::as_str),
    )?;
    let applied_missing_from_target: Vec<String> = applied
        .difference(&selected)
        .map(|name| (*name).to_owned())
        .collect();
    let target_not_applied: Vec<String> = inventory
        .migrations
        .iter()
        .filter(|name| !applied.contains(name.as_str()))
        .cloned()
        .collect();
    let ordered_applied_prefix = inventory
        .migrations
        .get(..applied.len())
        .filter(|prefix| prefix.iter().all(|name| applied.contains(name.as_str())))
        .map(|prefix| prefix.to_vec());
    let target_nontransactional_pending = inventory
        .entries
        .iter()
        .filter(|entry| {
            entry.use_transaction == Some(false) && !applied.contains(entry.migration.as_str())
        })
        .map(|entry| entry.migration.clone())
        .collect();
    let installation_bindings_changed = applied_missing_from_target
        .iter()
        .chain(&target_not_applied)
        .filter(|name| rustok_migrations::execution::installation_binding(name))
        .cloned()
        .collect();
    Ok(MigrationNamePreview {
        installation_bindings_changed,
        installation_binding_review,
        ordered_applied_prefix,
        target_nontransactional_pending,
        target_inventory_sha256: hex::encode(Sha256::digest(bytes)),
        journal_membership_complete: applied_missing_from_target.is_empty(),
        applied_missing_from_target,
        target_not_applied,
        migration_authorized: false,
    })
}

/// Observe source with the same libpq defaults as capture. This is read only:
/// a missing/empty seaql_migrations journal is not a valid recovery point.
pub fn observe_source_journal() -> Result<MigrationJournal> {
    ensure!(
        std::env::var_os("PGDATABASE").is_some_and(|value| !value.is_empty()),
        "set PGDATABASE explicitly for migration journal observation"
    );
    observe(Command::new("psql"))
}

pub(crate) fn observe(mut psql: Command) -> Result<MigrationJournal> {
    let output = psql
        .args([
            "-XAtq",
            "--no-password",
            "--set=ON_ERROR_STOP=1",
            "--command",
            OBSERVE_SQL,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .context("observe PostgreSQL migration journal with psql")?;
    ensure!(
        output.status.success(),
        "migration journal observation failed: {}",
        output.status
    );
    ensure!(
        output.stdout.len() as u64 <= MAX_JOURNAL_BYTES,
        "migration journal observation too large"
    );
    let entries = serde_json::from_slice(&output.stdout)
        .context("decode PostgreSQL migration journal rows")?;
    MigrationJournal::new(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(version: &str, applied_at: i64) -> AppliedMigration {
        AppliedMigration {
            version: version.to_owned(),
            applied_at,
        }
    }

    #[test]
    fn historical_journal_previews_newer_declared_inventory_without_ddl_authority() {
        let journal = MigrationJournal::new(vec![entry("m_a", 1), entry("m_b", 2)]).unwrap();
        let newer = preview_inventory(&journal, br#"{"schema_version":1,"migrations":["m_a","m_b","m_c","m_extra"],"entries":[{"migration":"m_a"},{"migration":"m_b"},{"migration":"m_c"},{"migration":"m_extra"}]}"#).unwrap();
        assert_eq!(newer.target_not_applied, ["m_c", "m_extra"]);
        assert!(newer.journal_membership_complete && !newer.migration_authorized);
        assert_eq!(
            newer.ordered_applied_prefix.as_deref(),
            Some(&["m_a".to_owned(), "m_b".to_owned()][..])
        );
        let interleaved = preview_inventory(&journal, br#"{"schema_version":1,"migrations":["m_a","m_extra","m_b"],"entries":[{"migration":"m_a"},{"migration":"m_extra","use_transaction":false},{"migration":"m_b"}]}"#).unwrap();
        assert!(interleaved.journal_membership_complete);
        assert!(interleaved.ordered_applied_prefix.is_none());
        assert_eq!(interleaved.target_nontransactional_pending, ["m_extra"]);
        let missing = preview_inventory(&journal, br#"{"schema_version":1,"migrations":["m_b","m_c"],"entries":[{"migration":"m_b"},{"migration":"m_c"}]}"#).unwrap();
        assert_eq!(missing.applied_missing_from_target, ["m_a"]);
        assert!(!missing.journal_membership_complete && !missing.migration_authorized);
        assert!(preview_inventory(&journal, br#"{"schema_version":1,"migrations":["m_a","m_a"],"entries":[{"migration":"m_a"},{"migration":"m_a"}]}"#).is_err());
        assert!(
            preview_inventory(
                &journal,
                br#"{"schema_version":1,"migrations":["m_a"],"entries":[{"migration":"m_b"}]}"#
            )
            .is_err()
        );
    }

    #[test]
    fn distinguishes_scope_change_layout_change_and_ambiguous_bindings() {
        use rustok_migrations::execution::{
            DeclaredInstallationBinding, InstallationBindingTransition,
        };
        let a = format!("m20250101_000000_bind_standard_scope_{}", "a".repeat(64));
        let b = format!("m20250101_000000_bind_standard_scope_{}", "b".repeat(64));
        let iggy = "m20250101_000000_bind_iggy_installation_schema";
        let malformed = "m20250101_000000_bind_standard_scope_unknown";
        let observe = |names: &[&str]| {
            let mut rows = names.iter().map(|name| entry(name, 1)).collect::<Vec<_>>();
            rows.sort_by(|a, b| a.version.cmp(&b.version));
            MigrationJournal::new(rows).unwrap()
        };
        let export = |names: &[&str]| {
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 1, "migrations": names,
                "entries": names.iter().map(|name| serde_json::json!({"migration": name})).collect::<Vec<_>>()
            })).unwrap()
        };
        let same = preview_inventory(&observe(&[&a, "m_data"]), &export(&[&a, "m_data"])).unwrap();
        assert_eq!(
            same.installation_binding_review.transition,
            InstallationBindingTransition::SameDeclaration
        );
        assert!(same.installation_bindings_changed.is_empty());
        assert!(!same.installation_binding_review.execution_authorized);
        for (source, target) in [
            (vec![a.as_str(), "m_data"], vec![b.as_str(), "m_data"]),
            (vec!["m_data"], vec![b.as_str(), "m_data"]),
            (vec![a.as_str(), "m_data"], vec!["m_data"]),
        ] {
            let review = preview_inventory(&observe(&source), &export(&target)).unwrap();
            assert_eq!(
                review.installation_binding_review.transition,
                InstallationBindingTransition::StandardScopeChange
            );
            assert!(!review.installation_bindings_changed.is_empty());
            assert!(!review.migration_authorized);
        }
        let cross =
            preview_inventory(&observe(&[&a, "m_data"]), &export(&[iggy, "m_data"])).unwrap();
        assert_eq!(
            cross.installation_binding_review.target,
            DeclaredInstallationBinding::Iggy
        );
        assert_eq!(
            cross.installation_binding_review.transition,
            InstallationBindingTransition::UnsupportedLayoutChange
        );
        let same_iggy =
            preview_inventory(&observe(&[iggy, "m_data"]), &export(&[iggy, "m_data"])).unwrap();
        assert_eq!(
            same_iggy.installation_binding_review.transition,
            InstallationBindingTransition::SameDeclaration
        );
        let unmarked = preview_inventory(&observe(&["m_data"]), &export(&["m_data"])).unwrap();
        assert_eq!(
            unmarked.installation_binding_review.source,
            DeclaredInstallationBinding::Unmarked
        );
        for invalid in [
            vec![malformed, "m_data"],
            vec![a.as_str(), b.as_str(), "m_data"],
            vec![a.as_str(), iggy, "m_data"],
            vec!["m20250101_000000_bind_unknown", "m_data"],
        ] {
            assert!(preview_inventory(&observe(&invalid), &export(&invalid)).is_err());
            assert!(preview_inventory(&observe(&["m_data"]), &export(&invalid)).is_err());
        }
    }

    #[test]
    fn rejects_empty_duplicate_unsorted_and_changed_journal() {
        assert!(MigrationJournal::new(vec![]).is_err());
        assert!(MigrationJournal::new(vec![entry("m_a", 1), entry("m_a", 2)]).is_err());
        assert!(MigrationJournal::new(vec![entry("m_b", 1), entry("m_a", 2)]).is_err());
        assert!(MigrationJournal::new(vec![entry("m_a", -1)]).is_err());
        let mut journal = MigrationJournal::new(vec![entry("m_a", 1), entry("m_b", 2)]).unwrap();
        journal.validate().unwrap();
        journal.entries[0].applied_at = 9;
        assert!(journal.validate().is_err());
    }
}

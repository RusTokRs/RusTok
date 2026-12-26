//! Explicit restored-journal execution boundary. This is not a relaxed
//! ordinary migration prefix; it carries the complete captured journal
//! and checks the contributing owner against the actual target inventory.

use super::{ExecutionError, Result, Step};
use crate::{MigrationInventory, MigrationOwner};
use sea_orm_migration::{
    prelude::MigrationName,
    sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement},
};
use std::collections::{BTreeMap, BTreeSet};

const MAX_HISTORY: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct CapturedMigration {
    pub version: String,
    pub applied_at: i64,
    pub owner: MigrationOwner,
}

/// Untrusted operational restriction. The recovery owner must independently
/// admit the exact target, archive, source code/schema, and optional exclusions.
#[derive(Clone, Debug)]
pub struct RestoredExecutionPhase {
    pub isolated_database: String,
    pub captured: Vec<CapturedMigration>,
    pub excluded_modules: Vec<String>,
    pub steps: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RestoredMigrationPlan {
    pub selected_applied: Vec<String>,
    pub retained_excluded: Vec<CapturedMigration>,
    pub pending: Vec<String>,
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
    let mut retained_excluded = Vec::new();
    let mut selected = BTreeSet::new();
    for row in captured {
        match target.get(row.version.as_str()) {
            Some(entry) if entry.owner == row.owner => {
                selected.insert(row.version.as_str());
            }
            Some(_) => return Err(invalid("applied migration contributor changed")),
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
        pending,
    })
}

pub(super) fn valid_isolated_database(database: &str) -> bool {
    database.len() <= 63
        && database
            .strip_prefix("rustok_restore_")
            .is_some_and(|suffix| !suffix.is_empty())
        && database
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// Structural defense in depth, not proof of network isolation, trust or
/// serving admission. Recheck on the exact locked PostgreSQL connection.
pub(super) async fn check_database(database: &DatabaseConnection, expected: &str) -> Result<()> {
    let row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            r#"SELECT d.datname::text AS database,
            (SELECT NOT rolsuper FROM pg_roles WHERE rolname=session_user) AS non_superuser,
            d.datdba = (SELECT oid FROM pg_roles WHERE rolname=session_user) AS owned,
            NOT EXISTS (
                SELECT 1 FROM aclexplode(COALESCE(d.datacl, acldefault('d', d.datdba))) AS acl
                WHERE acl.grantee=0 AND acl.privilege_type='CONNECT'
            ) AS public_denied
            FROM pg_database d WHERE d.datname=current_database()"#,
        ))
        .await?
        .ok_or_else(|| invalid("isolated target observation unavailable"))?;
    if row.try_get::<String>("", "database")? != expected
        || !row.try_get::<bool>("", "non_superuser")?
        || !row.try_get::<bool>("", "owned")?
        || !row.try_get::<bool>("", "public_denied")?
    {
        return Err(invalid(
            "target must be the named isolated non-public database owned by the non-superuser operator",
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

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use sea_orm_migration::MigrationTrait;

/// Read the exact installed PostgreSQL journal in bytewise version order,
/// including applied timestamps. This is an observation, not an inventory or
/// schema compatibility decision. It neither creates nor writes the journal.
pub async fn observe_postgres_migration_journal(
    connection: &impl ConnectionTrait,
) -> Result<Vec<(String, i64)>, sea_orm::DbErr> {
    const MAX_JOURNAL_ROWS: usize = 4096;
    if connection.get_database_backend() != DbBackend::Postgres {
        return Err(sea_orm::DbErr::Migration(
            "migration journal observation requires PostgreSQL".into(),
        ));
    }
    let rows = connection.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT CASE WHEN octet_length(version) <= 1024 THEN version ELSE NULL END AS version, applied_at FROM public.seaql_migrations ORDER BY version COLLATE \"C\" LIMIT $1",
        [((MAX_JOURNAL_ROWS as i64) + 1).into()],
    )).await?;
    if rows.is_empty() || rows.len() > MAX_JOURNAL_ROWS {
        return Err(sea_orm::DbErr::Migration(
            "migration journal is empty or exceeds observation bounds".into(),
        ));
    }
    rows.into_iter()
        .map(|row| Ok((row.try_get("", "version")?, row.try_get("", "applied_at")?)))
        .collect()
}

/// Portable recovery observation of one physical PostgreSQL database
/// incarnation. The name is separately bound by the phase. This is not a
/// network endpoint, credential or proof of current operator authorization.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredDatabaseIdentity {
    pub system_identifier: String,
    pub database_oid: u32,
}

impl RestoredDatabaseIdentity {
    pub fn validate(&self) -> Result<(), sea_orm::DbErr> {
        if self.database_oid == 0
            || self
                .system_identifier
                .parse::<u64>()
                .ok()
                .filter(|id| *id != 0)
                .map(|id| id.to_string())
                .as_deref()
                != Some(self.system_identifier.as_str())
        {
            return Err(sea_orm::DbErr::Migration(
                "invalid restored PostgreSQL identity".into(),
            ));
        }
        Ok(())
    }
}

pub fn valid_isolated_database(database: &str) -> bool {
    database.len() <= 63
        && database
            .strip_prefix("rustok_restore_")
            .is_some_and(|suffix| !suffix.is_empty())
        && database
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The common catalog observation used by the libpq importer and the exact
/// locked SeaORM migration session. The latter validates the same identity
/// and isolation facts before and after each step.
pub const RESTORED_DATABASE_OBSERVATION_SQL: &str = r#"
SELECT d.datname::text AS database,
       c.system_identifier::text AS system_identifier,
       d.oid::bigint AS database_oid,
       (SELECT NOT rolsuper FROM pg_catalog.pg_roles WHERE rolname=session_user) AS non_superuser,
       d.datdba = (SELECT oid FROM pg_catalog.pg_roles WHERE rolname=session_user) AS owned,
       NOT EXISTS (
           SELECT 1 FROM pg_catalog.aclexplode(COALESCE(d.datacl, pg_catalog.acldefault('d', d.datdba))) AS acl
           WHERE acl.grantee=0 AND acl.privilege_type='CONNECT'
       ) AS public_denied
FROM pg_catalog.pg_control_system() c
JOIN pg_catalog.pg_database d ON d.datname=pg_catalog.current_database()
WHERE NOT pg_catalog.pg_is_in_recovery()
"#;

pub async fn observe_isolated_database(
    database: &impl ConnectionTrait,
) -> Result<(String, RestoredDatabaseIdentity), sea_orm::DbErr> {
    if database.get_database_backend() != DbBackend::Postgres {
        return Err(sea_orm::DbErr::Migration(
            "restore observation requires PostgreSQL".into(),
        ));
    }
    let row = database
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            RESTORED_DATABASE_OBSERVATION_SQL,
        ))
        .await?
        .ok_or_else(|| {
            sea_orm::DbErr::Migration("isolated target observation unavailable".into())
        })?;
    let observed = RestoredDatabaseIdentity {
        system_identifier: row.try_get("", "system_identifier")?,
        database_oid: u32::try_from(row.try_get::<i64>("", "database_oid")?).map_err(|_| {
            sea_orm::DbErr::Migration("invalid observed PostgreSQL database OID".into())
        })?,
    };
    let name: String = row.try_get("", "database")?;
    observed.validate()?;
    if !valid_isolated_database(&name)
        || !row.try_get::<bool>("", "non_superuser")?
        || !row.try_get::<bool>("", "owned")?
        || !row.try_get::<bool>("", "public_denied")?
    {
        return Err(sea_orm::DbErr::Migration("target must be a named isolated non-public database owned by the non-superuser operator".into()));
    }
    Ok((name, observed))
}

/// The same writer key used by the installer and the stepwise migrator.
pub const MIGRATION_LOCK_KEY: &str = "pg_catalog.hashtext('rustok-migrate'), 1";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredDatabaseObservation {
    pub database: String,
    pub database_identity: RestoredDatabaseIdentity,
    pub terminal_journal_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredJournalRow {
    pub version: String,
    pub applied_at: i64,
}

/// The same ordered field serialization used in backup archives and
/// terminal migration receipts, not a digest of migration source code.
pub fn restored_journal_sha256(rows: &[RestoredJournalRow]) -> Result<String, serde_json::Error> {
    let bytes = serde_json::to_vec(rows)?;
    Ok(hex::encode(rustok_api::digest::sha256_digest(&[&bytes])))
}

/// Obtain a transaction-scoped migration fence and exact physical/journal
/// evidence from the same owner read-only snapshot. Caller independently
/// drains all writers before opening the transaction; this is not admission.
pub async fn observe_restored_database(
    tx: &sea_orm::DatabaseTransaction,
) -> Result<RestoredDatabaseObservation, sea_orm::DbErr> {
    if tx.get_database_backend() != DbBackend::Postgres {
        return Err(sea_orm::DbErr::Migration(
            "restore observation requires PostgreSQL".into(),
        ));
    }
    let lock = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT pg_catalog.pg_try_advisory_xact_lock({MIGRATION_LOCK_KEY}) AS acquired"
            ),
        ))
        .await?
        .ok_or_else(|| sea_orm::DbErr::Migration("missing migration fence result".into()))?;
    if !lock.try_get::<bool>("", "acquired")? {
        return Err(sea_orm::DbErr::Migration(
            "another migration writer holds the database lock".into(),
        ));
    }
    let (database, database_identity) = observe_isolated_database(tx).await?;
    let rows = observe_postgres_migration_journal(tx)
        .await?
        .into_iter()
        .map(|(version, applied_at)| RestoredJournalRow {
            version,
            applied_at,
        })
        .collect::<Vec<_>>();
    if rows
        .iter()
        .any(|row| row.version.is_empty() || row.version.len() > 1024 || row.applied_at < 0)
        || rows
            .windows(2)
            .any(|pair| pair[0].version >= pair[1].version)
    {
        return Err(sea_orm::DbErr::Migration(
            "invalid restored journal observation".into(),
        ));
    }
    let terminal_journal_sha256 = restored_journal_sha256(&rows)
        .map_err(|_| sea_orm::DbErr::Migration("unable to hash restored journal".into()))?;
    Ok(RestoredDatabaseObservation {
        database,
        database_identity,
        terminal_journal_sha256,
    })
}

/// Transport-neutral diagnostic emitted by each actual owner only after
/// its own observation. None of these unsigned fields grants authority.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoredOwnerReferenceObservation {
    pub owner: String,
    pub tenant_id: uuid::Uuid,
    pub database: RestoredDatabaseObservation,
    pub root_device: u64,
    pub root_inode: u64,
    pub verified: bool,
}

/// Exact Local Storage observation produced by the archive verifier. Physical
/// placement is host-local, not an authenticated shared mount identity.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalStorageVerification {
    pub archive_sha256: String,
    pub root_device: u64,
    pub root_inode: u64,
    pub object_count: usize,
    pub object_bytes: u64,
    pub archive_objects_match: bool,
    pub owner_references_verified: bool,
    pub serving_authorized: bool,
}

/// Migration facts shared by schema tooling and release preflight.
///
/// This assessment is not deployment authorization. Its producer must retain
/// the exact plan identity and the scope and limits of its supporting evidence.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "mode", content = "details", deny_unknown_fields)]
pub enum MigrationSafetyAssessment {
    AdditiveSafe,
    MaintenanceRequired {
        reasons: Vec<String>,
        locks_table: bool,
        is_destructive: bool,
    },
    Unknown {
        reasons: Vec<String>,
    },
}

impl MigrationSafetyAssessment {
    pub fn is_additive_safe(&self) -> bool {
        matches!(self, Self::AdditiveSafe)
    }

    /// Diagnostics are a projection; their absence never implies safety.
    pub fn denial_reasons(&self) -> Vec<String> {
        let (reasons, fallback) = match self {
            Self::AdditiveSafe => return Vec::new(),
            Self::MaintenanceRequired { reasons, .. } => {
                (reasons, "Migration requires maintenance")
            }
            Self::Unknown { reasons } => (reasons, "Migration safety evidence is incomplete"),
        };
        let reasons: Vec<_> = reasons
            .iter()
            .map(|reason| reason.trim())
            .filter(|reason| !reason.is_empty())
            .map(str::to_owned)
            .collect();
        if reasons.is_empty() {
            vec![fallback.to_owned()]
        } else {
            reasons
        }
    }
}

pub struct ModuleMigration {
    pub module_slug: &'static str,
    pub migrations: Vec<Box<dyn MigrationTrait>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationDependencyDescriptor {
    pub migration: &'static str,
    pub after: Vec<&'static str>,
}

impl MigrationDependencyDescriptor {
    pub fn new(migration: &'static str, after: Vec<&'static str>) -> Self {
        Self { migration, after }
    }
}

/// Safety classification of a native migration determining its live execution constraints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MigrationSafetyClass {
    /// Declares additive schema shape. This declaration alone proves neither
    /// lock duration, transaction behavior nor live N/N+1 compatibility;
    /// execution evidence is assessed separately before release admission.
    AdditiveOnly,
    /// Multi-phase migration (expand, backfill, contract).
    ExpandContract,
    /// Requires table/schema lock or data alteration incompatible with version N.
    /// Can only run during a quiesced maintenance window.
    MaintenanceOnly,
    /// Irreversible destructive change that cannot be rolled back without data loss.
    Irreversible,
}

/// Phase constraint for migration execution within a deployment rollout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MigrationPhaseConstraint {
    /// Must execute before candidate N+1 receives live traffic.
    PreActivation,
    /// Must execute only after all nodes have transitioned to N+1 and old N traffic has drained.
    PostActivation,
    /// Can only execute during a quiesced maintenance window.
    MaintenanceWindow,
}

/// Exact safety metadata required to produce a bounded migration phase plan.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MigrationSafetyMetadata {
    pub migration: &'static str,
    pub safety_class: MigrationSafetyClass,
    pub phase_constraint: MigrationPhaseConstraint,
    pub requires_exclusive_lock: bool,
    pub allows_concurrent_writes: bool,
    pub backfill_required: bool,
}

impl MigrationSafetyMetadata {
    pub fn new(
        migration: &'static str,
        safety_class: MigrationSafetyClass,
        phase_constraint: MigrationPhaseConstraint,
    ) -> Self {
        let (requires_exclusive_lock, allows_concurrent_writes) = match safety_class {
            MigrationSafetyClass::AdditiveOnly | MigrationSafetyClass::ExpandContract => {
                (false, true)
            }
            MigrationSafetyClass::MaintenanceOnly | MigrationSafetyClass::Irreversible => {
                (true, false)
            }
        };
        Self {
            migration,
            safety_class,
            phase_constraint,
            requires_exclusive_lock,
            allows_concurrent_writes,
            backfill_required: matches!(safety_class, MigrationSafetyClass::ExpandContract),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MigrationSafetyAssessment;

    #[test]
    fn missing_diagnostics_cannot_make_rejected_assessments_safe() {
        for reasons in [vec![], vec!["  \t".to_owned()]] {
            for assessment in [
                MigrationSafetyAssessment::MaintenanceRequired {
                    reasons: reasons.clone(),
                    locks_table: true,
                    is_destructive: false,
                },
                MigrationSafetyAssessment::Unknown { reasons },
            ] {
                assert!(!assessment.is_additive_safe());
                assert!(!assessment.denial_reasons().is_empty());
                let encoded = serde_json::to_value(&assessment).unwrap();
                let decoded: MigrationSafetyAssessment = serde_json::from_value(encoded).unwrap();
                assert_eq!(assessment, decoded);
            }
        }
    }

    #[test]
    fn incomplete_and_unknown_wire_states_are_rejected() {
        for value in [
            serde_json::json!({}),
            serde_json::json!({"mode": "SafeByDefault"}),
            serde_json::json!({"mode": "MaintenanceRequired", "details": {"reasons": []}}),
            serde_json::json!({"mode": "AdditiveSafe", "unexpected": true}),
            serde_json::json!({"mode": "AdditiveSafe", "details": {"locks_table": true}}),
        ] {
            assert!(serde_json::from_value::<MigrationSafetyAssessment>(value).is_err());
        }
    }
}

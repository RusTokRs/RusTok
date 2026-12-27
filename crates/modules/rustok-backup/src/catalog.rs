//! Immutable index of integrity-checked archive bytes, not capture authority.

use super::{
    AccessMode, ConnectionTrait, IsolationLevel, LedgerError, QueryResult, RecoveryLedger, Result,
    TransactionTrait, stmt, valid_sha256, verify_pin,
};
use serde::{Deserialize, Serialize};

const CATALOG_SCHEMA: &str = r#"
CREATE TABLE backup_control.archives (
  archive_sha256 text COLLATE "C" PRIMARY KEY CHECK (archive_sha256 ~ '^[0-9a-f]{64}$'),
  archive_bytes bigint NOT NULL CHECK (archive_bytes > 0),
  database_bytes bigint NOT NULL CHECK (database_bytes > 0 AND database_bytes < archive_bytes),
  format_version integer NOT NULL CHECK (format_version > 0),
  postgres_major integer NOT NULL CHECK (postgres_major > 0),
  composition_sha256 text NOT NULL CHECK (composition_sha256 ~ '^[0-9a-f]{64}$'),
  module_count integer NOT NULL CHECK (module_count > 0),
  object_count integer NOT NULL CHECK (object_count >= 0),
  registered_at timestamptz NOT NULL DEFAULT pg_catalog.clock_timestamp()
);
CREATE TRIGGER immutable_backup_archive BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.archives
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

const PASSPORT_SCHEMA: &str = r#"
CREATE TABLE backup_control.archive_passports (
  archive_sha256 text COLLATE "C" PRIMARY KEY REFERENCES backup_control.archives(archive_sha256),
  document text NOT NULL CHECK (octet_length(document) BETWEEN 1 AND 524288)
);
CREATE TRIGGER immutable_backup_archive_passport BEFORE UPDATE OR DELETE OR TRUNCATE ON backup_control.archive_passports
FOR EACH STATEMENT EXECUTE FUNCTION backup_control.reject_mutation();
"#;

const SELECT_FIELDS: &str = "archive_sha256,archive_bytes,database_bytes,format_version,postgres_major,composition_sha256,module_count,object_count,pg_catalog.to_char(registered_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS registered_at";

/// Diagnostic facts projected from a verified archive by a trusted adapter.
/// The archive remains the authoritative source; this is not a capture receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveFacts {
    pub archive_sha256: String,
    pub archive_bytes: i64,
    pub database_bytes: i64,
    pub format_version: i32,
    pub postgres_major: i32,
    pub composition_sha256: String,
    pub module_count: i32,
    pub object_count: i32,
}

impl ArchiveFacts {
    fn validate(&self) -> Result<()> {
        if !valid_sha256(&self.archive_sha256)
            || !valid_sha256(&self.composition_sha256)
            || self.archive_bytes <= self.database_bytes
            || self.database_bytes <= 0
            || self.format_version <= 0
            || self.postgres_major <= 0
            || self.module_count <= 0
            || self.object_count < 0
        {
            return Err(LedgerError::Invalid);
        }
        Ok(())
    }
}

/// Bounded diagnostic projection of a verified archive's non-secret owner
/// declarations and captured migration journal. Not a migration plan or
/// proof that the source declarations were installed/active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchivePassport {
    pub archive_sha256: String,
    pub composition_sha256: String,
    pub migration_journal_sha256: String,
    pub migration_count: u32,
    pub modules: Vec<ArchiveOwnerDeclaration>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveOwnerDeclaration {
    pub slug: String,
    /// Manifest-required or extension, not a target dependency decision.
    pub always_on: bool,
    pub enabled_by_default: Option<bool>,
    pub declared_version: Option<String>,
    /// Observed registry report version, if the verified archive included it.
    pub registry_version: Option<String>,
}

impl ArchivePassport {
    fn validate(&self, facts: &ArchiveFacts) -> Result<()> {
        let valid_slug = |slug: &str| {
            !slug.is_empty()
                && slug.len() <= 48
                && !slug.starts_with('_')
                && !slug.ends_with('_')
                && slug
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        let valid_version = |version: &str| {
            !version.is_empty()
                && version.len() <= 128
                && version.bytes().all(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(
                            b,
                            b'-' | b'_'
                                | b'.'
                                | b'+'
                                | b'='
                                | b'^'
                                | b'~'
                                | b'<'
                                | b'>'
                                | b'*'
                                | b','
                                | b' '
                        )
                })
        };
        if self.archive_sha256 != facts.archive_sha256
            || self.composition_sha256 != facts.composition_sha256
            || !valid_sha256(&self.migration_journal_sha256)
            || !(1..=4096).contains(&self.migration_count)
            || !(1..=256).contains(&self.modules.len())
            || i32::try_from(self.modules.len()).ok() != Some(facts.module_count)
            || !self
                .modules
                .windows(2)
                .all(|rows| rows[0].slug < rows[1].slug)
            || !self.modules.iter().all(|module| {
                valid_slug(&module.slug)
                    && (!module.always_on || module.enabled_by_default == Some(true))
                    && module.declared_version.as_deref().is_none_or(valid_version)
                    && module.registry_version.as_deref().is_none_or(valid_version)
            })
        {
            return Err(LedgerError::Invalid);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveRecord {
    pub facts: ArchiveFacts,
    /// Registration time, not source capture time.
    pub registered_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchivePage {
    pub records: Vec<ArchiveRecord>,
    /// Exclusive digest cursor; absent only when there is no next page.
    pub next_after: Option<String>,
}

fn from_row(row: &QueryResult) -> Result<ArchiveRecord> {
    let facts = ArchiveFacts {
        archive_sha256: row.try_get("", "archive_sha256")?,
        archive_bytes: row.try_get("", "archive_bytes")?,
        database_bytes: row.try_get("", "database_bytes")?,
        format_version: row.try_get("", "format_version")?,
        postgres_major: row.try_get("", "postgres_major")?,
        composition_sha256: row.try_get("", "composition_sha256")?,
        module_count: row.try_get("", "module_count")?,
        object_count: row.try_get("", "object_count")?,
    };
    facts.validate()?;
    Ok(ArchiveRecord {
        facts,
        registered_at: row.try_get("", "registered_at")?,
    })
}

pub(crate) async fn require_passport_schema(tx: &impl ConnectionTrait) -> Result<()> {
    let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.archive_passports') IS NOT NULL AS present", [])).await?.ok_or(LedgerError::Placement)?;
    if !row.try_get::<bool>("", "present")? {
        return Err(LedgerError::Prerequisite);
    }
    Ok(())
}

impl RecoveryLedger {
    /// Explicit additive control-store installation. An existing catalog is
    /// never replaced; prior recovery journal remains intact.
    pub async fn initialize_catalog(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        verify_pin(&tx, &self.pin).await?;
        tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
        let row = tx
            .query_one_raw(stmt(
                "SELECT pg_catalog.to_regclass('backup_control.archives') IS NOT NULL AS occupied",
                [],
            ))
            .await?
            .ok_or(LedgerError::Placement)?;
        if row.try_get::<bool>("", "occupied")? {
            tx.rollback().await?;
            return Err(LedgerError::CatalogAlreadyInitialized);
        }
        tx.execute_unprepared(CATALOG_SCHEMA).await?;
        tx.execute_unprepared(PASSPORT_SCHEMA).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Explicit additive installation for already populated control catalogs.
    /// Existing archive rows are unchanged; exact verified re-registration
    /// supplies the missing passport. Never invent a projection from counts.
    pub async fn initialize_catalog_passports(&self) -> Result<()> {
        let tx = self.db.begin().await?;
        let result = async {
            verify_pin(&tx, &self.pin).await?;
            tx.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-control-init'),1)").await?;
            let row = tx.query_one_raw(stmt("SELECT pg_catalog.to_regclass('backup_control.archives') IS NOT NULL AS catalog, pg_catalog.to_regclass('backup_control.archive_passports') IS NOT NULL AS occupied", [])).await?.ok_or(LedgerError::Placement)?;
            if !row.try_get::<bool>("", "catalog")? {
                return Err(LedgerError::Prerequisite);
            }
            if row.try_get::<bool>("", "occupied")? {
                return Err(LedgerError::CatalogAlreadyInitialized);
            }
            tx.execute_unprepared(PASSPORT_SCHEMA).await?;
            Ok(())
        }.await;
        super::schedule::finish_tx(tx, result).await
    }

    /// Fail before physical capture or claim if the required catalog upgrade
    /// has not been installed. Does not imply a writable or healthy vault.
    pub async fn require_catalog_passports(&self) -> Result<()> {
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let result = async {
            verify_pin(&tx, &self.pin).await?;
            require_passport_schema(&tx).await
        }
        .await;
        super::schedule::finish_tx(tx, result).await
    }

    /// Register metadata only after the caller verifies the complete
    /// exact archive stream. No arbitrary path, location or credentials
    /// are persisted. Does not prove coordinated capture or availability.
    pub async fn register_archive(
        &self,
        facts: &ArchiveFacts,
        passport: &ArchivePassport,
    ) -> Result<ArchiveRecord> {
        facts.validate()?;
        passport.validate(facts)?;
        let document = serde_json::to_string(passport).map_err(|_| LedgerError::Invalid)?;
        let tx = self.db.begin().await?;
        let result: Result<ArchiveRecord> = async {
            verify_pin(&tx, &self.pin).await?;
            require_passport_schema(&tx).await?;
            tx.execute_raw(stmt("INSERT INTO backup_control.archives(archive_sha256,archive_bytes,database_bytes,format_version,postgres_major,composition_sha256,module_count,object_count) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (archive_sha256) DO NOTHING", [
                facts.archive_sha256.clone().into(), facts.archive_bytes.into(), facts.database_bytes.into(),
                facts.format_version.into(), facts.postgres_major.into(), facts.composition_sha256.clone().into(),
                facts.module_count.into(), facts.object_count.into(),
            ])).await?;
            let row = tx.query_one_raw(stmt(&format!("SELECT {SELECT_FIELDS} FROM backup_control.archives WHERE archive_sha256=$1"), [facts.archive_sha256.clone().into()])).await?.ok_or(LedgerError::Missing)?;
            let record = from_row(&row)?;
            if record.facts != *facts {
                return Err(LedgerError::Conflict);
            }
            tx.execute_raw(stmt("INSERT INTO backup_control.archive_passports(archive_sha256,document) VALUES ($1,$2) ON CONFLICT (archive_sha256) DO NOTHING", [facts.archive_sha256.clone().into(), document.into()])).await?;
            let row = tx.query_one_raw(stmt("SELECT document FROM backup_control.archive_passports WHERE archive_sha256=$1", [facts.archive_sha256.clone().into()])).await?.ok_or(LedgerError::Missing)?;
            let stored = decode_passport(&row, &record.facts)?;
            if stored != *passport {
                return Err(LedgerError::Conflict);
            }
            Ok(record)
        }.await;
        match result {
            Ok(record) => {
                tx.commit().await?;
                Ok(record)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// Read the exact registered diagnostic passport. Unknown digest returns
    /// None. Known historical catalog row without verified passport refuses
    /// with Prerequisite, not a fabricated empty membership.
    pub async fn archive_passport(&self, sha256: &str) -> Result<Option<ArchivePassport>> {
        if !valid_sha256(sha256) {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        let result = async {
            verify_pin(&tx, &self.pin).await?;
            let Some(row) = tx.query_one_raw(stmt(&format!("SELECT {SELECT_FIELDS} FROM backup_control.archives WHERE archive_sha256=$1"), [sha256.to_owned().into()])).await? else {
                return Ok(None);
            };
            let record = from_row(&row)?;
            require_passport_schema(&tx).await?;
            let row = tx.query_one_raw(stmt("SELECT document FROM backup_control.archive_passports WHERE archive_sha256=$1", [sha256.to_owned().into()])).await?.ok_or(LedgerError::Prerequisite)?;
            Ok(Some(decode_passport(&row, &record.facts)?))
        }.await;
        super::schedule::finish_tx(tx, result).await
    }

    pub async fn archive(&self, sha256: &str) -> Result<Option<ArchiveRecord>> {
        if !valid_sha256(sha256) {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        verify_pin(&tx, &self.pin).await?;
        let record = tx
            .query_one_raw(stmt(
                &format!(
                    "SELECT {SELECT_FIELDS} FROM backup_control.archives WHERE archive_sha256=$1"
                ),
                [sha256.to_owned().into()],
            ))
            .await?
            .map(|row| from_row(&row))
            .transpose()?;
        tx.commit().await?;
        Ok(record)
    }

    /// Bounded keyset scan. Concurrent registrations may make a new scan
    /// necessary; pagination is not a retention or deletion decision.
    pub async fn archives(&self, after: Option<&str>, limit: u16) -> Result<ArchivePage> {
        if !(1..=100).contains(&limit) || after.is_some_and(|value| !valid_sha256(value)) {
            return Err(LedgerError::Invalid);
        }
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await?;
        verify_pin(&tx, &self.pin).await?;
        let page = read_archives(&tx, after, limit).await;
        super::schedule::finish_tx(tx, page).await
    }
}

pub(super) async fn read_archives(
    tx: &impl ConnectionTrait,
    after: Option<&str>,
    limit: u16,
) -> Result<ArchivePage> {
    if !(1..=100).contains(&limit) || after.is_some_and(|value| !valid_sha256(value)) {
        return Err(LedgerError::Invalid);
    }
    let rows = tx.query_all_raw(stmt(&format!("SELECT {SELECT_FIELDS} FROM backup_control.archives WHERE archive_sha256 > $1 ORDER BY archive_sha256 LIMIT $2"), [
            after.unwrap_or("").to_owned().into(), (i64::from(limit) + 1).into(),
        ])).await?;
    let mut records = rows.iter().map(from_row).collect::<Result<Vec<_>>>()?;
    let next_after = if records.len() > usize::from(limit) {
        records.truncate(usize::from(limit));
        Some(
            records
                .last()
                .ok_or(LedgerError::Invalid)?
                .facts
                .archive_sha256
                .clone(),
        )
    } else {
        None
    };
    Ok(ArchivePage {
        records,
        next_after,
    })
}

fn decode_passport(row: &QueryResult, facts: &ArchiveFacts) -> Result<ArchivePassport> {
    let document: String = row.try_get("", "document")?;
    if document.len() > 524288 {
        return Err(LedgerError::Invalid);
    }
    let passport: ArchivePassport =
        serde_json::from_str(&document).map_err(|_| LedgerError::Invalid)?;
    passport.validate(facts)?;
    Ok(passport)
}

//! Monotonic global security epochs for transaction-bound transition preemption.
//!
//! Provides platform-wide preemption: when an artifact is quarantined or revoked,
//! the global security epoch is monotonically advanced. All in-flight execution leases,
//! tenant state transitions, and rollouts must validate against the current epoch before
//! committing.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::backend::SupportedBackend;

/// Monotonically increasing platform security epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GlobalSecurityEpoch(pub u64);

impl GlobalSecurityEpoch {
    pub const INITIAL: Self = Self(1);

    /// The same positive signed-integer domain used by both durable backends.
    pub fn checked_next(self) -> Option<Self> {
        self.0
            .checked_add(1)
            .filter(|next| self.0 > 0 && *next <= i64::MAX as u64)
            .map(Self)
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SecurityEpochConflictError {
    #[error(
        "Security epoch conflict: operation epoch {expected:?} is stale (current epoch: {current:?}, reason: {latest_reason})"
    )]
    EpochStale {
        expected: GlobalSecurityEpoch,
        current: GlobalSecurityEpoch,
        latest_reason: String,
    },
}

/// Historical record of a security epoch advancement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityEpochRecord {
    pub epoch: GlobalSecurityEpoch,
    pub advanced_at: DateTime<Utc>,
    pub reason: String,
}

/// Registry managing platform-wide security epoch validation and monotonic advancement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityEpochRegistry {
    current: GlobalSecurityEpoch,
    history: Vec<SecurityEpochRecord>,
}

impl Default for SecurityEpochRegistry {
    fn default() -> Self {
        Self {
            current: GlobalSecurityEpoch::INITIAL,
            history: vec![SecurityEpochRecord {
                epoch: GlobalSecurityEpoch::INITIAL,
                advanced_at: Utc::now(),
                reason: "Initial security epoch bootstrap".to_string(),
            }],
        }
    }
}

impl SecurityEpochRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a validation snapshot from a durable current epoch (loaded via
    /// [`SeaOrmSecurityEpochStore`]). The full advancement history lives in
    /// the database; the snapshot only needs the current value and the latest
    /// reason for fail-closed validation and diagnostics.
    pub fn from_current(
        current: GlobalSecurityEpoch,
        latest_reason: impl Into<String>,
        advanced_at: DateTime<Utc>,
    ) -> Self {
        Self {
            current,
            history: vec![SecurityEpochRecord {
                epoch: current,
                advanced_at,
                reason: latest_reason.into(),
            }],
        }
    }

    pub fn current_epoch(&self) -> GlobalSecurityEpoch {
        self.current
    }

    pub fn latest_reason(&self) -> &str {
        self.history
            .last()
            .map(|r| r.reason.as_str())
            .unwrap_or("unknown")
    }

    pub fn history(&self) -> &[SecurityEpochRecord] {
        &self.history
    }

    /// Monotonically advances the security epoch upon quarantine, revocation, or critical breach.
    /// Test-support model only; durable owner advancement uses the store.
    #[cfg(any(test, feature = "test-support"))]
    pub fn advance_epoch(&mut self, reason: impl Into<String>) -> Option<GlobalSecurityEpoch> {
        let next = self.current.checked_next()?;
        let record = SecurityEpochRecord {
            epoch: next,
            advanced_at: Utc::now(),
            reason: reason.into(),
        };
        self.current = next;
        self.history.push(record);
        Some(self.current)
    }

    /// Validates that an in-flight operation's epoch matches the current active security epoch.
    ///
    /// Fails closed if any security revocation or quarantine occurred while the operation was in-flight.
    pub fn validate_epoch(
        &self,
        expected: GlobalSecurityEpoch,
    ) -> Result<(), SecurityEpochConflictError> {
        if expected == self.current {
            Ok(())
        } else {
            Err(SecurityEpochConflictError::EpochStale {
                expected,
                current: self.current,
                latest_reason: self.latest_reason().to_string(),
            })
        }
    }
}

/// Errors from the durable security-epoch store.
#[derive(Debug, Error)]
pub enum SecurityEpochStoreError {
    #[error("security epoch persistence failed: {0}")]
    Persistence(String),
    #[error("stored security epoch must be >= 1, found {0}")]
    InvalidStoredEpoch(i64),
    #[error("security epoch row is missing (run the module security epoch migration)")]
    MissingRow,
    #[error("security epoch advancement matched no valid, non-exhausted row")]
    AdvanceMatchedNoRow,
    #[error("security epoch did not persist its exact successor and advancement metadata")]
    AdvanceEffectMismatch,
}

impl From<sea_orm::DbErr> for SecurityEpochStoreError {
    fn from(error: sea_orm::DbErr) -> Self {
        Self::Persistence(error.to_string())
    }
}

/// Durable security epoch backed by the `module_security_epoch` singleton row
/// (audit remediation D9/H-7).
///
/// Until this store existed, every process constructed an in-memory registry
/// permanently stuck at epoch 1, so quarantine/revocation never preempted
/// in-flight transitions and checkpoints always recorded epoch 1. All epoch
/// reads and advancements now go through this single durable owner;
/// [`SecurityEpochRegistry`] remains only as an in-memory validation
/// snapshot built from the durable value.
pub struct SeaOrmSecurityEpochStore;

impl SeaOrmSecurityEpochStore {
    /// Loads the durable current epoch and the reason for its latest
    /// advancement.
    pub async fn load_record<C>(db: &C) -> Result<SecurityEpochRecord, SecurityEpochStoreError>
    where
        C: sea_orm::ConnectionTrait,
    {
        use sea_orm::Statement;

        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(|e| SecurityEpochStoreError::Persistence(e.to_string()))?;
        // Keep visibility and the row observation in the same statement:
        // a generic connection may be a pool, not a pinned transaction.
        let storage_guard = match backend {
            SupportedBackend::Postgres => {
                " AND NOT row_security_active('module_security_epoch'::regclass)"
            }
            SupportedBackend::Sqlite => " AND typeof(epoch) = 'integer'",
        };
        let row = db
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                format!(
                    "SELECT epoch, last_reason, updated_at FROM module_security_epoch \
                 WHERE singleton_id = 1{storage_guard}"
                ),
            ))
            .await?
            .ok_or(SecurityEpochStoreError::MissingRow)?;
        let epoch: i64 = row.try_get("", "epoch")?;
        let epoch = u64::try_from(epoch)
            .ok()
            .filter(|value| *value >= 1)
            .ok_or(SecurityEpochStoreError::InvalidStoredEpoch(epoch))?;
        let last_reason: String = row.try_get("", "last_reason")?;
        let advanced_at = match backend {
            SupportedBackend::Postgres => {
                let value: chrono::DateTime<chrono::FixedOffset> = row.try_get("", "updated_at")?;
                value.with_timezone(&Utc)
            }
            SupportedBackend::Sqlite => {
                let value: String = row.try_get("", "updated_at")?;
                crate::backend::parse_sqlite_datetime(&value).map_err(|error| {
                    SecurityEpochStoreError::Persistence(format!(
                        "stored security epoch timestamp is invalid: {error}"
                    ))
                })?
            }
        };
        Ok(SecurityEpochRecord {
            epoch: GlobalSecurityEpoch(epoch),
            advanced_at,
            reason: last_reason,
        })
    }

    /// Loads the durable current epoch.
    pub async fn current<C>(db: &C) -> Result<GlobalSecurityEpoch, SecurityEpochStoreError>
    where
        C: sea_orm::ConnectionTrait,
    {
        Ok(Self::load_record(db).await?.epoch)
    }

    /// Loads a validation snapshot from the durable epoch.
    pub async fn load_registry<C>(db: &C) -> Result<SecurityEpochRegistry, SecurityEpochStoreError>
    where
        C: sea_orm::ConnectionTrait,
    {
        let record = Self::load_record(db).await?;
        Ok(SecurityEpochRegistry::from_current(
            record.epoch,
            record.reason,
            record.advanced_at,
        ))
    }

    /// Acquire the singleton after all required slug fences and before
    /// transition/security domain writes. PostgreSQL SHARE conflicts with
    /// the non-key UPDATE that advances the epoch; KEY SHARE would not.
    /// PostgreSQL reserves the required relation mode without waiting before
    /// the row lock: an advancing transaction must not later upgrade from
    /// ROW SHARE to ROW EXCLUSIVE while owning the singleton.
    /// SQLite explicitly reserves the writer before reading the snapshot.
    async fn lock_on(
        tx: &sea_orm::DatabaseTransaction,
        exclusive: bool,
    ) -> Result<(), SecurityEpochStoreError> {
        use sea_orm::{ConnectionTrait, Statement};
        let backend = SupportedBackend::new(tx.get_database_backend())
            .map_err(|e| SecurityEpochStoreError::Persistence(e.to_string()))?;
        if backend == SupportedBackend::Postgres {
            // FOR UPDATE alone takes ROW SHARE on the relation. A concurrent
            // SHARE holder could then block our UPDATE while waiting for our
            // singleton row. Reserve the eventual write mode up front.
            // Keep ordinary row-level epoch serialization blocking; only
            // conflicting relation admission fails immediately.
            let relation_lock = if exclusive {
                "LOCK TABLE module_security_epoch IN ROW EXCLUSIVE MODE NOWAIT"
            } else {
                "LOCK TABLE module_security_epoch IN ROW SHARE MODE NOWAIT"
            };
            tx.execute_unprepared(relation_lock).await?;
            // Check after relation admission on the exact owner transaction.
            // A filtered view or stale MVCC snapshot is not the global
            // preemption authority, even when it exposes the singleton.
            let visibility = tx
                .query_one_raw(Statement::from_string(
                    backend.db_backend(),
                    "SELECT current_setting('transaction_isolation') = 'read committed' AND NOT row_security_active('module_security_epoch'::regclass) AS complete",
                ))
                .await?
                .ok_or_else(|| SecurityEpochStoreError::Persistence(
                    "security epoch visibility unavailable".into(),
                ))?;
            if !visibility.try_get::<bool>("", "complete")? {
                return Err(SecurityEpochStoreError::Persistence(
                    "security epoch fence requires current and complete visibility".into(),
                ));
            }
        }
        if backend == SupportedBackend::Sqlite {
            // Reserve the writer without firing singleton row triggers.
            // A logical no-op UPDATE on the real row can still have effects.
            tx.execute_unprepared("UPDATE module_security_epoch SET epoch = epoch WHERE 0")
                .await?;
        }
        let lock = match (backend, exclusive) {
            (SupportedBackend::Postgres, true) => " FOR UPDATE",
            (SupportedBackend::Postgres, false) => " FOR SHARE",
            (SupportedBackend::Sqlite, _) => " AND typeof(epoch) = 'integer'",
        };
        let row = tx
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                format!("SELECT epoch FROM module_security_epoch WHERE singleton_id = 1{lock}"),
            ))
            .await?
            .ok_or(SecurityEpochStoreError::MissingRow)?;
        let epoch: i64 = row.try_get("", "epoch")?;
        if epoch < 1 {
            return Err(SecurityEpochStoreError::InvalidStoredEpoch(epoch));
        }
        Ok(())
    }

    /// A snapshot whose epoch cannot change before the caller commits.
    pub(crate) async fn load_registry_for_commit(
        tx: &sea_orm::DatabaseTransaction,
    ) -> Result<SecurityEpochRegistry, SecurityEpochStoreError> {
        Self::lock_on(tx, false).await?;
        Self::load_registry(tx).await
    }

    /// Security writers take the exclusive epoch lock before security state
    /// writes, never upgrade a shared lock or acquire a new slug below it.
    pub(crate) async fn lock_for_advance(
        tx: &sea_orm::DatabaseTransaction,
    ) -> Result<(), SecurityEpochStoreError> {
        Self::lock_on(tx, true).await
    }

    /// Durably advances the epoch by one and records `reason`. The update
    /// and exact readback share a real transaction (a savepoint when called
    /// on the quarantine/revocation owner transaction). The outer owner must
    /// still roll back on every error and retain all earlier slug fences.
    pub async fn advance<C>(
        db: &C,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<GlobalSecurityEpoch, SecurityEpochStoreError>
    where
        C: sea_orm::TransactionTrait<Transaction = sea_orm::DatabaseTransaction>,
    {
        let tx = db.begin().await?;
        match Self::advance_on(&tx, reason, now).await {
            Ok(epoch) => {
                tx.commit().await?;
                Ok(epoch)
            }
            Err(error) => {
                tx.rollback().await.map_err(|rollback_error| {
                    SecurityEpochStoreError::Persistence(format!(
                        "security epoch advancement failed: {error}; rollback failed: {rollback_error}"
                    ))
                })?;
                Err(error)
            }
        }
    }

    async fn advance_on(
        db: &sea_orm::DatabaseTransaction,
        reason: &str,
        now: DateTime<Utc>,
    ) -> Result<GlobalSecurityEpoch, SecurityEpochStoreError> {
        use sea_orm::{ConnectionTrait, Statement};

        let backend = SupportedBackend::new(db.get_database_backend())
            .map_err(|e| SecurityEpochStoreError::Persistence(e.to_string()))?;
        Self::lock_for_advance(db).await?;
        let previous = Self::load_record(db).await?;
        let expected = previous
            .epoch
            .checked_next()
            .ok_or(SecurityEpochStoreError::AdvanceMatchedNoRow)?;
        let now = crate::backend::align_to_storage_precision(now);
        let updated_at: sea_orm::Value = backend.datetime_value(now);
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        // Compare both the statement result and the exact durable record
        // while retaining the exclusive fence. Never accept a trigger's
        // suppressed update or a rewritten successor/metadata.
        let storage_guard = match backend {
            SupportedBackend::Postgres => {
                " AND NOT row_security_active('module_security_epoch'::regclass)"
            }
            SupportedBackend::Sqlite => " AND typeof(epoch) = 'integer'",
        };
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "UPDATE module_security_epoch \
                     SET epoch = epoch + 1, last_reason = {p1}, updated_at = {p2} \
                     WHERE singleton_id = 1 AND epoch >= 1 AND epoch < 9223372036854775807{storage_guard} \
                     RETURNING epoch"
                ),
                [reason.to_string().into(), updated_at],
            ))
            .await?
            .ok_or(SecurityEpochStoreError::AdvanceMatchedNoRow)?;
        let epoch: i64 = row.try_get("", "epoch")?;
        let persisted = Self::load_record(db).await?;
        if u64::try_from(epoch).ok() != Some(expected.value())
            || persisted.epoch != expected
            || persisted.reason != reason
            || persisted.advanced_at != now
        {
            return Err(SecurityEpochStoreError::AdvanceEffectMismatch);
        }
        Ok(persisted.epoch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_epoch_exhaustion_does_not_mutate_the_witness() {
        use sea_orm::{ConnectionTrait, Database};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_security_epoch (singleton_id INTEGER PRIMARY KEY,
                epoch INTEGER NOT NULL, last_reason TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO module_security_epoch VALUES
                (1, 9223372036854775807, 'last', '1970-01-01T00:00:00+00:00')",
        )
        .await
        .unwrap();
        assert!(matches!(
            SeaOrmSecurityEpochStore::advance(&db, "overflow", Utc::now()).await,
            Err(SecurityEpochStoreError::AdvanceMatchedNoRow)
        ));
        let record = SeaOrmSecurityEpochStore::load_record(&db).await.unwrap();
        assert_eq!(record.epoch, GlobalSecurityEpoch(i64::MAX as u64));
        assert_eq!(record.reason, "last");
    }

    #[tokio::test]
    async fn sqlite_epoch_fence_and_advance_verify_persisted_effect() {
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_security_epoch (singleton_id INTEGER PRIMARY KEY,
                epoch INTEGER NOT NULL, last_reason TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO module_security_epoch VALUES (1, 7, 'initial', '1970-01-01T00:00:00+00:00');
             CREATE TRIGGER rewrite_epoch AFTER UPDATE ON module_security_epoch
             WHEN NEW.epoch = OLD.epoch OR NEW.epoch = OLD.epoch + 1
             BEGIN UPDATE module_security_epoch SET epoch = NEW.epoch + 2 WHERE singleton_id = 1; END;",
        ).await.unwrap();
        let initial = SeaOrmSecurityEpochStore::load_record(&db).await.unwrap();
        let tx = db.begin().await.unwrap();
        let snapshot = SeaOrmSecurityEpochStore::load_registry_for_commit(&tx)
            .await
            .unwrap();
        assert_eq!(snapshot.current_epoch(), initial.epoch);
        tx.commit().await.unwrap();
        assert_eq!(
            SeaOrmSecurityEpochStore::load_record(&db).await.unwrap(),
            initial
        );
        assert!(matches!(
            SeaOrmSecurityEpochStore::advance(&db, "quarantine", Utc::now()).await,
            Err(SecurityEpochStoreError::AdvanceEffectMismatch)
        ));
        assert_eq!(
            SeaOrmSecurityEpochStore::load_record(&db).await.unwrap(),
            initial
        );

        // A nested failure must not leave the attempted successor in an
        // enclosing transaction even if its owner inspects the error.
        let tx = db.begin().await.unwrap();
        assert!(matches!(
            SeaOrmSecurityEpochStore::advance(&tx, "revoke", Utc::now()).await,
            Err(SecurityEpochStoreError::AdvanceEffectMismatch)
        ));
        assert_eq!(
            SeaOrmSecurityEpochStore::load_record(&tx).await.unwrap(),
            initial
        );
        tx.rollback().await.unwrap();
        db.execute_unprepared(
            "DROP TRIGGER rewrite_epoch;
             CREATE TRIGGER rewrite_reason AFTER UPDATE ON module_security_epoch
             WHEN NEW.last_reason = 'quarantine'
             BEGIN UPDATE module_security_epoch SET last_reason = 'rewritten' WHERE singleton_id = 1; END;",
        ).await.unwrap();
        assert!(matches!(
            SeaOrmSecurityEpochStore::advance(&db, "quarantine", Utc::now()).await,
            Err(SecurityEpochStoreError::AdvanceEffectMismatch)
        ));
        assert_eq!(
            SeaOrmSecurityEpochStore::load_record(&db).await.unwrap(),
            initial
        );
        db.execute_unprepared("DROP TRIGGER rewrite_reason")
            .await
            .unwrap();
        let now = Utc::now();
        assert_eq!(
            SeaOrmSecurityEpochStore::advance(&db, "quarantine", now)
                .await
                .unwrap(),
            GlobalSecurityEpoch(8)
        );
        let persisted = SeaOrmSecurityEpochStore::load_record(&db).await.unwrap();
        assert_eq!(persisted.reason, "quarantine");
        assert_eq!(
            persisted.advanced_at,
            crate::backend::align_to_storage_precision(now)
        );
    }

    #[tokio::test]
    async fn sqlite_corrupt_epoch_is_not_a_read_or_write_authority() {
        use sea_orm::{ConnectionTrait, Database, TransactionTrait};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_security_epoch (singleton_id INTEGER PRIMARY KEY,
                epoch INTEGER NOT NULL, last_reason TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO module_security_epoch VALUES
                (1, 7.5, 'original', '1970-01-01T00:00:00+00:00')",
        )
        .await
        .unwrap();
        assert!(SeaOrmSecurityEpochStore::load_record(&db).await.is_err());
        let tx = db.begin().await.unwrap();
        assert!(
            SeaOrmSecurityEpochStore::load_registry_for_commit(&tx)
                .await
                .is_err()
        );
        assert!(
            SeaOrmSecurityEpochStore::lock_for_advance(&tx)
                .await
                .is_err()
        );
        assert!(
            SeaOrmSecurityEpochStore::advance(&tx, "invalid", Utc::now())
                .await
                .is_err()
        );
        tx.commit().await.unwrap();
        let row = db
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT CAST(epoch AS TEXT) AS stored, last_reason FROM module_security_epoch",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<String>("", "stored").unwrap(), "7.5");
        assert_eq!(
            row.try_get::<String>("", "last_reason").unwrap(),
            "original"
        );
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL role and schema creation privileges"]
    async fn postgres_epoch_rejects_permissive_active_rls() {
        use sea_orm::{ConnectionTrait, Database};
        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let suffix = uuid::Uuid::new_v4().simple();
        let schema = format!("epoch_rls_{suffix}");
        let role = format!("epoch_reader_{suffix}");
        let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
        // Keep schema, role and grants transactional so rollback cleans all
        // fixtures. A non-owner role exercises RLS even on a superuser pool.
        tx.execute_unprepared(&format!(
            "CREATE SCHEMA {schema};
             SET LOCAL search_path TO {schema};
             CREATE TABLE module_security_epoch (singleton_id INTEGER PRIMARY KEY,
                epoch BIGINT NOT NULL, last_reason TEXT NOT NULL, updated_at TIMESTAMPTZ NOT NULL);
             INSERT INTO module_security_epoch VALUES (1, 7, 'initial', now());
             CREATE ROLE {role} NOLOGIN;
             GRANT {role} TO CURRENT_USER;
             GRANT USAGE ON SCHEMA {schema} TO {role};
             GRANT SELECT, UPDATE ON module_security_epoch TO {role};
             ALTER TABLE module_security_epoch ENABLE ROW LEVEL SECURITY;
             CREATE POLICY epoch_test_visible ON module_security_epoch FOR ALL TO {role}
                 USING (true) WITH CHECK (true);
             SET LOCAL ROLE {role}"
        ))
        .await
        .unwrap();
        let visible = tx
            .query_one_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Postgres,
                "SELECT epoch FROM module_security_epoch WHERE singleton_id = 1",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(visible.try_get::<i64>("", "epoch").unwrap(), 7);
        assert!(SeaOrmSecurityEpochStore::load_record(&tx).await.is_err());
        assert!(
            SeaOrmSecurityEpochStore::load_registry_for_commit(&tx)
                .await
                .is_err()
        );
        assert!(
            SeaOrmSecurityEpochStore::lock_for_advance(&tx)
                .await
                .is_err()
        );
        assert!(matches!(
            SeaOrmSecurityEpochStore::advance(&tx, "denied", Utc::now()).await,
            Err(SecurityEpochStoreError::Persistence(message))
                if message.contains("current and complete visibility")
        ));
        tx.execute_unprepared("RESET ROLE").await.unwrap();
        let record = SeaOrmSecurityEpochStore::load_record(&tx).await.unwrap();
        assert_eq!(record.epoch, GlobalSecurityEpoch(7));
        assert_eq!(record.reason, "initial");
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema creation privileges"]
    async fn postgres_epoch_commit_fence_serializes_advancement_in_both_orders() {
        use sea_orm::{
            ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend,
        };
        use std::time::Duration;

        async fn transaction(db: &DatabaseConnection, schema: &str) -> DatabaseTransaction {
            let tx = crate::backend::begin_fenced_transaction(db).await.unwrap();
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            tx
        }

        let db = Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let schema = format!("security_epoch_test_{}", uuid::Uuid::new_v4().simple());
        db.execute_unprepared(&format!("CREATE SCHEMA {schema}"))
            .await
            .unwrap();
        let setup = transaction(&db, &schema).await;
        setup
            .execute_unprepared(
                "CREATE TABLE module_security_epoch (singleton_id INTEGER PRIMARY KEY,
                epoch BIGINT NOT NULL, last_reason TEXT NOT NULL, updated_at TIMESTAMPTZ NOT NULL);
             INSERT INTO module_security_epoch VALUES (1, 1, 'initial', now())",
            )
            .await
            .unwrap();
        setup.commit().await.unwrap();

        // A commit fence is not a historical snapshot reader, even if the
        // row has not changed and PostgreSQL could successfully lock it.
        use sea_orm::{IsolationLevel, TransactionTrait};
        for isolation in [IsolationLevel::RepeatableRead, IsolationLevel::Serializable] {
            let stale = db.begin_with_config(Some(isolation), None).await.unwrap();
            stale
                .execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
                .await
                .unwrap();
            assert!(matches!(
                SeaOrmSecurityEpochStore::load_registry_for_commit(&stale).await,
                Err(SecurityEpochStoreError::Persistence(message))
                    if message.contains("current and complete visibility")
            ));
            assert!(matches!(
                SeaOrmSecurityEpochStore::lock_for_advance(&stale).await,
                Err(SecurityEpochStoreError::Persistence(message))
                    if message.contains("current and complete visibility")
            ));
            stale.rollback().await.unwrap();
        }

        // A maintenance SHARE lock is compatible with the implicit ROW
        // SHARE of SELECT FOR UPDATE, but not with a later UPDATE. Reject
        // it at exclusive admission, before taking the epoch row.
        let maintenance = transaction(&db, &schema).await;
        maintenance
            .execute_unprepared("LOCK TABLE module_security_epoch IN SHARE MODE")
            .await
            .unwrap();
        let reader = transaction(&db, &schema).await;
        assert_eq!(
            SeaOrmSecurityEpochStore::load_registry_for_commit(&reader)
                .await
                .unwrap()
                .current_epoch(),
            GlobalSecurityEpoch(1)
        );
        reader.rollback().await.unwrap();
        let writer = transaction(&db, &schema).await;
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            SeaOrmSecurityEpochStore::lock_for_advance(&writer),
        )
        .await
        .expect("exclusive epoch relation admission must not wait")
        .unwrap_err();
        assert!(matches!(error, SecurityEpochStoreError::Persistence(_)));
        writer.rollback().await.unwrap();
        maintenance.rollback().await.unwrap();

        // Once exclusive admission succeeds, a later SHARE lock cannot
        // slip in between the epoch row lock and the eventual UPDATE.
        let writer = transaction(&db, &schema).await;
        SeaOrmSecurityEpochStore::lock_for_advance(&writer)
            .await
            .unwrap();
        let maintenance = transaction(&db, &schema).await;
        assert!(
            maintenance
                .execute_unprepared("LOCK TABLE module_security_epoch IN SHARE MODE NOWAIT")
                .await
                .is_err()
        );
        maintenance.rollback().await.unwrap();
        assert_eq!(
            SeaOrmSecurityEpochStore::advance(&writer, "rollback probe", Utc::now())
                .await
                .unwrap(),
            GlobalSecurityEpoch(2)
        );
        writer.rollback().await.unwrap();

        // An AFTER trigger can change persisted state without changing the
        // outer UPDATE RETURNING row. Reject the entire attempted successor.
        let setup = transaction(&db, &schema).await;
        setup.execute_unprepared(
            "CREATE FUNCTION rewrite_epoch() RETURNS trigger LANGUAGE plpgsql AS $rewrite_epoch$
             BEGIN IF NEW.epoch = OLD.epoch + 1 THEN
               UPDATE module_security_epoch SET epoch = NEW.epoch + 2 WHERE singleton_id = 1;
             END IF; RETURN NULL; END; $rewrite_epoch$;
             CREATE TRIGGER rewrite_epoch AFTER UPDATE ON module_security_epoch
             FOR EACH ROW EXECUTE FUNCTION rewrite_epoch();",
        ).await.unwrap();
        setup.commit().await.unwrap();
        let writer = transaction(&db, &schema).await;
        assert!(matches!(
            SeaOrmSecurityEpochStore::advance(&writer, "rewritten", Utc::now()).await,
            Err(SecurityEpochStoreError::AdvanceEffectMismatch)
        ));
        assert_eq!(
            SeaOrmSecurityEpochStore::current(&writer).await.unwrap(),
            GlobalSecurityEpoch(1)
        );
        writer.rollback().await.unwrap();
        let cleanup = transaction(&db, &schema).await;
        cleanup.execute_unprepared("DROP TRIGGER rewrite_epoch ON module_security_epoch; DROP FUNCTION rewrite_epoch()")
            .await.unwrap();
        cleanup.commit().await.unwrap();

        // Even read admission must not wait on a conflicting DDL lock
        // while earlier slug and authority fences are held.
        let maintenance = transaction(&db, &schema).await;
        maintenance
            .execute_unprepared("LOCK TABLE module_security_epoch IN ACCESS EXCLUSIVE MODE")
            .await
            .unwrap();
        let reader = transaction(&db, &schema).await;
        let error = tokio::time::timeout(
            Duration::from_secs(2),
            SeaOrmSecurityEpochStore::load_registry_for_commit(&reader),
        )
        .await
        .expect("shared epoch relation admission must not wait")
        .unwrap_err();
        assert!(matches!(error, SecurityEpochStoreError::Persistence(_)));
        reader.rollback().await.unwrap();
        maintenance.rollback().await.unwrap();

        let reader = transaction(&db, &schema).await;
        let snapshot = SeaOrmSecurityEpochStore::load_registry_for_commit(&reader)
            .await
            .unwrap();
        assert_eq!(snapshot.current_epoch(), GlobalSecurityEpoch(1));
        let writer_db = db.clone();
        let writer_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut writer = tokio::spawn(async move {
            let tx = transaction(&writer_db, &writer_schema).await;
            ready_tx.send(()).unwrap();
            SeaOrmSecurityEpochStore::lock_for_advance(&tx)
                .await
                .unwrap();
            let next = SeaOrmSecurityEpochStore::advance(&tx, "quarantine", Utc::now())
                .await
                .unwrap();
            tx.commit().await.unwrap();
            next
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut writer)
                .await
                .is_err()
        );
        reader.commit().await.unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), writer)
                .await
                .unwrap()
                .unwrap(),
            GlobalSecurityEpoch(2)
        );

        let writer = transaction(&db, &schema).await;
        SeaOrmSecurityEpochStore::lock_for_advance(&writer)
            .await
            .unwrap();
        SeaOrmSecurityEpochStore::advance(&writer, "revoke", Utc::now())
            .await
            .unwrap();
        let reader_db = db.clone();
        let reader_schema = schema.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let mut reader = tokio::spawn(async move {
            let tx = transaction(&reader_db, &reader_schema).await;
            ready_tx.send(()).unwrap();
            let snapshot = SeaOrmSecurityEpochStore::load_registry_for_commit(&tx)
                .await
                .unwrap();
            tx.rollback().await.unwrap();
            snapshot
        });
        ready_rx.await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut reader)
                .await
                .is_err()
        );
        writer.commit().await.unwrap();
        let snapshot = tokio::time::timeout(Duration::from_secs(5), reader)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.current_epoch(), GlobalSecurityEpoch(3));
        assert!(snapshot.validate_epoch(GlobalSecurityEpoch(2)).is_err());
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    #[test]
    fn security_epoch_model_cannot_advance_invalid_or_exhausted_values() {
        for value in [0, i64::MAX as u64, u64::MAX] {
            let epoch = GlobalSecurityEpoch(value);
            assert!(epoch.checked_next().is_none());
            let mut snapshot = SecurityEpochRegistry::from_current(epoch, "original", Utc::now());
            assert!(snapshot.advance_epoch("must not advance").is_none());
            assert_eq!(snapshot.current_epoch(), epoch);
            assert_eq!(snapshot.history().len(), 1);
        }
    }

    #[test]
    fn test_security_epoch_lifecycle() {
        let mut registry = SecurityEpochRegistry::new();
        assert_eq!(registry.current_epoch(), GlobalSecurityEpoch(1));

        // In-flight operation claims epoch 1
        let in_flight_epoch = registry.current_epoch();
        assert!(registry.validate_epoch(in_flight_epoch).is_ok());

        // Security quarantine event occurs
        let new_epoch = registry
            .advance_epoch("Artifact 'auth-jwt' quarantined due to CVE-2026-001")
            .unwrap();
        assert_eq!(new_epoch, GlobalSecurityEpoch(2));
        assert_eq!(registry.current_epoch(), GlobalSecurityEpoch(2));

        // In-flight operation tries to commit with stale epoch 1 -> MUST FAIL CLOSED!
        let result = registry.validate_epoch(in_flight_epoch);
        assert!(matches!(
            result,
            Err(SecurityEpochConflictError::EpochStale {
                expected: GlobalSecurityEpoch(1),
                current: GlobalSecurityEpoch(2),
                ..
            })
        ));

        // New operation with current epoch 2 succeeds
        assert!(registry.validate_epoch(new_epoch).is_ok());
    }
}

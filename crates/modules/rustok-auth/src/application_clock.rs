/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 * You may not remove or alter this copyright notice or license header.
 */

//! Bounded observations of the application database clock, separate from the
//! independent JWT signing authority. A detected discontinuity fences this
//! process until operator remediation and restart; a slow read is inconclusive.
use std::{
    future::Future,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, DbErr, Statement,
    TransactionTrait,
};

use crate::jwt_clock::{ClockFaultLatch, ClockGuard, ClockSample};

// All application DB consumers in one process share the same latch. Production
// assumes a single trusted primary. Admission evidence is persisted there.
static APPLICATION_CLOCK: OnceLock<ClockGuard> = OnceLock::new();

// Never borrow the application pool for a nested clock write: a fully occupied
// application pool could otherwise deadlock while domain transactions wait.
struct LateClockStore {
    db: DatabaseConnection,
    source_backend: DbBackend,
    sqlite_binding: Option<String>,
    // Pin the observed PostgreSQL routing identity for this process, not
    // merely equality between two pools at one observation.
    postgres_identity: Option<String>,
}
static LATE_CLOCK_STORE: OnceLock<LateClockStore> = OnceLock::new();

const CLOCK_TIMING_TARGET: &str = "rustok_auth::application_clock_timing";
static NEXT_CLOCK_OBSERVATION: AtomicU64 = AtomicU64::new(1);

struct ClockPhase {
    observation_id: u64,
    phase: &'static str,
    observation_started: Instant,
    phase_started: Instant,
    returned: bool,
}

impl Drop for ClockPhase {
    fn drop(&mut self) {
        let now = Instant::now();
        tracing::debug!(
            target: CLOCK_TIMING_TARGET,
            observation_id = self.observation_id,
            phase = self.phase,
            elapsed_us = now.duration_since(self.phase_started).as_micros() as u64,
            total_us = now.duration_since(self.observation_started).as_micros() as u64,
            returned = self.returned,
            "Auth clock observation phase"
        );
    }
}

/// Own the fence at the observation boundary so that its deadline can be
/// distinguished from an observation dropped by its caller.
struct ClockCommit {
    fault: ClockFaultLatch,
    in_flight: AtomicBool,
    budget: OnceLock<ClockSample>,
    timing: Option<(u64, Instant)>,
}
impl ClockCommit {
    fn new(clock: &ClockGuard) -> Arc<Self> {
        Arc::new(Self {
            fault: clock.fault_latch(),
            in_flight: AtomicBool::new(false),
            budget: OnceLock::new(),
            timing: tracing::enabled!(target: CLOCK_TIMING_TARGET, tracing::Level::DEBUG).then(
                || {
                    (
                        NEXT_CLOCK_OBSERVATION.fetch_add(1, Ordering::Relaxed),
                        Instant::now(),
                    )
                },
            ),
        })
    }

    async fn profile<T>(&self, phase: &'static str, work: impl Future<Output = T>) -> T {
        let mut measurement = self
            .timing
            .map(|(observation_id, observation_started)| ClockPhase {
                observation_id,
                phase,
                observation_started,
                phase_started: Instant::now(),
                returned: false,
            });
        let result = work.await;
        if let Some(measurement) = measurement.as_mut() {
            measurement.returned = true;
        }
        result
    }

    fn begin(&self) {
        self.in_flight.store(true, Ordering::Relaxed);
    }

    fn confirmed(&self) {
        self.in_flight.store(false, Ordering::Relaxed);
    }

    fn fence(&self, reason: &'static str) {
        if self.in_flight.swap(false, Ordering::Relaxed) {
            self.fault.trip();
            tracing::error!(
                reason,
                observation_id = self.timing.map(|(id, _)| id),
                "Auth clock store commit was not confirmed"
            );
        }
    }
}
/// Only the transaction owner fences on cancellation. Dropping a join
/// handle (for example when a request ends) does not cancel this owner.
struct CommitOwner(Arc<ClockCommit>);

impl Drop for CommitOwner {
    fn drop(&mut self) {
        self.0.fence("commit_owner_dropped");
    }
}

async fn settle_clock_commit(
    commit: &Arc<ClockCommit>,
    work: impl Future<Output = Result<(), DbErr>> + Send + 'static,
) -> Result<(), DbErr> {
    let budget = *commit.budget.get().ok_or_else(clock_unavailable)?;
    let owner = CommitOwner(Arc::clone(commit));
    commit.begin();
    tokio::spawn(async move {
        let commit = &owner.0;
        let result = budget
            .read_with_deadline(async {
                match commit.profile("writer_commit", work).await {
                    Ok(()) => {
                        commit.confirmed();
                        Ok(())
                    }
                    Err(error) => {
                        commit.fence("database_commit_error");
                        Err(error)
                    }
                }
            })
            .await;
        if result.is_none() {
            commit.fence("observation_deadline");
        }
        result.ok_or_else(clock_unavailable)?
    })
    .await
    .map_err(|_| clock_unavailable())?
}

pub(crate) fn application_clock() -> &'static ClockGuard {
    APPLICATION_CLOCK.get_or_init(ClockGuard::new)
}

pub(crate) fn clock_unavailable() -> DbErr {
    DbErr::Custom("Auth application clock unavailable".into())
}

/// One budget covers the entire application observation, not just its
/// final timestamp SELECT. The independent writer owns its transaction:
/// pre-commit cancellation drops it, while ClockCommit fences an uncertain
/// commit. A borrowed domain transaction remains owned by its caller.
async fn bounded_observation<T>(
    clock: &ClockGuard,
    operation: impl Future<Output = Result<T, DbErr>>,
    commit: Option<&ClockCommit>,
) -> Result<T, DbErr> {
    let before = clock
        .credential_sample(ClockSample::now)
        .ok_or_else(clock_unavailable)?;
    if let Some(commit) = commit {
        commit.budget.set(before).map_err(|_| clock_unavailable())?;
    }
    let result = before.read_with_deadline(operation).await;
    if result.is_none() {
        if let Some(commit) = commit {
            commit.fence("observation_deadline");
        }
    }
    // A slow or failed operation is not evidence that the clock jumped,
    // but must not conceal a local discontinuity or uncertain commit.
    clock
        .credential_sample(ClockSample::now)
        .ok_or_else(clock_unavailable)?;
    result.ok_or_else(clock_unavailable)?
}

pub(crate) struct ClockObservation {
    pub(crate) host_before: DateTime<Utc>,
    pub(crate) host_after: DateTime<Utc>,
    pub(crate) database_now: DateTime<Utc>,
    postgres_identity: Option<String>,
}

pub(crate) async fn observe(
    db: &impl ConnectionTrait,
    clock: &ClockGuard,
) -> Result<ClockObservation, DbErr> {
    let backend = db.get_database_backend();
    let expression = match backend {
        DbBackend::Postgres => "CAST(EXTRACT(EPOCH FROM clock_timestamp()) * 1000 AS BIGINT)",
        DbBackend::Sqlite => "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)",
        _ => return Err(clock_unavailable()),
    };
    let identity = if backend == DbBackend::Postgres {
        // Refuse replicas and identify the actual server and relation
        // namespace, not merely the configured URI (which can route).
        ", json_build_array(current_database(), current_schema(), inet_server_addr()::text, inet_server_port(), to_regclass('auth_application_clock')::oid)::text AS primary_identity, pg_is_in_recovery() AS in_recovery"
    } else {
        ""
    };
    let before = clock
        .credential_sample(ClockSample::now)
        .ok_or_else(clock_unavailable)?;
    let observation = before
        .read_with_deadline(db.query_one_raw(Statement::from_string(
            backend,
            format!("SELECT {expression} AS now_ms{identity}"),
        )))
        .await;
    // Even an inconclusive or failed read must not hide a local clock fault.
    let after = clock
        .credential_sample(ClockSample::now)
        .ok_or_else(clock_unavailable)?;
    let row = observation
        .ok_or_else(clock_unavailable)?
        .map_err(|_| clock_unavailable())?
        .ok_or_else(clock_unavailable)?;
    let db_ms: i64 = row.try_get("", "now_ms").map_err(|_| clock_unavailable())?;
    let postgres_identity = if backend == DbBackend::Postgres {
        if row
            .try_get::<bool>("", "in_recovery")
            .map_err(|_| clock_unavailable())?
        {
            return Err(clock_unavailable());
        }
        Some(
            row.try_get("", "primary_identity")
                .map_err(|_| clock_unavailable())?,
        )
    } else {
        None
    };
    if !clock.validate_db(before, after, db_ms) {
        return Err(clock_unavailable());
    }
    Ok(ClockObservation {
        host_before: before.utc().ok_or_else(clock_unavailable)?,
        host_after: after.utc().ok_or_else(clock_unavailable)?,
        database_now: DateTime::<Utc>::from_timestamp_millis(db_ms)
            .ok_or_else(clock_unavailable)?,
        postgres_identity,
    })
}

#[derive(Clone, Copy)]
struct ClockFloor {
    host_ms: i64,
    database_ms: i64,
}

async fn read_floor(db: &impl ConnectionTrait, lock: bool) -> Result<ClockFloor, DbErr> {
    let backend = db.get_database_backend();
    let suffix = match (backend, lock) {
        (DbBackend::Postgres, true) => " FOR UPDATE",
        (DbBackend::Postgres | DbBackend::Sqlite, false) | (DbBackend::Sqlite, true) => "",
        _ => return Err(clock_unavailable()),
    };
    if lock && backend == DbBackend::Sqlite {
        let result = db
            .execute_raw(Statement::from_string(
                backend,
                "UPDATE auth_application_clock SET host_ms = host_ms WHERE id = 1".to_string(),
            ))
            .await?;
        if result.rows_affected() != 1 {
            return Err(clock_unavailable());
        }
    }
    let row = db
        .query_one_raw(Statement::from_string(
            backend,
            format!("SELECT host_ms, database_ms FROM auth_application_clock WHERE id = 1{suffix}"),
        ))
        .await?
        .ok_or_else(clock_unavailable)?;
    let floor = ClockFloor {
        host_ms: row.try_get("", "host_ms")?,
        database_ms: row.try_get("", "database_ms")?,
    };
    if floor.host_ms < 0 || floor.database_ms < 0 {
        return Err(clock_unavailable());
    }
    Ok(floor)
}

fn check_floor(
    floor: ClockFloor,
    sample: &ClockObservation,
    clock: &ClockGuard,
) -> Result<(), DbErr> {
    if sample.database_now.timestamp_millis() < floor.database_ms {
        clock.trip();
        return Err(clock_unavailable());
    }
    // A synchronized but slower replica may be behind another replica.
    // Reject the operation without permanently poisoning its local guard.
    if sample.host_after.timestamp_millis() < floor.host_ms {
        return Err(clock_unavailable());
    }
    Ok(())
}

/// Configure the independent writer pool before serving requests or running
/// operator retention. PostgreSQL uses the same trusted primary URI. SQLite
/// optionally uses a separately provisioned persistent file; its own writer
/// must never contend with the application's SQLite writer.
pub async fn configure_late_observation_store(
    source: &DatabaseConnection,
    primary_uri: &str,
) -> Result<(), DbErr> {
    let sidecar = match std::env::var("RUSTOK_AUTH_SQLITE_CLOCK_DATABASE_URL") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err(clock_unavailable()),
    };
    let source_backend = source.get_database_backend();
    let uri = match (source_backend, sidecar.as_deref()) {
        (DbBackend::Postgres, None) => primary_uri,
        (DbBackend::Sqlite, Some(uri))
            if uri.starts_with("sqlite://")
                && uri.ends_with("?mode=rw")
                && !uri[..uri.len() - "?mode=rw".len()].contains('?') =>
        {
            uri
        }
        (DbBackend::Sqlite, None) => return ensure_legacy_allowed(source).await,
        _ => return Err(clock_unavailable()),
    };
    if LATE_CLOCK_STORE.get().is_some() {
        return Err(clock_unavailable());
    }
    let mut options = ConnectOptions::new(uri.to_string());
    options
        .max_connections(1)
        .min_connections(0)
        .connect_timeout(Duration::from_secs(5))
        .acquire_timeout(Duration::from_secs(5))
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .map_err(|_| clock_unavailable())?;
    if db.get_database_backend() != source_backend {
        return Err(clock_unavailable());
    }
    if source_backend == DbBackend::Sqlite {
        let source_path = sqlite_main_file(source).await?;
        let clock_path = sqlite_main_file(&db).await?;
        if source_path == clock_path {
            return Err(clock_unavailable());
        }
        // Canonical paths alone do not detect hard links. On Unix compare
        // device/inode too, before opening an independent writer transaction.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let a = std::fs::metadata(&source_path).map_err(|_| clock_unavailable())?;
            let b = std::fs::metadata(&clock_path).map_err(|_| clock_unavailable())?;
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return Err(clock_unavailable());
            }
        }
        let row = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
            "SELECT COUNT(*) AS present FROM sqlite_master WHERE name IN ('users', 'sessions', 'auth_jwt_generation_fence')".to_string(),
        )).await?.ok_or_else(clock_unavailable)?;
        if row.try_get::<i64>("", "present")? != 0 {
            return Err(clock_unavailable());
        }
    }
    let sqlite_binding = if source_backend == DbBackend::Sqlite {
        let binding = sqlite_binding(source)
            .await?
            .ok_or_else(clock_unavailable)?;
        if sqlite_binding(&db).await?.as_deref() != Some(binding.as_str()) {
            return Err(clock_unavailable());
        }
        db.execute_unprepared("PRAGMA synchronous = FULL").await?;
        Some(binding)
    } else {
        None
    };
    let mut store = LateClockStore {
        db,
        source_backend,
        sqlite_binding,
        postgres_identity: None,
    };
    // Refuse missing, stale or wrongly routed stores at startup. No automatic
    // initialization or fallback after an explicitly configured store fails.
    let initial = observe_durably(source, &store, application_clock()).await?;
    store.postgres_identity = initial.postgres_identity;
    LATE_CLOCK_STORE.set(store).map_err(|_| clock_unavailable())
}

// An offline binding in both files makes omission of the sidecar configuration
// a denial rather than a fallback to the old application-only floor.
async fn sqlite_binding(db: &impl ConnectionTrait) -> Result<Option<String>, DbErr> {
    let present = db.query_one_raw(Statement::from_string(DbBackend::Sqlite,
        "SELECT COUNT(*) AS present FROM sqlite_master WHERE type = 'table' AND name = 'auth_application_clock_sidecar_binding'".to_string(),
    )).await?.ok_or_else(clock_unavailable)?.try_get::<i64>("", "present")?;
    if present == 0 {
        return Ok(None);
    }
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT binding_id FROM auth_application_clock_sidecar_binding WHERE id = 1"
                .to_string(),
        ))
        .await?
        .ok_or_else(clock_unavailable)?;
    let binding: String = row.try_get("", "binding_id")?;
    let id = uuid::Uuid::parse_str(&binding).map_err(|_| clock_unavailable())?;
    if id.is_nil() || id.to_string() != binding {
        return Err(clock_unavailable());
    }
    Ok(Some(binding))
}

async fn ensure_legacy_allowed(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    if db.get_database_backend() == DbBackend::Sqlite && sqlite_binding(db).await?.is_some() {
        return Err(clock_unavailable());
    }
    Ok(())
}

async fn sqlite_main_file(db: &DatabaseConnection) -> Result<std::path::PathBuf, DbErr> {
    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA database_list".to_string(),
        ))
        .await?;
    for row in rows {
        if row.try_get::<String>("", "name")? == "main" {
            let path: String = row.try_get("", "file")?;
            if path.is_empty() {
                return Err(clock_unavailable());
            }
            return std::fs::canonicalize(path).map_err(|_| clock_unavailable());
        }
    }
    Err(clock_unavailable())
}

/// FULL/EXTRA alone is insufficient with an in-memory or disabled rollback
/// journal. Check both properties on the actual transaction connection, even
/// after pool reconnection. Never repair a changed journal mode at runtime.
async fn require_sqlite_sidecar_durability(db: &impl ConnectionTrait) -> Result<(), DbErr> {
    let sync = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA synchronous".to_string(),
        ))
        .await?
        .ok_or_else(clock_unavailable)?;
    let journal = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "PRAGMA journal_mode".to_string(),
        ))
        .await?
        .ok_or_else(clock_unavailable)?;
    let mode: String = journal.try_get("", "journal_mode")?;
    if sync.try_get::<i64>("", "synchronous")? < 2
        || !matches!(
            mode.to_ascii_lowercase().as_str(),
            "delete" | "truncate" | "persist" | "wal"
        )
    {
        return Err(clock_unavailable());
    }
    Ok(())
}

async fn persist_observation(
    db: &DatabaseConnection,
    clock: &ClockGuard,
    prior: Option<&ClockObservation>,
    source_floor: Option<ClockFloor>,
    expected_binding: Option<&str>,
    commit: &Arc<ClockCommit>,
) -> Result<ClockObservation, DbErr> {
    let tx = commit.profile("writer_begin", db.begin()).await?;
    if tx.get_database_backend() == DbBackend::Postgres {
        commit
            .profile(
                "writer_durability_setup",
                tx.execute_unprepared("SET LOCAL synchronous_commit = 'on'"),
            )
            .await?;
    } else if source_floor.is_some() {
        if sqlite_binding(&tx).await?.as_deref() != expected_binding || expected_binding.is_none() {
            return Err(clock_unavailable());
        }
        require_sqlite_sidecar_durability(&tx).await?;
    }
    // Acquire the serialization fence before sampling to avoid stale writes.
    let floor = commit
        .profile("writer_floor_lock", read_floor(&tx, true))
        .await?;
    if source_floor.is_some_and(|source| {
        floor.host_ms < source.host_ms || floor.database_ms < source.database_ms
    }) {
        return Err(clock_unavailable());
    }
    let started = clock
        .credential_sample(ClockSample::now)
        .ok_or_else(clock_unavailable)?;
    let mut sample = commit
        .profile("writer_wall_sample", observe(&tx, clock))
        .await?;
    if let Some(prior) = prior {
        if prior.postgres_identity != sample.postgres_identity {
            clock.trip();
            return Err(clock_unavailable());
        }
        if sample.database_now < prior.database_now {
            clock.trip();
            return Err(clock_unavailable());
        }
    }
    check_floor(floor, &sample, clock)?;
    let backend = tx.get_database_backend();
    let sql = match backend {
        DbBackend::Postgres => {
            "UPDATE auth_application_clock SET host_ms = $1, database_ms = $2 WHERE id = 1 AND host_ms <= $1 AND database_ms <= $2"
        }
        DbBackend::Sqlite => {
            "UPDATE auth_application_clock SET host_ms = ?1, database_ms = ?2 WHERE id = 1 AND host_ms <= ?1 AND database_ms <= ?2"
        }
        _ => return Err(clock_unavailable()),
    };
    let changed = commit
        .profile(
            "writer_floor_update",
            tx.execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [
                    sample.host_after.timestamp_millis().into(),
                    sample.database_now.timestamp_millis().into(),
                ],
            )),
        )
        .await?;
    if changed.rows_affected() != 1 {
        return Err(clock_unavailable());
    }
    settle_clock_commit(commit, tx.commit()).await?;
    let after = clock
        .credential_sample(ClockSample::now)
        .ok_or_else(clock_unavailable)?;
    // Slow commit is inconclusive for admission, even if its floor survived.
    if !clock.validate_db(started, after, sample.database_now.timestamp_millis()) {
        return Err(clock_unavailable());
    }
    // Only expose the precision that was independently persisted.
    sample.host_after =
        DateTime::<Utc>::from_timestamp_millis(sample.host_after.timestamp_millis())
            .ok_or_else(clock_unavailable)?;
    Ok(sample)
}

async fn observe_durably(
    source: &impl ConnectionTrait,
    store: &LateClockStore,
    clock: &ClockGuard,
) -> Result<ClockObservation, DbErr> {
    let commit = ClockCommit::new(clock);
    bounded_observation(
        clock,
        observe_durably_inner(source, store, clock, &commit),
        Some(&commit),
    )
    .await
}

async fn observe_durably_inner(
    source: &impl ConnectionTrait,
    store: &LateClockStore,
    clock: &ClockGuard,
    commit: &Arc<ClockCommit>,
) -> Result<ClockObservation, DbErr> {
    if source.get_database_backend() != store.source_backend {
        return Err(clock_unavailable());
    }
    // Sample the supplied connection BEFORE acquiring the independent clock
    // lock. Never acquire a domain connection/lock while holding that lock.
    // A floor read before the source sample cannot be newer than that
    // sample merely because a concurrent writer advanced the singleton.
    // Detect an observed rollback even if the writer clock catches up later.
    let floor_before = commit
        .profile("source_floor_read", read_floor(source, false))
        .await?;
    let prior = commit
        .profile("source_wall_sample", observe(source, clock))
        .await?;
    if store
        .postgres_identity
        .as_ref()
        .is_some_and(|pinned| prior.postgres_identity.as_ref() != Some(pinned))
    {
        clock.trip();
        return Err(clock_unavailable());
    }
    check_floor(floor_before, &prior, clock)?;
    let source_floor = if store.source_backend == DbBackend::Sqlite {
        if sqlite_binding(source).await?.as_deref() != store.sqlite_binding.as_deref()
            || store.sqlite_binding.is_none()
        {
            return Err(clock_unavailable());
        }
        Some(floor_before)
    } else {
        None
    };
    persist_observation(
        &store.db,
        clock,
        Some(&prior),
        source_floor,
        store.sqlite_binding.as_deref(),
        commit,
    )
    .await
}

/// Commit the admission sample independently of domain mutations. Call on
/// a pool before acquiring any domain transaction or row lock.
pub async fn admit_now(db: &DatabaseConnection) -> Result<DateTime<Utc>, DbErr> {
    admit_with_clock(db, application_clock()).await
}

pub(crate) async fn admit_with_clock(
    db: &DatabaseConnection,
    clock: &ClockGuard,
) -> Result<DateTime<Utc>, DbErr> {
    let sample = match LATE_CLOCK_STORE.get() {
        Some(store) => observe_durably(db, store, clock).await?,
        None => {
            let commit = ClockCommit::new(clock);
            bounded_observation(
                clock,
                async {
                    ensure_legacy_allowed(db).await?;
                    persist_observation(db, clock, None, None, None, &commit).await
                },
                Some(&commit),
            )
            .await?
        }
    };
    Ok(sample.host_after)
}

pub(crate) async fn observe_with_floor(
    db: &impl ConnectionTrait,
    clock: &ClockGuard,
) -> Result<ClockObservation, DbErr> {
    if let Some(store) = LATE_CLOCK_STORE.get() {
        return observe_durably(db, store, clock).await;
    }
    // Compatibility for unmanaged embedders and SQLite without a sidecar.
    // No independent late-observation guarantee in this mode.
    bounded_observation(
        clock,
        async {
            ensure_legacy_allowed(db).await?;
            let floor = read_floor(db, false).await?;
            let sample = observe(db, clock).await?;
            check_floor(floor, &sample, clock)?;
            Ok(sample)
        },
        None,
    )
    .await
}

/// Corroborate host time on the supplied connection or transaction and, when
/// configured, commit a fresh independently checked sample before returning.
/// Do not substitute SQL transaction-start time (now()).
/// Credential timestamps remain on the host UTC timeline; DB time is evidence,
/// not an alternate source for extending a credential deadline.
pub async fn verified_now(db: &impl ConnectionTrait) -> Result<DateTime<Utc>, DbErr> {
    Ok(observe_with_floor(db, application_clock())
        .await?
        .host_after)
}

/// Keep the signing/lease check live, but do not replace an independently
/// persisted decision timestamp with an unpersisted later wall observation.
/// Unmanaged embedders retain their existing injected-clock contract.
pub fn decision_time(verified: DateTime<Utc>, live: DateTime<Utc>) -> Result<DateTime<Utc>, DbErr> {
    if LATE_CLOCK_STORE.get().is_none() {
        return Ok(live);
    }
    if live < verified {
        application_clock().trip();
        return Err(clock_unavailable());
    }
    if live.signed_duration_since(verified) > chrono::Duration::seconds(1) {
        return Err(clock_unavailable());
    }
    Ok(verified)
}

/// Observe the current host UTC time through the shared process clock latch.
/// This is a local credential deadline check, not durable DB corroboration.
pub fn local_now() -> Result<DateTime<Utc>, DbErr> {
    application_clock()
        .credential_sample(ClockSample::now)
        .and_then(ClockSample::utc)
        .ok_or_else(clock_unavailable)
}

/// Recheck the local latch after a commit or an asynchronous operation without
/// adding another fallible DB round trip after a one-shot credential commits.
pub fn check_local() -> Result<(), DbErr> {
    local_now().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn observation_timeout_before_commit_does_not_fence_clock() {
        let clock = ClockGuard::new();
        let result =
            bounded_observation(&clock, std::future::pending::<Result<(), DbErr>>(), None).await;
        assert!(result.is_err());
        assert!(!clock.faulted());
        assert!(
            bounded_observation(&clock, async { Ok(()) }, None)
                .await
                .is_ok()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn observation_timeout_during_uncertain_commit_fences_clock() {
        let clock = ClockGuard::new();
        let commit = ClockCommit::new(&clock);
        let result = bounded_observation(
            &clock,
            async {
                commit.begin();
                std::future::pending::<Result<(), DbErr>>().await
            },
            Some(&commit),
        )
        .await;
        assert!(result.is_err());
        assert!(clock.faulted());

        let polled = std::cell::Cell::new(false);
        assert!(
            bounded_observation(
                &clock,
                async {
                    polled.set(true);
                    Ok(())
                },
                None
            )
            .await
            .is_err()
        );
        assert!(!polled.get());
    }

    #[tokio::test]
    async fn admission_pool_wait_is_bounded_and_does_not_poison_clock() {
        let mut options = ConnectOptions::new("sqlite::memory:".to_string());
        options
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(10));
        let db = Database::connect(options).await.unwrap();
        db.execute_unprepared("CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)").await.unwrap();
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .unwrap();
        let tx = db.begin().await.unwrap();
        let clock = ClockGuard::new();
        let result = tokio::time::timeout(Duration::from_secs(5), admit_with_clock(&db, &clock))
            .await
            .expect("clock admission must not wait for the pool acquisition timeout");
        assert!(result.is_err());
        assert!(!clock.faulted());
        tx.rollback().await.unwrap();
        assert_eq!(read_floor(&db, false).await.unwrap().host_ms, 0);
        assert!(admit_with_clock(&db, &clock).await.is_ok());
    }

    #[tokio::test]
    async fn admission_survives_business_rollback_and_new_guard() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)").await.unwrap();
        db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
            .await
            .unwrap();
        let admitted = admit_with_clock(&db, &ClockGuard::new()).await.unwrap();
        let tx = db.begin().await.unwrap();
        tx.rollback().await.unwrap();
        let floor = read_floor(&db, false).await.unwrap();
        assert_eq!(floor.host_ms, admitted.timestamp_millis());
        assert!(floor.database_ms > 0);
        admit_with_clock(&db, &ClockGuard::new()).await.unwrap();
        db.execute_unprepared(
            "UPDATE auth_application_clock SET database_ms = database_ms + 60000",
        )
        .await
        .unwrap();
        let restarted = ClockGuard::new();
        assert!(admit_with_clock(&db, &restarted).await.is_err());
        assert!(restarted.faulted());
        db.execute_unprepared("DELETE FROM auth_application_clock")
            .await
            .unwrap();
        assert!(admit_with_clock(&db, &ClockGuard::new()).await.is_err());
    }

    #[tokio::test]
    async fn separate_writer_persists_late_sample_despite_domain_rollback() {
        let source = Database::connect("sqlite::memory:").await.unwrap();
        // The sidecar contract requires a real persistent file with a durable
        // journal. In-memory SQLite cannot exercise that contract.
        struct TestDir(std::path::PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                drop(std::fs::remove_dir_all(&self.0));
            }
        }
        let dir =
            TestDir(std::env::temp_dir().join(format!("rustok-clock-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&dir.0).unwrap();
        let mut options = ConnectOptions::new(format!(
            "sqlite://{}?mode=rwc",
            dir.0.join("clock.db").display()
        ));
        options.max_connections(1);
        let independent = Database::connect(options).await.unwrap();
        for db in [&source, &independent] {
            db.execute_unprepared("CREATE TABLE auth_application_clock (id INTEGER PRIMARY KEY, host_ms BIGINT NOT NULL, database_ms BIGINT NOT NULL)").await.unwrap();
            db.execute_unprepared("INSERT INTO auth_application_clock VALUES (1, 0, 0)")
                .await
                .unwrap();
            db.execute_unprepared("PRAGMA synchronous = FULL")
                .await
                .unwrap();
            db.execute_unprepared("CREATE TABLE auth_application_clock_sidecar_binding (id INTEGER PRIMARY KEY, binding_id TEXT NOT NULL)").await.unwrap();
            db.execute_unprepared("INSERT INTO auth_application_clock_sidecar_binding VALUES (1, 'f04286fc-6b01-4c91-b79d-0b987cbb6a02')").await.unwrap();
        }
        source
            .execute_unprepared("CREATE TABLE domain_value (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        let store = LateClockStore {
            db: independent.clone(),
            source_backend: DbBackend::Sqlite,
            sqlite_binding: Some("f04286fc-6b01-4c91-b79d-0b987cbb6a02".into()),
            postgres_identity: None,
        };
        assert!(ensure_legacy_allowed(&source).await.is_err());
        let tx = source.begin().await.unwrap();
        tx.execute_unprepared("INSERT INTO domain_value VALUES (1)")
            .await
            .unwrap();
        let sample = observe_durably(&tx, &store, &ClockGuard::new())
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        let floor = read_floor(&independent, false).await.unwrap();
        assert_eq!(floor.host_ms, sample.host_after.timestamp_millis());
        assert_eq!(floor.database_ms, sample.database_now.timestamp_millis());
        assert_eq!(read_floor(&source, false).await.unwrap().host_ms, 0);
        independent
            .execute_unprepared("PRAGMA journal_mode = MEMORY")
            .await
            .unwrap();
        assert!(
            observe_durably(&source, &store, &ClockGuard::new())
                .await
                .is_err()
        );
        independent
            .execute_unprepared("PRAGMA journal_mode = DELETE")
            .await
            .unwrap();
        assert!(
            observe_durably(&source, &store, &ClockGuard::new())
                .await
                .is_ok()
        );
        let before = read_floor(&independent, false).await.unwrap();
        source
            .execute_unprepared("UPDATE auth_application_clock SET database_ms = 9000000000000")
            .await
            .unwrap();
        let source_fault = ClockGuard::new();
        assert!(
            observe_durably(&source, &store, &source_fault)
                .await
                .is_err()
        );
        assert!(source_fault.faulted());
        assert_eq!(
            read_floor(&independent, false).await.unwrap().database_ms,
            before.database_ms
        );
        source
            .execute_unprepared("UPDATE auth_application_clock SET database_ms = 0")
            .await
            .unwrap();
        independent.execute_unprepared("UPDATE auth_application_clock_sidecar_binding SET binding_id = 'f04286fc-6b01-4c91-b79d-0b987cbb6a03'").await.unwrap();
        assert!(
            observe_durably(&source, &store, &ClockGuard::new())
                .await
                .is_err()
        );
        independent.execute_unprepared("UPDATE auth_application_clock_sidecar_binding SET binding_id = 'f04286fc-6b01-4c91-b79d-0b987cbb6a02'").await.unwrap();
        independent
            .execute_unprepared(
                "UPDATE auth_application_clock SET database_ms = database_ms + 60000",
            )
            .await
            .unwrap();
        let restarted = ClockGuard::new();
        assert!(observe_durably(&source, &store, &restarted).await.is_err());
        assert!(restarted.faulted());
    }

    #[test]
    fn uncertain_clock_commit_fences_process() {
        let clock = ClockGuard::new();
        let confirmed = ClockCommit::new(&clock);
        let confirmed_owner = CommitOwner(Arc::clone(&confirmed));
        confirmed.begin();
        confirmed.confirmed();
        drop(confirmed_owner);
        assert!(!clock.faulted());
        let pending = ClockCommit::new(&clock);
        let owner = CommitOwner(Arc::clone(&pending));
        pending.begin();
        drop(owner);
        assert!(clock.faulted());
    }

    #[tokio::test]
    async fn commit_owner_can_confirm_after_the_waiter_is_dropped() {
        let clock = ClockGuard::new();
        let commit = ClockCommit::new(&clock);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        let mut observation = Box::pin(bounded_observation(
            &clock,
            settle_clock_commit(&commit, async move {
                started_tx.send(()).unwrap();
                finish_rx.await.unwrap();
                Ok(())
            }),
            Some(&commit),
        ));
        tokio::select! {
            result = &mut observation => panic!("commit finished early: {result:?}"),
            result = started_rx => result.unwrap(),
        }
        drop(observation);
        assert!(!clock.faulted());
        finish_tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_millis(500), async {
            while commit.in_flight.load(Ordering::Relaxed) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(!clock.faulted());
    }

    #[test]
    fn explicit_database_commit_failure_fences_before_drop() {
        let clock = ClockGuard::new();
        let commit = ClockCommit::new(&clock);
        commit.begin();
        commit.fence("database_commit_error");
        assert!(clock.faulted());
        assert!(!commit.in_flight.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn observation_uses_transaction_clock_and_refuses_a_latched_guard() {
        use sea_orm::TransactionTrait;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        let clock = ClockGuard::new();
        let sample = observe(&tx, &clock).await.unwrap();
        assert!(sample.host_before <= sample.host_after);
        assert!(sample.database_now >= sample.host_before - chrono::Duration::milliseconds(500));
        assert!(sample.database_now <= sample.host_after + chrono::Duration::milliseconds(500));
        clock.trip();
        assert!(observe(&tx, &clock).await.is_err());
        tx.rollback().await.unwrap();
    }
}

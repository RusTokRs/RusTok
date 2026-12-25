//! Supervised PostgreSQL fixtures with exclusive acquisition and cleanup.
//!
//! Call only against an explicitly disposable PostgreSQL test server. A live
//! Tokio runtime is necessary for asynchronous cleanup after cancellation.

use crate::db::{
    connect_postgres, create_postgres_database_with_template, drop_postgres_database_if_exists,
    postgres_connect_options, postgres_database_url,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, DbErr, Statement,
};
use std::{
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    process::Command,
    sync::{RwLock, oneshot},
    task::JoinError,
};

mod child;
use child::ChildRegistry;
pub use child::{PostgresChild, PostgresExternalCompletion};

// CREATE is not interrupted merely because the caller cancels. A separate
// supervisor budget prevents indefinitely blocked acquisition. A timed-out
// CREATE is ambiguous, not a confirmed acquisition or proof of absence.
const CREATE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum FixtureFailure<E> {
    ConnectAdmin(DbErr),
    Create(DbErr),
    /// The supervisor did not receive a CREATE result within its budget.
    /// The name is not added to confirmed ownership; inspect it manually
    /// on the disposable target rather than force-dropping it.
    CreateTimedOut,
    ConnectDatabase(DbErr),
    Work(E),
    Worker(JoinError),
    Cancelled,
    Supervisor(oneshot::error::RecvError),
}

#[derive(Debug)]
pub enum CleanupFailure {
    /// The fixture database is retained when child termination is uncertain.
    ReapChild(std::io::Error),
    /// A trusted process-tree owner did not provide successful completion evidence.
    UnconfirmedDescendantCompletion,
    /// Opaque owner-managed runtime did not establish that all work settled.
    UnconfirmedExternalCompletion,
    CloseDatabase(DbErr),
    DropDatabase(DbErr),
    CloseAdmin(DbErr),
}

/// Both the primary failure and any cleanup failures are retained. The name
/// is safe to use for operator recovery, but does not on its own prove ownership.
pub struct PostgresFixtureError<E> {
    pub database_name: String,
    pub primary: Option<FixtureFailure<E>>,
    pub cleanup: Vec<CleanupFailure>,
}

fn child_reap_failed(cleanup: &[CleanupFailure]) -> bool {
    cleanup.iter().any(|failure| {
        matches!(
            failure,
            CleanupFailure::ReapChild(_)
                | CleanupFailure::UnconfirmedDescendantCompletion
                | CleanupFailure::UnconfirmedExternalCompletion
        )
    })
}

fn fixture_stage<E>(primary: &Option<FixtureFailure<E>>) -> &'static str {
    match primary {
        Some(FixtureFailure::ConnectAdmin(_)) => "admin connection failed",
        Some(FixtureFailure::Create(_)) => "exclusive creation failed",
        Some(FixtureFailure::CreateTimedOut) => {
            "exclusive creation timed out; database outcome uncertain"
        }
        Some(FixtureFailure::ConnectDatabase(_)) => "fixture connection failed",
        Some(FixtureFailure::Work(_)) => "fixture operation failed",
        Some(FixtureFailure::Worker(_)) => "fixture task failed",
        Some(FixtureFailure::Cancelled) => "fixture cancelled",
        Some(FixtureFailure::Supervisor(_)) => "fixture supervisor stopped unexpectedly",
        None => "fixture cleanup failed",
    }
}

impl<E> fmt::Display for PostgresFixtureError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {}; {} cleanup failure(s)",
            self.database_name,
            fixture_stage(&self.primary),
            self.cleanup.len()
        )?;
        if child_reap_failed(&self.cleanup) {
            write!(f, "; child termination unconfirmed; database retained")?;
        }
        Ok(())
    }
}

// Test runners often render an unwrap error using Debug. Preserve typed
// failures for deliberate inspection without dumping driver or work payloads.
impl<E> fmt::Debug for PostgresFixtureError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresFixtureError")
            .field("database_name", &self.database_name)
            .field("stage", &fixture_stage(&self.primary))
            .field("cleanup_failures", &self.cleanup.len())
            .field(
                "database_retained_after_child_failure",
                &child_reap_failed(&self.cleanup),
            )
            .finish()
    }
}

impl<E> std::error::Error for PostgresFixtureError<E> {}

/// A cleanup failure associated with the database whose resource failed to
/// settle, or with the shared admin connection/direct-child registry.
#[derive(Debug)]
pub struct GroupCleanupFailure {
    pub database_name: Option<String>,
    pub failure: CleanupFailure,
}

/// Errors for a group of databases acquired together. Requested names alone
/// are not proof of ownership. Confirmed names describe successful CREATEs
/// during this invocation, not databases that necessarily still exist. When
/// the supervisor itself fails, lack of confirmed names is not proof of absence.
pub struct PostgresFixtureGroupError<E> {
    pub requested_names: Vec<String>,
    pub confirmed_names: Vec<String>,
    pub failed_database: Option<String>,
    pub primary: Option<FixtureFailure<E>>,
    pub cleanup: Vec<GroupCleanupFailure>,
}

impl<E> PostgresFixtureGroupError<E> {
    fn into_single(self, name: &str) -> PostgresFixtureError<E> {
        PostgresFixtureError {
            database_name: name.to_owned(),
            primary: self.primary,
            cleanup: self
                .cleanup
                .into_iter()
                .map(|failure| failure.failure)
                .collect(),
        }
    }

    fn child_reap_failed(&self) -> bool {
        self.cleanup.iter().any(|entry| {
            matches!(
                &entry.failure,
                CleanupFailure::ReapChild(_)
                    | CleanupFailure::UnconfirmedDescendantCompletion
                    | CleanupFailure::UnconfirmedExternalCompletion
            )
        })
    }
}

impl<E> fmt::Display for PostgresFixtureGroupError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "fixtures {:?}; confirmed creation {:?}: {}; {} cleanup failure(s)",
            self.requested_names,
            self.confirmed_names,
            fixture_stage(&self.primary),
            self.cleanup.len()
        )?;
        if let Some(name) = &self.failed_database {
            write!(f, "; failed acquisition for {name}")?;
        }
        if self.child_reap_failed() {
            write!(
                f,
                "; child termination unconfirmed; confirmed databases retained"
            )?;
        }
        Ok(())
    }
}

impl<E> fmt::Debug for PostgresFixtureGroupError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresFixtureGroupError")
            .field("requested_names", &self.requested_names)
            .field("confirmed_names", &self.confirmed_names)
            .field("failed_database", &self.failed_database)
            .field("stage", &fixture_stage(&self.primary))
            .field("cleanup_failures", &self.cleanup.len())
            .field(
                "databases_retained_after_child_failure",
                &self.child_reap_failed(),
            )
            .finish()
    }
}

impl<E> std::error::Error for PostgresFixtureGroupError<E> {}

fn finish_group_fixture<R, E>(
    requested_names: Vec<String>,
    confirmed_names: Vec<String>,
    failed_database: Option<String>,
    outcome: Result<R, FixtureFailure<E>>,
    cleanup: Vec<GroupCleanupFailure>,
) -> Result<R, PostgresFixtureGroupError<E>> {
    match outcome {
        Ok(value) if cleanup.is_empty() => Ok(value),
        outcome => Err(PostgresFixtureGroupError {
            requested_names,
            confirmed_names,
            failed_database,
            primary: outcome.err(),
            cleanup,
        }),
    }
}

async fn close_connection(db: DatabaseConnection) -> Result<(), DbErr> {
    tokio::time::timeout(Duration::from_secs(5), db.close())
        .await
        .map_err(|_| DbErr::Custom("timed out closing fixture connection".into()))?
}

// Keep pool admission live through opening, registering and checking
// identity. Cleanup takes the exclusive side before draining pools, so an
// escaped clone cannot connect to a later database with the same name.
struct PoolRegistry {
    open: RwLock<bool>,
    pools: Mutex<Vec<DatabaseConnection>>,
}

impl PoolRegistry {
    fn new(primary: DatabaseConnection) -> Self {
        Self {
            open: RwLock::new(true),
            pools: Mutex::new(vec![primary]),
        }
    }

    async fn connect(
        &self,
        options: ConnectOptions,
        expected_name: &str,
    ) -> Result<DatabaseConnection, DbErr> {
        let open = self.open.read().await;
        if !*open {
            return Err(DbErr::Custom(
                "PostgreSQL fixture pool admission is closed".into(),
            ));
        }
        let db = Database::connect(options).await?;
        // Register before another cancellable operation. The supervisor owns
        // the pool even if identity verification fails or is cancelled.
        self.pools.lock().unwrap().push(db.clone());
        verify_database_identity(&db, expected_name).await?;
        drop(open);
        Ok(db)
    }

    async fn seal(&self) -> Vec<DatabaseConnection> {
        let mut open = self.open.write().await;
        *open = false;
        std::mem::take(&mut *self.pools.lock().unwrap())
    }
}

async fn verify_database_identity(
    db: &DatabaseConnection,
    expected_name: &str,
) -> Result<(), DbErr> {
    let row = tokio::time::timeout(
        Duration::from_secs(5),
        db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT pg_catalog.current_database()::text = $1 AS matches",
            [expected_name.to_owned().into()],
        )),
    )
    .await
    .map_err(|_| DbErr::Custom("PostgreSQL fixture identity query timed out".into()))??
    .ok_or_else(|| DbErr::Custom("PostgreSQL fixture identity query returned no row".into()))?;
    if !row.try_get::<bool>("", "matches")? {
        return Err(DbErr::Custom(
            "connected PostgreSQL database does not match the owned fixture".into(),
        ));
    }
    Ok(())
}

/// Connections owned by one fixture database. Clones share its acquired pools;
/// all handles in a database group share the direct-child registry.
#[derive(Clone)]
pub struct PostgresDatabase {
    url: String,
    name: String,
    primary: DatabaseConnection,
    pools: Arc<PoolRegistry>,
    children: ChildRegistry,
}

impl PostgresDatabase {
    /// Returns a clone of the primary pool.
    pub fn connection(&self) -> DatabaseConnection {
        self.primary.clone()
    }

    /// Opens and registers a separate pool for multi-replica tests.
    pub async fn connect(&self) -> Result<DatabaseConnection, DbErr> {
        self.pools
            .connect(postgres_connect_options(&self.url), &self.name)
            .await
    }

    /// Opens a registered one-session pool for PostgreSQL lock witnesses.
    /// Its connection-local state (such as application_name) is not shared
    /// with the primary pool or other worker sessions.
    pub async fn connect_single_session(&self) -> Result<DatabaseConnection, DbErr> {
        let mut options = postgres_connect_options(&self.url);
        options.max_connections(1).min_connections(1);
        self.pools.connect(options, &self.name).await
    }

    /// For tests that need independent client processes; keep this URL private.
    /// Spawn direct client processes using [Self::spawn_child] so ownership
    /// survives cancellation of the worker.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Spawn and register a direct child before any cancellable wait.
    /// The supervisor terminates and reaps remaining children before pool
    /// cleanup and deletion of any database in the group. Detached descendants are not supported.
    pub fn spawn_child(&self, command: &mut Command) -> std::io::Result<PostgresChild> {
        self.children.spawn(command)
    }

    /// Register a trusted test process that internally owns descendant work.
    /// The caller must confirm its successful exit and owner-specific
    /// completion evidence. If it fails, times out, is cancelled, or lacks
    /// confirmation, the supervisor reaps the direct child but retains all
    /// acquired databases. This does not kill or enumerate grandchildren.
    pub fn spawn_child_with_completion_contract(
        &self,
        command: &mut Command,
    ) -> std::io::Result<PostgresChild> {
        self.children.spawn_with_completion_contract(command)
    }

    /// Before entering opaque owner-managed runtime work, register a
    /// completion obligation. Confirm only after its explicit shutdown/drain
    /// evidence. Unconfirmed work retains all acquired databases on failure or
    /// cancellation; no arbitrary external process is signalled by this guard.
    /// Panics if fixture cleanup has already sealed admission. Use the
    /// fallible form when an expired fixture handle is a tested condition.
    pub fn require_external_completion(&self) -> PostgresExternalCompletion {
        self.try_require_external_completion()
            .expect("PostgreSQL fixture external completion admission is closed")
    }

    /// Fallible registration; rejects expired fixture handles before the
    /// caller enters opaque runtime work.
    pub fn try_require_external_completion(&self) -> std::io::Result<PostgresExternalCompletion> {
        self.children.require_external_completion()
    }
}

/// Run work against a freshly and exclusively created named database.
///
/// The supervisor owns creation and cleanup, so a cancelled caller cannot
/// drop ownership information while creation is outstanding. A CREATE
/// without a successful response within the supervisor's 30-second budget
/// is uncertain; it is not added to confirmed ownership or force-dropped.
/// After acknowledged creation,
/// cancellation aborts and joins the work, reaps registered direct children,
/// then closes the primary and replica pools and force-drops only the database
/// this invocation created. A panic in work becomes a typed join failure;
/// both errors are preserved if cleanup also fails. The caller must not start
/// detached work or retain connections beyond the fixture. Forced drop handles
/// connections still attached to the exclusively owned database. If child
/// termination cannot be confirmed, the owned database is retained and
/// a typed cleanup failure is reported rather than racing a live process.
///
/// If the entire process or Tokio runtime stops, asynchronous cleanup is not
/// guaranteed. Never treat a pre-existing database as owned or delete it.
pub async fn with_postgres_database<F, Fut, R, E>(
    admin_url: &str,
    database_name: &str,
    work: F,
) -> Result<R, PostgresFixtureError<E>>
where
    F: FnOnce(PostgresDatabase) -> Fut + Send + 'static,
    Fut: Future<Output = Result<R, E>> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    with_postgres_databases(admin_url, [database_name], move |[database]| work(database))
        .await
        .map_err(|error| error.into_single(database_name))
}

/// Acquire distinct named databases on the same explicitly disposable server
/// before invoking a single worker. All registered pools and direct children
/// belong to that worker: abort and join it, reap every child, then close pools
/// and drop only databases whose exclusive CREATE succeeded. If any child
/// cannot be reaped, retain all confirmed databases rather than racing it.
///
/// Names must be nonempty as a group, unique and valid identifiers. Partial
/// acquisition failure never drops the colliding database and rolls back
/// earlier confirmed acquisitions. Caller cancellation does not interrupt a
/// pending CREATE; the supervisor waits up to its 30-second budget and
/// retains an uncertain name for operator inspection. Do not nest independent supervisors when
/// work or child processes span databases; use this group instead.
/// Whole-runtime shutdown still cannot guarantee asynchronous cleanup.
pub async fn with_postgres_databases<const N: usize, F, Fut, R, E>(
    admin_url: &str,
    database_names: [&str; N],
    work: F,
) -> Result<R, PostgresFixtureGroupError<E>>
where
    F: FnOnce([PostgresDatabase; N]) -> Fut + Send + 'static,
    Fut: Future<Output = Result<R, E>> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    with_postgres_databases_using_template(admin_url, database_names, false, work).await
}

/// Like [with_postgres_databases], but acquire every database from PostgreSQL's
/// pristine `template0`. Use this for migration comparisons that must exclude
/// administrator additions to the default template. Acquisition, cancellation,
/// child ownership and cleanup have the identical supervisor contract.
pub async fn with_postgres_databases_from_template0<const N: usize, F, Fut, R, E>(
    admin_url: &str,
    database_names: [&str; N],
    work: F,
) -> Result<R, PostgresFixtureGroupError<E>>
where
    F: FnOnce([PostgresDatabase; N]) -> Fut + Send + 'static,
    Fut: Future<Output = Result<R, E>> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    with_postgres_databases_using_template(admin_url, database_names, true, work).await
}

async fn with_postgres_databases_using_template<const N: usize, F, Fut, R, E>(
    admin_url: &str,
    database_names: [&str; N],
    template0: bool,
    work: F,
) -> Result<R, PostgresFixtureGroupError<E>>
where
    F: FnOnce([PostgresDatabase; N]) -> Fut + Send + 'static,
    Fut: Future<Output = Result<R, E>> + Send + 'static,
    R: Send + 'static,
    E: Send + 'static,
{
    // Validate the complete request before external work. Duplicate requested
    // names are a caller error, not a reason to create and then drop a database.
    assert!(N > 0, "PostgreSQL fixture group must contain a database");
    let requested_names: Vec<_> = database_names.iter().map(|name| name.to_string()).collect();
    let targets: Vec<_> = requested_names
        .iter()
        .map(|name| (name.clone(), postgres_database_url(admin_url, name)))
        .collect();
    let unique: std::collections::HashSet<_> = requested_names.iter().collect();
    assert_eq!(
        unique.len(),
        N,
        "PostgreSQL fixture group names must be distinct"
    );

    let supervisor_names = requested_names.clone();
    let admin_url = admin_url.to_owned();
    let (mut reply, result) = oneshot::channel();

    let _supervisor = tokio::spawn(async move {
        if reply.is_closed() {
            return;
        }
        let mut confirmed_names = Vec::new();
        let mut failed_database = None;
        let mut named_cleanup = Vec::new();
        let outcome =
            async {
                let admin = connect_postgres(&admin_url)
                    .await
                    .map_err(FixtureFailure::ConnectAdmin)?;
                let children = ChildRegistry::default();
                let mut pool_registries = Vec::new();
                let outcome = async {
                let mut databases = Vec::with_capacity(N);
                for (name, target_url) in targets {
                    if reply.is_closed() {
                        return Err(FixtureFailure::Cancelled);
                    }
                    // Caller cancellation must not abandon ownership while
                    // CREATE is in flight. Bound the supervisor's own wait;
                    // an uncertain result never enters confirmed ownership.
                    match tokio::time::timeout(
                        CREATE_TIMEOUT,
                        create_postgres_database_with_template(&admin, &name, template0),
                    ).await {
                        Ok(Ok(())) => confirmed_names.push(name.clone()),
                        Ok(Err(error)) => {
                            failed_database = Some(name);
                            return Err(FixtureFailure::Create(error));
                        }
                        Err(_) => {
                            failed_database = Some(name);
                            return Err(FixtureFailure::CreateTimedOut);
                        }
                    }
                    if reply.is_closed() {
                        return Err(FixtureFailure::Cancelled);
                    }
                    let db = match connect_postgres(&target_url).await {
                        Ok(db) => db,
                        Err(error) => {
                            failed_database = Some(name);
                            return Err(FixtureFailure::ConnectDatabase(error));
                        }
                    };
                    // Register the pool even if cancellation occurred during connect.
                    let pools = Arc::new(PoolRegistry::new(db.clone()));
                    pool_registries.push((name.clone(), Arc::clone(&pools)));
                    if let Err(error) = verify_database_identity(&db, &name).await {
                        failed_database = Some(name);
                        return Err(FixtureFailure::ConnectDatabase(error));
                    }
                    databases.push(PostgresDatabase {
                        url: target_url,
                        name,
                        primary: db,
                        pools,
                        children: children.clone(),
                    });
                }
                if reply.is_closed() {
                    return Err(FixtureFailure::Cancelled);
                }

                // Construct work inside the worker so a synchronous FnOnce panic
                // also reaches supervisor cleanup. Successful acquisition above
                // creates exactly one handle for each requested name.
                let mut worker = tokio::spawn(async move {
                    let databases: [PostgresDatabase; N] =
                        databases.try_into().unwrap_or_else(|_| {
                            unreachable!("one fixture handle per requested database")
                        });
                    work(databases).await
                });
                tokio::select! {
                    result = &mut worker => match result {
                        Ok(result) => result.map_err(FixtureFailure::Work),
                        Err(error) => Err(FixtureFailure::Worker(error)),
                    },
                    () = reply.closed() => {
                        worker.abort();
                        match worker.await {
                            Err(error) if error.is_cancelled() => Err(FixtureFailure::Cancelled),
                            Err(error) => Err(FixtureFailure::Worker(error)),
                            Ok(result) => result.map_err(FixtureFailure::Work),
                        }
                    }
                }
            }
            .await;

                // No child from any database may race with pool close or deletion
                // of any other database in the group.
                let mut sealed_pools = Vec::with_capacity(pool_registries.len());
                for (name, registry) in pool_registries {
                    sealed_pools.push((name, registry.seal().await));
                }
                let mut cleanup = Vec::new();
                cleanup.extend(children.reap_all().await);
                for (name, pools) in sealed_pools {
                    for pool in pools {
                        if let Err(error) = close_connection(pool).await {
                            named_cleanup.push(GroupCleanupFailure {
                                database_name: Some(name.clone()),
                                failure: CleanupFailure::CloseDatabase(error),
                            });
                        }
                    }
                }

                if !child_reap_failed(&cleanup) {
                    for name in confirmed_names.iter().rev().cloned() {
                        let failure = match tokio::time::timeout(
                            Duration::from_secs(10),
                            drop_postgres_database_if_exists(&admin, &name),
                        )
                        .await
                        {
                            Ok(Ok(())) => None,
                            Ok(Err(error)) => Some(CleanupFailure::DropDatabase(error)),
                            Err(_) => Some(CleanupFailure::DropDatabase(DbErr::Custom(
                                "fixture drop timed out; database outcome is uncertain".into(),
                            ))),
                        };
                        if let Some(failure) = failure {
                            named_cleanup.push(GroupCleanupFailure {
                                database_name: Some(name),
                                failure,
                            });
                        }
                    }
                }
                // Unscoped child failures precede per-database cleanup failures.
                let database_cleanup = std::mem::take(&mut named_cleanup);
                named_cleanup = cleanup
                    .into_iter()
                    .map(|failure| GroupCleanupFailure {
                        database_name: None,
                        failure,
                    })
                    .chain(database_cleanup)
                    .collect();
                if let Err(error) = close_connection(admin).await {
                    named_cleanup.push(GroupCleanupFailure {
                        database_name: None,
                        failure: CleanupFailure::CloseAdmin(error),
                    });
                }
                outcome
            }
            .await;

        let final_result = finish_group_fixture(
            supervisor_names,
            confirmed_names,
            failed_database,
            outcome,
            named_cleanup,
        );
        if let Err(Err(error)) = reply.send(final_result)
            && (!error.cleanup.is_empty()
                || matches!(
                    &error.primary,
                    Some(FixtureFailure::Create(_) | FixtureFailure::CreateTimedOut)
                ))
        {
            tracing::error!(
                error = %error,
                "Inspect fixture ownership and cleanup before recovery"
            );
        }
    });

    result.await.unwrap_or_else(|error| {
        Err(PostgresFixtureGroupError {
            requested_names,
            confirmed_names: Vec::new(),
            failed_database: None,
            primary: Some(FixtureFailure::Supervisor(error)),
            cleanup: Vec::new(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish_fixture<R, E>(
        name: &str,
        outcome: Result<R, FixtureFailure<E>>,
        cleanup: Vec<CleanupFailure>,
    ) -> Result<R, PostgresFixtureError<E>> {
        finish_group_fixture(
            vec![name.to_owned()],
            vec![name.to_owned()],
            None,
            outcome,
            cleanup
                .into_iter()
                .map(|failure| GroupCleanupFailure {
                    database_name: Some(name.to_owned()),
                    failure,
                })
                .collect(),
        )
        .map_err(|error| error.into_single(name))
    }

    #[tokio::test]
    #[should_panic(expected = "PostgreSQL fixture group names must be distinct")]
    async fn group_rejects_duplicate_names_before_acquisition() {
        with_postgres_databases(
            "postgres://127.0.0.1/postgres",
            ["duplicate", "duplicate"],
            |_| async { Ok::<_, ()>(()) },
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    #[should_panic(expected = "PostgreSQL fixture group must contain a database")]
    async fn group_rejects_empty_request_before_acquisition() {
        with_postgres_databases("postgres://127.0.0.1/postgres", [], |_| async {
            Ok::<_, ()>(())
        })
        .await
        .unwrap();
    }

    #[test]
    fn group_error_names_failed_acquisition_and_only_confirmed_databases_without_payloads() {
        let error = finish_group_fixture::<(), ()>(
            vec!["owned".into(), "foreign".into()],
            vec!["owned".into()],
            Some("foreign".into()),
            Err(FixtureFailure::Create(DbErr::Custom(
                "SYNTHETIC_SECRET".into(),
            ))),
            vec![GroupCleanupFailure {
                database_name: Some("owned".into()),
                failure: CleanupFailure::DropDatabase(DbErr::Custom("SYNTHETIC_SECRET".into())),
            }],
        )
        .unwrap_err();
        assert_eq!(error.confirmed_names, ["owned"]);
        assert_eq!(error.failed_database.as_deref(), Some("foreign"));
        assert_eq!(error.cleanup[0].database_name.as_deref(), Some("owned"));
        assert!(matches!(
            &error.cleanup[0].failure,
            CleanupFailure::DropDatabase(_)
        ));
        for diagnostic in [error.to_string(), format!("{error:?}")] {
            assert!(diagnostic.contains("owned") && diagnostic.contains("foreign"));
            assert!(!diagnostic.contains("SYNTHETIC_SECRET"));
        }
    }

    #[test]
    fn work_and_cleanup_failures_preserve_typed_details_without_logging_payloads() {
        let error = finish_fixture::<(), _>(
            "owned_fixture",
            Err(FixtureFailure::Work("SYNTHETIC_SECRET")),
            vec![
                CleanupFailure::CloseDatabase(DbErr::Custom("SYNTHETIC_SECRET".into())),
                CleanupFailure::DropDatabase(DbErr::Custom("SYNTHETIC_SECRET".into())),
            ],
        )
        .unwrap_err();
        assert_eq!(error.database_name, "owned_fixture");
        assert!(
            matches!(&error.primary, Some(FixtureFailure::Work(value)) if *value == "SYNTHETIC_SECRET")
        );
        assert!(matches!(
            error.cleanup.as_slice(),
            [
                CleanupFailure::CloseDatabase(_),
                CleanupFailure::DropDatabase(_)
            ]
        ));
        for diagnostic in [error.to_string(), format!("{error:?}")] {
            assert!(diagnostic.contains("owned_fixture"));
            assert!(diagnostic.contains("fixture operation failed"));
            assert!(!diagnostic.contains("SYNTHETIC_SECRET"));
        }
    }

    #[test]
    fn uncertain_child_reap_retains_database_and_primary_failure() {
        let error = finish_fixture::<(), _>(
            "owned_fixture",
            Err(FixtureFailure::Work("SYNTHETIC_SECRET")),
            vec![CleanupFailure::ReapChild(std::io::Error::other(
                "SYNTHETIC_SECRET",
            ))],
        )
        .unwrap_err();
        assert!(child_reap_failed(&error.cleanup));
        assert!(matches!(
            error.primary,
            Some(FixtureFailure::Work("SYNTHETIC_SECRET"))
        ));
        assert!(error.to_string().contains("database retained"));
        assert!(!error.to_string().contains("SYNTHETIC_SECRET"));
        assert!(!format!("{error:?}").contains("SYNTHETIC_SECRET"));
    }

    #[test]
    fn cleanup_failure_cannot_be_hidden_by_successful_work() {
        let error = finish_fixture::<_, ()>(
            "owned_fixture",
            Ok(42),
            vec![CleanupFailure::DropDatabase(DbErr::Custom(
                "drop failed".into(),
            ))],
        )
        .unwrap_err();
        assert!(error.primary.is_none());
        assert!(matches!(
            error.cleanup.as_slice(),
            [CleanupFailure::DropDatabase(_)]
        ));
        assert_eq!(
            finish_fixture::<_, ()>("owned_fixture", Ok(42), vec![]).unwrap(),
            42
        );
    }
}

use std::{fmt::Debug, future::Future, pin::Pin, time::Duration};

use rustok_core::MigrationSource;
use rustok_forum::ForumModule;
use rustok_outbox::OutboxModule;
use rustok_taxonomy::TaxonomyModule;
use rustok_test_utils::{
    postgres_fixture::{PostgresDatabase, with_postgres_databases_from_template0},
    unique_postgres_database_name,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use super::{TestResult, test_error};

const FORUM_TEST_DATABASE_ENV: &str = "RUSTOK_FORUM_TEST_DATABASE_URL";

pub struct PostgresForumTestDb {
    control: DatabaseConnection,
    database_url: String,
    pub db: DatabaseConnection,
    pub schema_name: String,
}

impl PostgresForumTestDb {
    pub async fn setup(prefix: &str) -> TestResult<Option<Self>> {
        let Some(database_url) = postgres_database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{FORUM_TEST_DATABASE_ENV} is not set to a PostgreSQL URL; skipping PostgreSQL forum regression test"
                );
            }
            return Ok(None);
        };

        let control = connect(&database_url).await?;
        let schema_name = format!(
            "rustok_forum_{}_{}",
            sanitize_identifier(prefix),
            Uuid::new_v4().simple()
        );
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let db = connect(&database_url).await?;
        set_search_path(&db, &schema_name).await?;

        let migration_result = install_forum_schema(&db).await;

        if let Err(error) = migration_result {
            drop(
                control
                    .execute_unprepared(&format!(
                        r#"DROP SCHEMA IF EXISTS "{schema_name}" CASCADE"#
                    ))
                    .await,
            );
            return Err(error.into());
        }

        Ok(Some(Self {
            control,
            database_url,
            db,
            schema_name,
        }))
    }

    pub async fn peer(&self) -> TestResult<DatabaseConnection> {
        let db = connect(&self.database_url).await?;
        set_search_path(&db, &self.schema_name).await?;
        Ok(db)
    }

    pub async fn cleanup(self) -> TestResult<()> {
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        Ok(())
    }
}

// Only the remaining legacy integration entrypoints use the old schema
// lifecycle above. New/migrated cases use the exclusive database supervisor.
// Both paths consume exactly the same Forum-owned migration bootstrap.
async fn install_forum_schema(db: &DatabaseConnection) -> Result<(), sea_orm::DbErr> {
    let manager = SchemaManager::new(db);
    db.execute_unprepared(
        r#"
        CREATE TABLE tenants (id UUID NOT NULL PRIMARY KEY);
        CREATE TABLE users (
            id UUID NOT NULL PRIMARY KEY,
            tenant_id UUID NOT NULL
        )
        "#,
    )
    .await?;
    for migration in OutboxModule.migrations() {
        migration.up(&manager).await?;
    }
    for migration in TaxonomyModule.migrations() {
        migration.up(&manager).await?;
    }
    // Shared generation prerequisite normally installed by Auth.
    flex::cache_generation::create_field_definition_cache_generation_table(&manager).await?;
    for migration in ForumModule.migrations() {
        migration.up(&manager).await?;
    }
    Ok(())
}

pub struct OwnedPostgresForumTestDb {
    owner: PostgresDatabase,
    pub db: DatabaseConnection,
}

impl OwnedPostgresForumTestDb {
    pub async fn peer(&self) -> TestResult<DatabaseConnection> {
        let db = self.owner.connect_single_session().await?;
        db.execute_unprepared("SET search_path TO public").await?;
        Ok(db)
    }
}

pub async fn with_owned_postgres_forum_db<F, Fut>(prefix: &str, work: F) -> TestResult<()>
where
    F: FnOnce(OwnedPostgresForumTestDb) -> Fut + Send + 'static,
    Fut: Future<Output = TestResult<()>> + Send + 'static,
{
    let admin_url = std::env::var(FORUM_TEST_DATABASE_ENV)
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
        .ok_or_else(|| test_error(format!(
            "{FORUM_TEST_DATABASE_ENV} must name an explicitly disposable PostgreSQL admin database"
        )))?;
    let name =
        unique_postgres_database_name(&format!("rustok_forum_{}", sanitize_identifier(prefix)));
    with_postgres_databases_from_template0(&admin_url, [&name], move |[owner]| async move {
        let db = owner.connect_single_session().await?;
        db.execute_unprepared("SET search_path TO public").await?;
        install_forum_schema(&db).await?;
        work(OwnedPostgresForumTestDb { owner, db }).await
    })
    .await?;
    Ok(())
}

/// Session identity is queried on the registered one-session pool/transaction,
/// not a global application label that another test could reuse.
pub async fn postgres_backend_pid(db: &impl ConnectionTrait) -> TestResult<i32> {
    let row = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT pg_backend_pid() AS pid".to_owned(),
        ))
        .await?
        .ok_or_else(|| test_error("missing PostgreSQL backend identity"))?;
    Ok(row.try_get("", "pid")?)
}

/// Observe PostgreSQL's actual blocker graph, rather than treating a sleep or
/// an unfinished future alone as proof of a row/advisory lock wait.
pub async fn wait_for_postgres_blocker(
    observer: &DatabaseConnection,
    blocked_pid: i32,
    blocker_pid: i32,
) -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let row = observer
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Postgres,
                    "SELECT $1 = ANY(pg_blocking_pids($2)) AS blocked",
                    [blocker_pid.into(), blocked_pid.into()],
                ))
                .await?
                .ok_or_else(|| test_error("missing PostgreSQL blocker witness"))?;
            if row.try_get::<bool>("", "blocked")? {
                return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| test_error("expected PostgreSQL session blocker was not observed"))?
}

/// Drive Forum commands on separately registered sessions behind their
/// category-tree transaction lock. All waiters must be observed before release.
/// The caller drives every command future inside the supervised worker, without
/// detached tasks. The result may retain expected typed domain rejections.
pub async fn with_forum_create_contention<const N: usize, F, Fut, T>(
    context: &OwnedPostgresForumTestDb,
    tenant_id: Uuid,
    work: F,
) -> TestResult<T>
where
    F: FnOnce([DatabaseConnection; N]) -> Fut,
    Fut: Future<Output = TestResult<T>>,
{
    assert!(N >= 2, "contention requires at least two commands");
    let lock_db = context.peer().await?;
    let lock = lock_db.begin().await?;
    lock.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
        [tenant_id.to_string().into()],
    ))
    .await?;
    let blocker = postgres_backend_pid(&lock).await?;
    let mut peers = Vec::with_capacity(N);
    let mut pids = Vec::with_capacity(N);
    for _ in 0..N {
        let peer = context.peer().await?;
        pids.push(postgres_backend_pid(&peer).await?);
        peers.push(peer);
    }
    assert_eq!(
        pids.iter().collect::<std::collections::HashSet<_>>().len(),
        N
    );
    assert!(!pids.contains(&blocker));
    let peers: [DatabaseConnection; N] = peers
        .try_into()
        .map_err(|_| test_error("unexpected number of registered command sessions"))?;
    let release = async {
        for pid in pids {
            wait_for_postgres_blocker(&context.db, pid, blocker).await?;
        }
        lock.rollback().await?;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        let ((), result) = tokio::try_join!(release, work(peers))?;
        Ok(result)
    })
    .await
    .map_err(|_| test_error("concurrent Forum command deadline elapsed"))?
}

/// Eight successful writes use the same physical contention witness.
pub async fn contend_forum_creates<F, Fut>(
    context: &OwnedPostgresForumTestDb,
    tenant_id: Uuid,
    work: F,
) -> TestResult<()>
where
    F: Fn(usize, DatabaseConnection) -> Fut,
    Fut: Future<Output = TestResult<()>>,
{
    with_forum_create_contention(context, tenant_id, |[a, b, c, d, e, f, g, h]| async move {
        tokio::try_join!(
            work(0, a),
            work(1, b),
            work(2, c),
            work(3, d),
            work(4, e),
            work(5, f),
            work(6, g),
            work(7, h),
        )?;
        Ok(())
    })
    .await
}

/// Drive an operation and its receipt observer within the supervised worker.
/// The database must prove the exact blocker while the operation is pending.
pub async fn assert_application_waits_while_edit_owns_revision<T: Debug>(
    mut application: Pin<&mut impl Future<Output = T>>,
    receipt: impl Future<Output = TestResult<()>>,
    observer: &DatabaseConnection,
    application_pid: i32,
    edit_pid: i32,
    label: &str,
) -> TestResult<()> {
    tokio::select! {
        completed = application.as_mut() => return Err(test_error(format!(
            "{label} moderation completed before receipt observation: {completed:?}"
        ))),
        observed = receipt => observed?,
    }
    tokio::select! {
        completed = application.as_mut() => Err(test_error(format!(
            "{label} moderation completed before the expected blocker was witnessed: {completed:?}"
        ))),
        observed = wait_for_postgres_blocker(observer, application_pid, edit_pid) => observed,
    }
}

pub async fn at_postgres_stage<T, E>(
    label: &'static str,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    let result = work.await;
    if result.is_err() {
        #[allow(clippy::print_stderr)]
        {
            eprintln!("Forum PostgreSQL contract failed during {label}");
        }
    }
    result
}

pub fn postgres_database_url() -> Option<String> {
    std::env::var(FORUM_TEST_DATABASE_ENV)
        .or_else(|_| std::env::var("DATABASE_URL"))
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
}

pub async fn execute(db: &DatabaseConnection, sql: impl AsRef<str>) -> TestResult<()> {
    db.execute_unprepared(sql.as_ref()).await?;
    Ok(())
}

pub async fn expect_rejected(
    db: &DatabaseConnection,
    sql: impl AsRef<str>,
    label: &str,
) -> TestResult<()> {
    if db.execute_unprepared(sql.as_ref()).await.is_ok() {
        return Err(test_error(format!(
            "{label} must be rejected by the PostgreSQL runtime"
        )));
    }
    Ok(())
}

/// Explicit PostgreSQL owner rejection, distinct from a generic query failure.
#[derive(Clone, Copy, Debug)]
pub enum PostgresRejection<'a> {
    ForeignKey(&'a str),
    Unique(&'a str),
    Check(&'a str),
    Trigger(&'a str),
}

impl PostgresRejection<'_> {
    fn sqlstate(self) -> &'static str {
        match self {
            Self::ForeignKey(_) => "23503",
            Self::Unique(_) => "23505",
            Self::Check(_) => "23514",
            Self::Trigger(_) => "P0001",
        }
    }
}

/// Require the exact composite foreign-key diagnosis. Generic SQL failures
/// (including missing tables/columns) are not integrity evidence.
pub async fn expect_foreign_key_rejected(
    db: &DatabaseConnection,
    sql: impl AsRef<str>,
    constraint: &str,
) -> TestResult<()> {
    expect_postgres_rejected(db, sql, PostgresRejection::ForeignKey(constraint)).await
}

/// Match a named integrity constraint or the exact owner trigger diagnosis. A trigger
/// may reject an invalid row before PostgreSQL evaluates its foreign keys.
pub async fn expect_postgres_rejected(
    db: &DatabaseConnection,
    sql: impl AsRef<str>,
    expected: PostgresRejection<'_>,
) -> TestResult<()> {
    use sea_orm::{DbErr, RuntimeErr};

    match db.execute_unprepared(sql.as_ref()).await {
        Err(
            DbErr::Exec(RuntimeErr::SqlxError(driver))
            | DbErr::Query(RuntimeErr::SqlxError(driver)),
        ) => {
            let error = driver.as_database_error();
            let exact = error.is_some_and(|error| {
                error.code().as_deref() == Some(expected.sqlstate())
                    && match expected {
                        PostgresRejection::ForeignKey(name)
                        | PostgresRejection::Unique(name)
                        | PostgresRejection::Check(name) => error.constraint() == Some(name),
                        PostgresRejection::Trigger(message) => error.message() == message,
                    }
            });
            if exact {
                Ok(())
            } else {
                Err(test_error(format!(
                    "expected PostgreSQL {expected:?}; got SQLSTATE {:?}, constraint {:?}",
                    error.and_then(|error| error.code()),
                    error.and_then(|error| error.constraint()),
                )))
            }
        }
        Err(error) => Err(error.into()),
        Ok(_) => Err(test_error(format!(
            "expected PostgreSQL {expected:?} to reject the row"
        ))),
    }
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn set_search_path(db: &DatabaseConnection, schema_name: &str) -> TestResult<()> {
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    Ok(())
}

fn sanitize_identifier(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    let normalized = normalized.trim_matches('_');
    if normalized.is_empty() {
        "test".to_string()
    } else {
        normalized.to_string()
    }
}

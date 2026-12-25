//! Database testing utilities
//!
//! Provides functions for setting up test databases with migrations.

use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, DbErr, Statement,
    TransactionTrait,
};
use std::{fmt, time::Duration};
use uuid::Uuid;

/// A database fixture stage failed. Default diagnostics never format
/// driver errors or caller-owned migration names. Inspect the typed error
/// deliberately through [Self::driver_error] when testing failure details.
pub enum DatabaseFixtureError {
    Connect(DbErr),
    PendingMigrations(DbErr),
    ApplyMigrations { pending: usize, error: DbErr },
    Begin(DbErr),
    Rollback(DbErr),
}

impl DatabaseFixtureError {
    pub fn driver_error(&self) -> &DbErr {
        match self {
            Self::Connect(error)
            | Self::PendingMigrations(error)
            | Self::ApplyMigrations { error, .. }
            | Self::Begin(error)
            | Self::Rollback(error) => error,
        }
    }
}

impl fmt::Display for DatabaseFixtureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(_) => f.write_str("Failed to connect to test database"),
            Self::PendingMigrations(_) => f.write_str("Failed to load pending migrations"),
            Self::ApplyMigrations { pending, .. } => {
                write!(f, "Failed to run pending migrations ({pending} pending)")
            }
            Self::Begin(_) => f.write_str("Failed to begin transaction"),
            Self::Rollback(_) => f.write_str("Failed to roll back transaction"),
        }
    }
}

impl fmt::Debug for DatabaseFixtureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

// Do not expose driver payloads through Error::source: callers may inspect
// driver_error explicitly, while generic error-chain formatting stays safe.
impl std::error::Error for DatabaseFixtureError {}

/// Witness a real PostgreSQL lock wait on a specific statement and blocker.
pub async fn wait_for_postgres_blocked_statement(
    observer: &DatabaseConnection,
    blocker: i32,
    statement_fragment: &str,
) {
    assert_eq!(observer.get_database_backend(), DbBackend::Postgres);
    assert!(blocker > 0, "PostgreSQL blocker PID must be positive");
    assert!(
        !statement_fragment.trim().is_empty(),
        "PostgreSQL lock witness requires a statement fragment"
    );
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            let row = observer.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid)) AND strpos(query, $2) > 0) AS blocked",
                [blocker.into(), statement_fragment.into()],
            )).await.unwrap().unwrap();
            if row.try_get::<bool>("", "blocked").unwrap() { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("expected PostgreSQL statement lock wait must be witnessed");
}

/// Minimal native prerequisite for a detached SQLite test harness without a
/// Flex migration dependency. Use the real Flex migrations when available.
pub async fn seed_sqlite_field_generation_fixture(db: &DatabaseConnection) {
    assert_eq!(db.get_database_backend(), DbBackend::Sqlite);
    let table = rustok_core::field_schema::generation::FIELD_DEFINITION_CACHE_GENERATION_TABLE;
    db.execute_unprepared(&format!(
        "CREATE TABLE IF NOT EXISTS {table} (id INTEGER PRIMARY KEY, generation BIGINT NOT NULL, updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
         INSERT INTO {table} (id, generation) VALUES (1, 0) ON CONFLICT(id) DO NOTHING"
    )).await.expect("seed detached native Flex generation fixture");
}

/// Sets up an in-memory SQLite database for testing.
///
/// This creates a fresh SQLite database in memory.
///
/// Note: this helper does **not** run migrations automatically.
/// Use `setup_test_db_with_migrations::<M>()` when schema is required.
/// The database is isolated per test.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::setup_test_db;
///
/// #[tokio::test]
/// async fn test_with_db() {
///     let db = setup_test_db().await;
///     // Use db for testing...
/// }
/// ```
pub async fn setup_test_db() -> DatabaseConnection {
    try_setup_test_db()
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

/// Fallible form of [setup_test_db] with redacted stage diagnostics and
/// explicit typed driver-error inspection.
pub async fn try_setup_test_db() -> Result<DatabaseConnection, DatabaseFixtureError> {
    // Retain the plain fixture's multi-connection API for concurrent consumers.
    // A UUID-named shared-cache memory database gives its pool one schema.
    Database::connect(in_memory_sqlite_options(5))
        .await
        .map_err(DatabaseFixtureError::Connect)
}

fn in_memory_sqlite_options(max_connections: u32) -> ConnectOptions {
    let db_url = format!(
        "sqlite:file:rustok_test_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut opts = ConnectOptions::new(db_url);
    // Migrated fixtures use one connection; plain fixtures preserve the
    // shared-cache pool for callers that need independent connections.
    opts.max_connections(max_connections)
        .min_connections(1)
        .sqlx_logging(false);
    opts
}

/// Sets up a test database with specific migrations.
///
/// This is useful when you want to test a specific module without
/// running all migrations.
///
/// # Type Parameters
///
/// * `M` - The migration type that implements `MigratorTrait`
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::db::setup_test_db_with_migrations;
/// use sea_orm::{ConnectionTrait, DbErr};
/// use sea_orm_migration::{MigrationName, MigrationTrait, MigratorTrait, SchemaManager};
///
/// struct CreateFixture;
/// impl MigrationName for CreateFixture {
///     fn name(&self) -> &str { "create_fixture" }
/// }
/// #[async_trait::async_trait]
/// impl MigrationTrait for CreateFixture {
///     async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
///         manager.get_connection().execute_unprepared(
///             "CREATE TABLE fixture (id INTEGER)"
///         ).await?;
///         Ok(())
///     }
/// }
/// struct FixtureMigrator;
/// #[async_trait::async_trait]
/// impl MigratorTrait for FixtureMigrator {
///     fn migrations() -> Vec<Box<dyn MigrationTrait>> {
///         vec![Box::new(CreateFixture)]
///     }
/// }
///
/// # fn main() {
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let db = setup_test_db_with_migrations::<FixtureMigrator>().await;
/// db.execute_unprepared("INSERT INTO fixture VALUES (1)").await.unwrap();
/// db.execute_unprepared("SELECT id FROM fixture").await.unwrap();
/// # });
/// # }
/// ```
pub async fn setup_test_db_with_migrations<M>() -> DatabaseConnection
where
    M: sea_orm_migration::MigratorTrait,
{
    try_setup_test_db_with_migrations::<M>()
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

/// Fallible migrated fixture setup. The database is returned only after all
/// pending migrations succeed; diagnostics include the stage/count, not
/// caller-owned migration names or the driver payload.
pub async fn try_setup_test_db_with_migrations<M>()
-> Result<DatabaseConnection, DatabaseFixtureError>
where
    M: sea_orm_migration::MigratorTrait,
{
    let db = Database::connect(in_memory_sqlite_options(1))
        .await
        .map_err(DatabaseFixtureError::Connect)?;
    let pending = M::get_pending_migrations(&db)
        .await
        .map_err(DatabaseFixtureError::PendingMigrations)?
        .len();
    if pending != 0 {
        M::up(&db, None)
            .await
            .map_err(|error| DatabaseFixtureError::ApplyMigrations { pending, error })?;
    }
    Ok(db)
}

/// Connects to a PostgreSQL database with bounded test-friendly timeouts.
pub async fn connect_postgres(url: &str) -> Result<DatabaseConnection, sea_orm::DbErr> {
    Database::connect(postgres_connect_options(url)).await
}

pub(crate) fn postgres_connect_options(url: &str) -> ConnectOptions {
    let mut options = ConnectOptions::new(url.to_owned());
    options
        .connect_timeout(Duration::from_secs(5))
        .acquire_timeout(Duration::from_secs(5))
        .sqlx_logging(false);
    options
}

/// Creates an isolated PostgreSQL database after validating its identifier.
pub async fn create_postgres_database(
    admin: &DatabaseConnection,
    database_name: &str,
) -> Result<(), sea_orm::DbErr> {
    create_postgres_database_with_template(admin, database_name, false).await
}

/// The template is a fixed choice, never a caller-provided SQL identifier.
pub(crate) async fn create_postgres_database_with_template(
    admin: &DatabaseConnection,
    database_name: &str,
    template0: bool,
) -> Result<(), sea_orm::DbErr> {
    assert_valid_postgres_database_name(database_name);
    let template = if template0 { " TEMPLATE template0" } else { "" };
    admin
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "CREATE DATABASE {}{template}",
                quoted_identifier(database_name)
            ),
        ))
        .await?;
    Ok(())
}

/// Force-drops an isolated PostgreSQL test database when it exists.
/// Call only after successful exclusive creation by this fixture; a name alone
/// is not evidence of ownership. Never call before creation to clear a collision.
pub async fn drop_postgres_database_if_exists(
    admin: &DatabaseConnection,
    database_name: &str,
) -> Result<(), sea_orm::DbErr> {
    assert_valid_postgres_database_name(database_name);
    admin
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                quoted_identifier(database_name)
            ),
        ))
        .await?;
    Ok(())
}

/// Replaces the database path in an admin PostgreSQL URL.
/// Removes every decoded `dbname` query override (both SQLx and libpq
/// can give it precedence over the path); preserves other connection options.
pub fn postgres_database_url(admin_url: &str, database_name: &str) -> String {
    assert_postgres_url(admin_url);
    assert_valid_postgres_database_name(database_name);
    let mut url =
        url::Url::parse(admin_url).unwrap_or_else(|_| panic!("invalid PostgreSQL fixture URL"));
    assert!(
        url.fragment().is_none(),
        "PostgreSQL fixture URL must not have a fragment"
    );
    url.set_path(&format!("/{database_name}"));
    if let Some(query) = url.query() {
        // Decode the key for comparison, not the retained values. SQLx
        // understands form encoding while libpq expects URI percent escapes;
        // rewriting a retained space as '+' can alter a connection option.
        let retained = query
            .split('&')
            .filter(|pair| {
                !url::form_urlencoded::parse(pair.as_bytes()).any(|(key, _)| key == "dbname")
            })
            .collect::<Vec<_>>()
            .join("&");
        if retained != query {
            url.set_query((!retained.is_empty()).then_some(retained.as_str()));
        }
    }
    url.into()
}

/// Generates a fresh UUID-suffixed PostgreSQL test database name.
/// Only successful exclusive creation establishes ownership.
pub fn unique_postgres_database_name(prefix: &str) -> String {
    assert_valid_postgres_database_name(prefix);
    let suffix = format!("_{}", Uuid::new_v4().simple());
    let max_prefix_len = 63 - suffix.len();
    let prefix = if prefix.len() > max_prefix_len {
        &prefix[..max_prefix_len]
    } else {
        prefix
    };
    let name = format!("{prefix}{suffix}");
    assert_valid_postgres_database_name(&name);
    name
}

/// Verifies that a test URL targets PostgreSQL.
pub fn assert_postgres_url(url: &str) {
    assert!(
        url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "PostgreSQL test URL must use postgres:// or postgresql://"
    );
}

/// Verifies that a database name is safe to embed as a quoted identifier.
pub fn assert_valid_postgres_database_name(database_name: &str) {
    let mut chars = database_name.chars();
    let Some(first) = chars.next() else {
        panic!("PostgreSQL test database name must not be empty");
    };
    assert!(
        first == '_' || first.is_ascii_alphabetic(),
        "PostgreSQL test database name must start with a letter or underscore"
    );
    assert!(
        chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric()),
        "PostgreSQL test database name may contain only letters, digits, and underscores"
    );
    assert!(
        database_name.len() <= 63,
        "PostgreSQL test database name must not exceed 63 bytes"
    );
}

/// Verifies exact relation-name absence from the PostgreSQL `public` schema.
/// Pass the raw identifier, not a pre-quoted SQL identifier. Catalog identity
/// does not fold case or depend on the caller's table privileges.
pub async fn assert_postgres_table_missing(
    db: &DatabaseConnection,
    table: &str,
) -> Result<(), sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_class AS relation
    JOIN pg_catalog.pg_namespace AS namespace ON namespace.oid = relation.relnamespace
    WHERE namespace.nspname = 'public' AND relation.relname::text = $1
) AS missing
"#,
            [table.to_owned().into()],
        ))
        .await?
        .ok_or_else(|| {
            sea_orm::DbErr::Custom(format!("table absence query for {table} returned no row"))
        })?;
    let missing: bool = row.try_get("", "missing")?;
    if !missing {
        return Err(sea_orm::DbErr::Custom(format!(
            "expected table {table} to be removed"
        )));
    }
    Ok(())
}

/// Verifies exact user-column absence from a PostgreSQL `public` relation.
/// Unlike information_schema.columns, the catalog is not filtered by the
/// observer's table/column privileges. Dropped column slots are not live.
pub async fn assert_postgres_column_missing(
    db: &DatabaseConnection,
    table: &str,
    column: &str,
) -> Result<(), sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT NOT EXISTS (
    SELECT 1 FROM pg_catalog.pg_attribute AS attribute
    JOIN pg_catalog.pg_class AS relation ON relation.oid = attribute.attrelid
    JOIN pg_catalog.pg_namespace AS namespace ON namespace.oid = relation.relnamespace
    WHERE namespace.nspname = 'public'
      AND relation.relname::text = $1
      AND attribute.attname::text = $2
      AND attribute.attnum > 0
      AND NOT attribute.attisdropped
) AS missing
"#,
            [table.to_owned().into(), column.to_owned().into()],
        ))
        .await?
        .ok_or_else(|| {
            sea_orm::DbErr::Custom(format!(
                "column absence query for {table}.{column} returned no row"
            ))
        })?;
    let missing: bool = row.try_get("", "missing")?;
    if !missing {
        return Err(sea_orm::DbErr::Custom(format!(
            "expected column {table}.{column} to be removed"
        )));
    }
    Ok(())
}

/// Verifies a PostgreSQL column's information-schema type and nullability.
pub async fn assert_postgres_column_contract(
    db: &DatabaseConnection,
    table: &str,
    column: &str,
    data_type: &str,
    nullable: bool,
) -> Result<(), sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"
SELECT data_type, is_nullable
FROM information_schema.columns
WHERE table_schema = 'public'
  AND table_name = $1
  AND column_name = $2
"#,
            [table.to_owned().into(), column.to_owned().into()],
        ))
        .await?
        .ok_or_else(|| {
            sea_orm::DbErr::Custom(format!(
                "column contract query for {table}.{column} returned no row"
            ))
        })?;
    let actual_type: String = row.try_get("", "data_type")?;
    let actual_nullable: String = row.try_get("", "is_nullable")?;
    let expected_nullable = if nullable { "YES" } else { "NO" };
    if actual_type != data_type || actual_nullable != expected_nullable {
        return Err(sea_orm::DbErr::Custom(format!(
            "column {table}.{column} expected type={data_type}, nullable={expected_nullable}; \
             got type={actual_type}, nullable={actual_nullable}"
        )));
    }
    Ok(())
}

fn quoted_identifier(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

/// Creates a test transaction that will be rolled back after the test.
///
/// This is useful for tests that should not commit changes to the database.
///
/// # Example
///
/// ```rust
/// use rustok_test_utils::db::with_test_transaction;
/// use sea_orm::ConnectionTrait;
///
/// # fn main() {
/// # tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
/// let inserted = with_test_transaction(async |txn| {
///     txn.execute_unprepared("CREATE TABLE example (id INTEGER)").await.unwrap();
///     txn.execute_unprepared("INSERT INTO example VALUES (1)")
///         .await.unwrap().rows_affected()
/// }).await;
/// assert_eq!(inserted, 1);
/// # });
/// # }
/// ```
pub async fn with_test_transaction<F, R>(f: F) -> R
where
    F: for<'a> AsyncFnOnce(&'a sea_orm::DatabaseTransaction) -> R,
{
    let db = setup_test_db().await;
    with_rollback(&db, f).await
}

/// Runs a borrowed async fixture against an existing database and explicitly
/// rolls it back before returning. Inspect subsequent owner reads on the same
/// database to prove rollback; a recorder count alone cannot establish it.
pub async fn with_rollback<F, R>(db: &DatabaseConnection, f: F) -> R
where
    F: for<'a> AsyncFnOnce(&'a sea_orm::DatabaseTransaction) -> R,
{
    try_with_rollback(db, f)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

/// Fallible rollback helper. The callback output is returned only after
/// successful explicit rollback, including when the callback returns an Err
/// as its value. If the future is cancelled or the callback unwinds, the
/// driver's transaction Drop owns rollback; do not interpret that as an
/// explicit rollback result.
pub async fn try_with_rollback<F, R>(
    db: &DatabaseConnection,
    f: F,
) -> Result<R, DatabaseFixtureError>
where
    F: for<'a> AsyncFnOnce(&'a sea_orm::DatabaseTransaction) -> R,
{
    let txn = db.begin().await.map_err(DatabaseFixtureError::Begin)?;
    let result = f(&txn).await;
    txn.rollback()
        .await
        .map_err(DatabaseFixtureError::Rollback)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_setup_test_db() {
        let db = setup_test_db().await;

        // Just verify we can connect.
        assert!(db.ping().await.is_ok());
    }
}

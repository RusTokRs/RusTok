//! Moderation-owned migration and single-session setup on the shared exclusive
//! database supervisor. The supervisor alone owns physical cleanup.

use std::{env, error::Error, future::Future};

use rustok_test_utils::{
    postgres_fixture::{PostgresDatabase, with_postgres_databases_from_template0},
    unique_postgres_database_name,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement};
use sea_orm_migration::{MigrationTrait, MigratorTrait};

const DATABASE_ENV: &str = "RUSTOK_MODERATION_TEST_DATABASE_URL";
pub type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub fn validate_admin_url(url: Option<String>) -> TestResult<String> {
    url.filter(|value| value.starts_with("postgres://") || value.starts_with("postgresql://"))
        .ok_or_else(|| {
            format!("{DATABASE_ENV} must name an explicitly disposable PostgreSQL admin database")
                .into()
        })
}

pub struct TestMigrator;

#[async_trait::async_trait]
impl MigratorTrait for TestMigrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        rustok_moderation::migrations::migrations()
    }
}

pub struct TestDatabase(PostgresDatabase);

impl TestDatabase {
    pub async fn connection(&self, application_name: &str) -> TestResult<DatabaseConnection> {
        // Preserve independent, one-session pools and connection-local labels.
        // The database is pristine and owned; do not depend on inherited paths.
        let db = self.0.connect_single_session().await?;
        db.execute_unprepared("SET search_path TO public").await?;
        let label = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT set_config('application_name', $1, false) AS label",
                [application_name.to_owned().into()],
            ))
            .await?
            .ok_or("missing PostgreSQL connection label")?
            .try_get::<String>("", "label")?;
        assert_eq!(label, application_name);
        Ok(db)
    }

    pub async fn migrate(&self) -> TestResult<()> {
        let migration = self.connection("moderation_fixture_migration").await?;
        TestMigrator::up(&migration, None).await?;
        migration.close().await?;
        Ok(())
    }
}

pub async fn with_moderation_databases<const N: usize, F, Fut>(
    prefixes: [&str; N],
    work: F,
) -> TestResult<()>
where
    F: FnOnce([TestDatabase; N]) -> Fut + Send + 'static,
    Fut: Future<Output = TestResult<()>> + Send + 'static,
{
    // Missing configuration is an error when an ignored contract is explicitly
    // executed; never silently report a skip as a passing PostgreSQL test.
    let admin_url = validate_admin_url(env::var(DATABASE_ENV).ok())?;
    let names = prefixes.map(unique_postgres_database_name);
    let requested = names.each_ref().map(String::as_str);
    with_postgres_databases_from_template0(&admin_url, requested, move |databases| {
        work(databases.map(TestDatabase))
    })
    .await?;
    Ok(())
}

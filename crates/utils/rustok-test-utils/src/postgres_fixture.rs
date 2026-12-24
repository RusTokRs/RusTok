//! Supervised PostgreSQL fixtures with exclusive acquisition and cleanup.
//!
//! Call only against an explicitly disposable PostgreSQL test server. A live
//! Tokio runtime is necessary for asynchronous cleanup after cancellation.

use crate::db::{
    connect_postgres, create_postgres_database, drop_postgres_database_if_exists,
    postgres_database_url,
};
use sea_orm::{DatabaseConnection, DbErr};
use std::{
    fmt,
    future::Future,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::oneshot, task::JoinError};

#[derive(Debug)]
pub enum FixtureFailure<E> {
    ConnectAdmin(DbErr),
    Create(DbErr),
    ConnectDatabase(DbErr),
    Work(E),
    Worker(JoinError),
    Cancelled,
    Supervisor(oneshot::error::RecvError),
}

#[derive(Debug)]
pub enum CleanupFailure {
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

impl<E> PostgresFixtureError<E> {
    fn stage(&self) -> &'static str {
        match &self.primary {
            Some(FixtureFailure::ConnectAdmin(_)) => "admin connection failed",
            Some(FixtureFailure::Create(_)) => "exclusive creation failed",
            Some(FixtureFailure::ConnectDatabase(_)) => "fixture connection failed",
            Some(FixtureFailure::Work(_)) => "fixture operation failed",
            Some(FixtureFailure::Worker(_)) => "fixture task failed",
            Some(FixtureFailure::Cancelled) => "fixture cancelled",
            Some(FixtureFailure::Supervisor(_)) => "fixture supervisor stopped unexpectedly",
            None => "fixture cleanup failed",
        }
    }
}

impl<E> fmt::Display for PostgresFixtureError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {}; {} cleanup failure(s)",
            self.database_name,
            self.stage(),
            self.cleanup.len()
        )
    }
}

// Test runners often render an unwrap error using Debug. Preserve typed
// failures for deliberate inspection without dumping driver or work payloads.
impl<E> fmt::Debug for PostgresFixtureError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresFixtureError")
            .field("database_name", &self.database_name)
            .field("stage", &self.stage())
            .field("cleanup_failures", &self.cleanup.len())
            .finish()
    }
}

impl<E> std::error::Error for PostgresFixtureError<E> {}

fn finish_fixture<R, E>(
    name: &str,
    outcome: Result<R, FixtureFailure<E>>,
    cleanup: Vec<CleanupFailure>,
) -> Result<R, PostgresFixtureError<E>> {
    match outcome {
        Ok(value) if cleanup.is_empty() => Ok(value),
        Ok(_) => Err(PostgresFixtureError {
            database_name: name.to_owned(),
            primary: None,
            cleanup,
        }),
        Err(primary) => Err(PostgresFixtureError {
            database_name: name.to_owned(),
            primary: Some(primary),
            cleanup,
        }),
    }
}

async fn close_connection(db: DatabaseConnection) -> Result<(), DbErr> {
    tokio::time::timeout(Duration::from_secs(5), db.close())
        .await
        .map_err(|_| DbErr::Custom("timed out closing fixture connection".into()))?
}

/// Connections owned by one fixture. Clones share the list of acquired pools.
#[derive(Clone)]
pub struct PostgresDatabase {
    url: String,
    primary: DatabaseConnection,
    pools: Arc<Mutex<Vec<DatabaseConnection>>>,
}

impl PostgresDatabase {
    /// Returns a clone of the primary pool.
    pub fn connection(&self) -> DatabaseConnection {
        self.primary.clone()
    }

    /// Opens and registers a separate pool for multi-replica tests.
    pub async fn connect(&self) -> Result<DatabaseConnection, DbErr> {
        let db = connect_postgres(&self.url).await?;
        self.pools.lock().unwrap().push(db.clone());
        Ok(db)
    }

    /// For tests that need independent client processes; keep this URL private.
    /// Those clients must be stopped by the work before it returns.
    pub fn url(&self) -> &str {
        &self.url
    }
}

/// Run work against a freshly and exclusively created named database.
///
/// The supervisor owns creation and cleanup, so a cancelled caller cannot
/// drop ownership information while creation is outstanding. After creation,
/// cancellation aborts and joins the work before closing the primary pool
/// and all registered replica pools, then force-dropping only the database
/// this invocation created. A panic in work becomes a typed join failure;
/// both errors are preserved if cleanup also fails. The caller must not start
/// detached work or retain connections beyond the fixture. Forced drop handles
/// connections still attached to the exclusively owned database.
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
    // Validate the identifiers before starting any external work.
    let target_url = postgres_database_url(admin_url, database_name);
    let admin_url = admin_url.to_owned();
    let name = database_name.to_owned();
    let (mut reply, result) = oneshot::channel();

    let _supervisor = tokio::spawn(async move {
        let mut cleanup = Vec::new();
        let outcome = async {
            let admin = connect_postgres(&admin_url)
                .await
                .map_err(FixtureFailure::ConnectAdmin)?;

            // Ownership starts only after successful exclusive CREATE.
            // Never issue a DROP for a failed or uncertain creation.
            let outcome = match create_postgres_database(&admin, &name).await {
                Err(error) => Err(FixtureFailure::Create(error)),
                Ok(()) => {
                    let outcome = if reply.is_closed() {
                        Err(FixtureFailure::Cancelled)
                    } else {
                        match connect_postgres(&target_url).await {
                            Err(error) => Err(FixtureFailure::ConnectDatabase(error)),
                            Ok(db) if reply.is_closed() => {
                                // The caller may have gone away while the primary
                                // connection was being established. Do not invoke work.
                                if let Err(error) = close_connection(db).await {
                                    cleanup.push(CleanupFailure::CloseDatabase(error));
                                }
                                Err(FixtureFailure::Cancelled)
                            }
                            Ok(db) => {
                                let pools = Arc::new(Mutex::new(vec![db.clone()]));
                                let database = PostgresDatabase {
                                    url: target_url,
                                    primary: db,
                                    pools: Arc::clone(&pools),
                                };
                                // Construct the future *inside* the worker so even a
                                // synchronous panic in FnOnce cannot bypass cleanup.
                                let mut worker = tokio::spawn(async move {
                                    work(database).await
                                });
                                let result = tokio::select! {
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
                                };
                                let pools = std::mem::take(&mut *pools.lock().unwrap());
                                for pool in pools {
                                    if let Err(error) = close_connection(pool).await {
                                        cleanup.push(CleanupFailure::CloseDatabase(error));
                                    }
                                }
                                result
                            }
                        }
                    };

                    match tokio::time::timeout(
                        Duration::from_secs(10),
                        drop_postgres_database_if_exists(&admin, &name),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => cleanup.push(CleanupFailure::DropDatabase(error)),
                        Err(_) => cleanup.push(CleanupFailure::DropDatabase(DbErr::Custom(
                            "fixture drop timed out; database outcome is uncertain".into(),
                        ))),
                    }
                    outcome
                }
            };
            if let Err(error) = close_connection(admin).await {
                cleanup.push(CleanupFailure::CloseAdmin(error));
            }
            outcome
        }.await;

        let final_result = finish_fixture(&name, outcome, cleanup);

        // A caller that dropped the future cannot receive the typed error.
        // Surface possible retained resources without logging URLs or payloads.
        if let Err(Err(error)) = reply.send(final_result)
            && (!error.cleanup.is_empty()
                || matches!(&error.primary, Some(FixtureFailure::Create(_))))
        {
            eprintln!("{error}: inspect fixture ownership and cleanup before recovery");
        }
    });

    result.await.unwrap_or_else(|error| {
        Err(PostgresFixtureError {
            database_name: database_name.to_owned(),
            primary: Some(FixtureFailure::Supervisor(error)),
            cleanup: Vec::new(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

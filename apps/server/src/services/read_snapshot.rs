use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr,
    IsolationLevel, TransactionTrait,
};

/// Hold one consistent read view across a list count and its bounded page.
/// Keep writes and unrelated I/O out of the transaction.
pub(crate) async fn begin_read_snapshot(
    db: &DatabaseConnection,
) -> Result<DatabaseTransaction, DbErr> {
    match db.get_database_backend() {
        DbBackend::Sqlite => db.begin().await,
        DbBackend::Postgres | DbBackend::MySql => {
            db.begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
        }
        backend => Err(DbErr::Custom(format!(
            "paginated read snapshots are not supported on {backend:?}"
        ))),
    }
}

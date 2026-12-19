use std::time::{Duration, Instant};

use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, DbErr,
    IsolationLevel, PaginatorTrait, QuerySelect, Select, TransactionTrait,
};

use crate::models::users;

pub(crate) struct UserDirectoryPage {
    pub total: u64,
    pub rows: Vec<users::Model>,
    pub count_elapsed: Duration,
    pub page_elapsed: Duration,
}

/// Count and fetch the already authorized, filtered query in one snapshot.
/// This promises consistency within a response, not across page requests.
pub(crate) async fn load_page(
    db: &DatabaseConnection,
    query: Select<users::Entity>,
    offset: u64,
    limit: u64,
) -> Result<UserDirectoryPage, DbErr> {
    let tx = begin_directory_snapshot(db).await?;
    let page = read_page(&tx, query, offset, limit).await?;
    tx.commit().await?;
    Ok(page)
}

async fn begin_directory_snapshot(db: &DatabaseConnection) -> Result<DatabaseTransaction, DbErr> {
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
            "user directory snapshot is not supported on {backend:?}"
        ))),
    }
}

async fn read_page(
    tx: &DatabaseTransaction,
    query: Select<users::Entity>,
    offset: u64,
    limit: u64,
) -> Result<UserDirectoryPage, DbErr> {
    let started = Instant::now();
    let total = query.clone().count(tx).await?;
    let count_elapsed = started.elapsed();

    let started = Instant::now();
    // In particular, never send a saturated REST page offset to SQL.
    let rows = if offset >= total || limit == 0 {
        Vec::new()
    } else {
        query.offset(offset).limit(limit).all(tx).await?
    };
    Ok(UserDirectoryPage {
        total,
        rows,
        count_elapsed,
        page_elapsed: started.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_migrations::SqliteTestMigrator;
    use sea_orm::{
        ActiveModelTrait, ColumnTrait, ConnectOptions, Database, EntityTrait, QueryFilter,
        QueryOrder,
    };
    use sea_orm_migration::MigratorTrait;

    #[tokio::test]
    async fn directory_page_and_total_use_one_read_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("directory.sqlite");
        let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", path.display()));
        options.max_connections(1);
        let writer = Database::connect(options.clone()).await.unwrap();
        writer
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await
            .unwrap();
        SqliteTestMigrator::up(&writer, None).await.unwrap();
        let reader = Database::connect(options).await.unwrap();
        let tenant = crate::models::tenants::ActiveModel::new("Directory", "directory-snapshot")
            .insert(&writer)
            .await
            .unwrap();
        let other_tenant = crate::models::tenants::ActiveModel::new("Other", "directory-other")
            .insert(&writer)
            .await
            .unwrap();
        let original = users::ActiveModel::new(tenant.id, "before@example.test", "hash")
            .insert(&writer)
            .await
            .unwrap();
        users::ActiveModel::new(other_tenant.id, "other@example.test", "hash")
            .insert(&writer)
            .await
            .unwrap();
        let query = || {
            users::Entity::find()
                .filter(users::Column::TenantId.eq(tenant.id))
                .order_by_asc(users::Column::CreatedAt)
                .order_by_asc(users::Column::Id)
        };

        let tx = begin_directory_snapshot(&reader).await.unwrap();
        assert_eq!(query().count(&tx).await.unwrap(), 1);
        users::ActiveModel::new(tenant.id, "after@example.test", "hash")
            .insert(&writer)
            .await
            .unwrap();
        let old_page = read_page(&tx, query(), 0, 20).await.unwrap();
        assert_eq!(old_page.total, 1);
        assert_eq!(old_page.rows.len(), 1);
        assert_eq!(old_page.rows[0].id, original.id);
        tx.commit().await.unwrap();

        let current_page = load_page(&reader, query(), 1, 20).await.unwrap();
        assert_eq!(current_page.total, 2);
        assert_eq!(current_page.rows.len(), 1);
        let out_of_range = load_page(&reader, query(), u64::MAX, 20).await.unwrap();
        assert_eq!(out_of_range.total, 2);
        assert!(out_of_range.rows.is_empty());
    }
}

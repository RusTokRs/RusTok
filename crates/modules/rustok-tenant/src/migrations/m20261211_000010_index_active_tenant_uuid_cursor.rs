//! Match the normalized SQLite tenant UUID keyset on first and later pages.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseBackend;

use crate::sqlite_active_tenant_cursor::{ACTIVE_PREDICATE, UUID_KEY};

const INDEX: &str = "idx_tenants_active_uuid_cursor";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Sqlite {
            manager
                .get_connection()
                .execute_unprepared(&format!(
                    "CREATE INDEX {INDEX} ON tenants (({UUID_KEY})) WHERE {ACTIVE_PREDICATE}"
                ))
                .await?;
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DatabaseBackend::Sqlite {
            manager
                .get_connection()
                .execute_unprepared(&format!("DROP INDEX {INDEX}"))
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite_active_tenant_cursor::page_statement;
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database};
    use uuid::Uuid;

    #[tokio::test]
    async fn sqlite_active_tenant_cursor_uses_its_partial_index() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL, is_active BOOLEAN NOT NULL)",
        )
        .await
        .unwrap();
        let manager = SchemaManager::new(&db);
        Migration.up(&manager).await.unwrap();

        for cursor in [None, Some(Uuid::from_u128(1))] {
            let mut statement = page_statement(cursor, 10);
            statement.sql = format!("EXPLAIN QUERY PLAN {}", statement.sql);
            let details = db
                .query_all_raw(statement)
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.try_get::<String>("", "detail").unwrap())
                .collect::<Vec<_>>();
            assert!(
                details.iter().any(|line| line.contains(INDEX)),
                "{details:?}"
            );
            assert!(
                !details.iter().any(|line| line.contains("TEMP B-TREE")),
                "{details:?}"
            );
            if cursor.is_some() {
                assert!(
                    details.iter().any(|line| line.contains("SEARCH")),
                    "{details:?}"
                );
            }
        }

        Migration.down(&manager).await.unwrap();
    }
}

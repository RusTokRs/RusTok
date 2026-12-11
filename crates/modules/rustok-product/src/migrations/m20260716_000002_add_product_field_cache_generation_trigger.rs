use flex::cache_generation::{
    FIELD_DEFINITION_CACHE_GENERATION_TABLE, create_field_definition_cache_generation_trigger,
    drop_field_definition_cache_generation_trigger,
};
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = "product_field_definitions";
const TRIGGER: &str = "flex_product_fd_cache_generation";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // Global composition explicitly orders the shared generation prerequisite
        // first. Isolated Product migration fixtures do not own that table.
        if !manager
            .has_table(FIELD_DEFINITION_CACHE_GENERATION_TABLE)
            .await?
        {
            return Ok(());
        }
        create_field_definition_cache_generation_trigger(manager, TABLE, TRIGGER).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // SQLite can retain donor triggers after the generation table disappears.
        if !manager.has_table(TABLE).await? {
            return Ok(());
        }
        drop_field_definition_cache_generation_trigger(manager, TABLE, TRIGGER).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flex::cache_generation::create_field_definition_cache_generation_table;
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement, TransactionTrait};

    async fn generation(db: &DatabaseConnection) -> i64 {
        db.query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!(
                "SELECT generation FROM {FIELD_DEFINITION_CACHE_GENERATION_TABLE} WHERE id = 1"
            ),
        ))
        .await
        .expect("generation query")
        .expect("generation singleton")
        .try_get("", "generation")
        .expect("generation value")
    }

    #[tokio::test]
    async fn product_generation_trigger_is_replay_safe_and_transactional() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE product_field_definitions (id INTEGER PRIMARY KEY, position INTEGER NOT NULL)")
            .await
            .unwrap();
        let manager = SchemaManager::new(&db);

        Migration.up(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO product_field_definitions VALUES (1, 0)")
            .await
            .unwrap();
        assert!(
            !manager
                .has_table(FIELD_DEFINITION_CACHE_GENERATION_TABLE)
                .await
                .unwrap()
        );

        create_field_definition_cache_generation_table(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        db.execute_unprepared("UPDATE product_field_definitions SET position = 1 WHERE id = 1")
            .await
            .unwrap();
        db.execute_unprepared("INSERT INTO product_field_definitions VALUES (2, 0)")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 2);

        let txn = db.begin().await.unwrap();
        txn.execute_unprepared("DELETE FROM product_field_definitions WHERE id = 2")
            .await
            .unwrap();
        txn.rollback().await.unwrap();
        assert_eq!(generation(&db).await, 2);
        db.execute_unprepared("DELETE FROM product_field_definitions WHERE id = 2")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 3);

        Migration.down(&manager).await.unwrap();
        Migration.down(&manager).await.unwrap();
        db.execute_unprepared("DELETE FROM product_field_definitions WHERE id = 1")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 3);

        Migration.up(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO product_field_definitions VALUES (3, 0)")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 4);
    }

    #[tokio::test]
    async fn product_down_removes_triggers_even_when_generation_table_is_missing() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("CREATE TABLE product_field_definitions (id INTEGER PRIMARY KEY)")
            .await
            .unwrap();
        let manager = SchemaManager::new(&db);
        create_field_definition_cache_generation_table(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        db.execute_unprepared(&format!(
            "DROP TABLE {FIELD_DEFINITION_CACHE_GENERATION_TABLE}"
        ))
        .await
        .unwrap();

        Migration.down(&manager).await.unwrap();
        Migration.down(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO product_field_definitions VALUES (1)")
            .await
            .unwrap();
        db.execute_unprepared("UPDATE product_field_definitions SET id = 2 WHERE id = 1")
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM product_field_definitions WHERE id = 2")
            .await
            .unwrap();
    }
}

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const TABLE: &str = "topic_field_definitions";
const TRIGGER: &str = "flex_topic_fd_cache_generation";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        flex_migrations::cache_generation::create_field_definition_cache_generation_trigger(
            manager, TABLE, TRIGGER,
        )
        .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        flex_migrations::cache_generation::drop_field_definition_cache_generation_trigger(
            manager, TABLE, TRIGGER,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flex_migrations::cache_generation::{
        FIELD_DEFINITION_CACHE_GENERATION_TABLE, create_field_definition_cache_generation_table,
        create_field_definition_cache_generation_trigger,
    };
    use sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};

    async fn generation(db: &DatabaseConnection) -> i64 {
        db.query_one_raw(Statement::from_string(
            db.get_database_backend(),
            format!("SELECT generation FROM {FIELD_DEFINITION_CACHE_GENERATION_TABLE} WHERE id = 1"),
        ))
        .await
        .expect("generation query")
        .expect("generation singleton")
        .try_get("", "generation")
        .expect("generation value")
    }

    #[tokio::test]
    async fn topic_trigger_replay_and_down_preserve_other_donor_generations() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE topic_field_definitions (id INTEGER PRIMARY KEY, position INTEGER NOT NULL);
             CREATE TABLE user_field_definitions (id INTEGER PRIMARY KEY);",
        )
        .await
        .unwrap();
        let manager = SchemaManager::new(&db);
        create_field_definition_cache_generation_table(&manager)
            .await
            .unwrap();
        create_field_definition_cache_generation_trigger(
            &manager,
            "user_field_definitions",
            "flex_user_fd_cache_generation",
        )
        .await
        .unwrap();

        Migration.up(&manager).await.unwrap();
        Migration.up(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO topic_field_definitions VALUES (1, 0)")
            .await
            .unwrap();
        db.execute_unprepared("UPDATE topic_field_definitions SET position = 1 WHERE id = 1")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 2);

        Migration.down(&manager).await.unwrap();
        Migration.down(&manager).await.unwrap();
        db.execute_unprepared("DELETE FROM topic_field_definitions WHERE id = 1")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 2);
        db.execute_unprepared("INSERT INTO user_field_definitions VALUES (1)")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 3);

        Migration.up(&manager).await.unwrap();
        db.execute_unprepared("INSERT INTO topic_field_definitions VALUES (2, 0)")
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM topic_field_definitions WHERE id = 2")
            .await
            .unwrap();
        assert_eq!(generation(&db).await, 5);
    }
}

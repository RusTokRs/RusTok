use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const USER_FIELD_DEFINITIONS_TABLE: &str = "user_field_definitions";
const USER_TRIGGER: &str = "flex_user_fd_cache_generation";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        flex::cache_generation::create_field_definition_cache_generation_trigger(
            manager,
            USER_FIELD_DEFINITIONS_TABLE,
            USER_TRIGGER,
        )
        .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        flex::cache_generation::drop_field_definition_cache_generation_trigger(
            manager,
            USER_FIELD_DEFINITIONS_TABLE,
            USER_TRIGGER,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flex::cache_generation::{
        FIELD_DEFINITION_CACHE_GENERATION_TABLE, create_field_definition_cache_generation_table,
    };
    use sea_orm_migration::sea_orm::{ConnectionTrait, Database, DatabaseConnection, Statement};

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
    async fn auth_trigger_replays_and_rolls_back_preserving_shared_generation() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite connection");
        db.execute_unprepared("CREATE TABLE user_field_definitions (id INTEGER PRIMARY KEY)")
            .await
            .expect("Auth owner table");
        let manager = SchemaManager::new(&db);
        create_field_definition_cache_generation_table(&manager)
            .await
            .expect("shared generation schema");

        Migration.up(&manager).await.expect("Auth trigger");
        Migration.up(&manager).await.expect("Auth trigger replay");
        db.execute_unprepared("INSERT INTO user_field_definitions (id) VALUES (1)")
            .await
            .expect("Auth owner insert");
        assert_eq!(generation(&db).await, 1);

        Migration
            .down(&manager)
            .await
            .expect("Auth trigger removal");
        db.execute_unprepared("DELETE FROM user_field_definitions WHERE id = 1")
            .await
            .expect("Auth owner delete");
        assert_eq!(generation(&db).await, 1);

        Migration
            .up(&manager)
            .await
            .expect("Auth trigger restoration");
        db.execute_unprepared("INSERT INTO user_field_definitions (id) VALUES (2)")
            .await
            .expect("Auth owner insert after restoration");
        assert_eq!(generation(&db).await, 2);
    }
}

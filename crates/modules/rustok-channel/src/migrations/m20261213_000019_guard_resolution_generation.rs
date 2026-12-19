use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

use super::m20260716_000009_create_channel_resolution_invalidation_state::{
    CHANNEL_RESOLUTION_TABLES, install_postgres_triggers, install_sqlite_triggers,
    sqlite_trigger_name,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        match txn.get_database_backend() {
            DbBackend::Postgres => {
                // Existing statement triggers retain their identities and use
                // the replacement function without a gap in coverage.
                txn.execute_unprepared(POSTGRES_GUARD).await?;
            }
            DbBackend::Sqlite => {
                for table in CHANNEL_RESOLUTION_TABLES {
                    for (event, sql) in [
                        ("insert", "INSERT"),
                        ("update", "UPDATE"),
                        ("delete", "DELETE"),
                    ] {
                        let trigger = sqlite_trigger_name(table, event);
                        txn.execute_unprepared(&format!("DROP TRIGGER IF EXISTS {trigger}"))
                            .await?;
                        txn.execute_unprepared(&format!(
                            "CREATE TRIGGER {trigger} AFTER {sql} ON {table}
                             BEGIN
                                 UPDATE channel_resolution_invalidation_state
                                    SET generation = generation + 1,
                                        updated_at = CURRENT_TIMESTAMP
                                  WHERE scope = 'resolution'
                                    AND typeof(generation) = 'integer'
                                    AND generation >= 0 AND generation < 9223372036854775807;
                                 SELECT CASE WHEN changes() <> 1 THEN
                                     RAISE(ABORT, 'Channel resolution generation unavailable')
                                 END;
                             END"
                        ))
                        .await?;
                    }
                }
            }
            backend => {
                return Err(DbErr::Custom(format!(
                    "channel resolution generation guard does not support {backend:?}"
                )));
            }
        }
        // Never synthesize a replacement generation for a broken authority.
        // A repair must be explicit, not an accidental migration side effect.
        let generation = crate::read_resolution_invalidation_generation(&txn)
            .await
            .map_err(|error| DbErr::Custom(error.to_string()))?;
        if generation >= i64::MAX as u64 {
            return Err(DbErr::Custom(
                "Channel resolution generation exhausted".into(),
            ));
        }
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let txn = manager.get_connection().begin().await?;
        let manager = SchemaManager::new(&txn);
        match manager.get_database_backend() {
            DbBackend::Postgres => install_postgres_triggers(&manager).await?,
            DbBackend::Sqlite => install_sqlite_triggers(&manager).await?,
            backend => {
                return Err(DbErr::Custom(format!(
                    "channel resolution generation guard does not support {backend:?}"
                )));
            }
        }
        txn.commit().await
    }
}

const POSTGRES_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION channel_bump_resolution_invalidation_generation()
RETURNS trigger AS $$
BEGIN
    UPDATE channel_resolution_invalidation_state
       SET generation = generation + 1,
           updated_at = CURRENT_TIMESTAMP
     WHERE scope = 'resolution'
       AND generation >= 0 AND generation < 9223372036854775807;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Channel resolution generation unavailable';
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{Database, DatabaseConnection, Statement};

    async fn row_count(db: &DatabaseConnection, table: &str) -> i64 {
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            format!("SELECT COUNT(*) AS count FROM {table}"),
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
    }

    #[tokio::test]
    async fn sqlite_guard_rejects_unversioned_mutations_and_preserves_generation() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        for table in CHANNEL_RESOLUTION_TABLES {
            db.execute_unprepared(&format!(
                "CREATE TABLE {table} (id INTEGER PRIMARY KEY, value TEXT)"
            ))
            .await
            .unwrap();
        }
        let manager = SchemaManager::new(&db);
        super::super::m20260716_000009_create_channel_resolution_invalidation_state::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();

        // A valid write still advances exactly once and rollback restores both rows.
        for table in CHANNEL_RESOLUTION_TABLES {
            db.execute_unprepared(&format!("INSERT INTO {table} VALUES (1, 'original')"))
                .await
                .unwrap();
        }
        let baseline = crate::read_resolution_invalidation_generation(&db)
            .await
            .unwrap();
        assert_eq!(baseline, CHANNEL_RESOLUTION_TABLES.len() as u64);
        let txn = db.begin().await.unwrap();
        txn.execute_unprepared("UPDATE channels SET value = 'rolled back'")
            .await
            .unwrap();
        txn.rollback().await.unwrap();
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            baseline
        );

        for damage in [
            "DELETE FROM channel_resolution_invalidation_state",
            "UPDATE channel_resolution_invalidation_state SET generation = -1",
            "UPDATE channel_resolution_invalidation_state SET generation = 9223372036854775807",
            "UPDATE channel_resolution_invalidation_state SET generation = 1.5",
        ] {
            db.execute_unprepared(damage).await.unwrap();
            for table in CHANNEL_RESOLUTION_TABLES {
                for sql in [
                    format!("INSERT INTO {table} VALUES (2, 'unversioned')"),
                    format!("UPDATE {table} SET value = 'unversioned'"),
                    format!("DELETE FROM {table}"),
                ] {
                    let error = db.execute_unprepared(&sql).await.unwrap_err();
                    assert!(
                        error
                            .to_string()
                            .contains("Channel resolution generation unavailable")
                    );
                    assert_eq!(row_count(&db, table).await, 1);
                    let value: String = db
                        .query_one_raw(Statement::from_string(
                            DbBackend::Sqlite,
                            format!("SELECT value FROM {table} WHERE id = 1"),
                        ))
                        .await
                        .unwrap()
                        .unwrap()
                        .try_get("", "value")
                        .unwrap();
                    assert_eq!(value, "original");
                }
            }
            db.execute_unprepared(&format!(
                "INSERT INTO channel_resolution_invalidation_state(scope, generation)
                 VALUES ('resolution', {baseline})
                 ON CONFLICT(scope) DO UPDATE SET generation = excluded.generation"
            ))
            .await
            .unwrap();
        }
        db.execute_unprepared("UPDATE channels SET value = 'repaired'")
            .await
            .unwrap();
        assert_eq!(
            crate::read_resolution_invalidation_generation(&db)
                .await
                .unwrap(),
            baseline + 1
        );
        Migration.down(&manager).await.unwrap();
        db.execute_unprepared("DELETE FROM channel_resolution_invalidation_state")
            .await
            .unwrap();
        db.execute_unprepared("DELETE FROM channels").await.unwrap();
        assert_eq!(row_count(&db, "channels").await, 0);
    }
}

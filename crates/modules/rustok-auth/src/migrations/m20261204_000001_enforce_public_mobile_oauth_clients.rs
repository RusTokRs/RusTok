use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

const CLEAR_UNUSED_HASHES: &str = "UPDATE oauth_apps SET client_secret_hash = NULL
     WHERE app_type = 'mobile' AND client_secret_hash IS NOT NULL";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                db.execute_unprepared(
                    "ALTER TABLE oauth_apps ADD CONSTRAINT auth_mobile_oauth_client_is_public
                     CHECK (app_type <> 'mobile' OR client_secret_hash IS NULL) NOT VALID",
                )
                .await?;
                db.execute_unprepared(CLEAR_UNUSED_HASHES).await?;
                db.execute_unprepared(
                    "ALTER TABLE oauth_apps VALIDATE CONSTRAINT auth_mobile_oauth_client_is_public",
                )
                .await?;
            }
            DatabaseBackend::Sqlite => {
                db.execute_unprepared(CLEAR_UNUSED_HASHES).await?;
                db.execute_unprepared(
                    "CREATE TRIGGER auth_mobile_oauth_public_insert
                     BEFORE INSERT ON oauth_apps
                     WHEN NEW.app_type = 'mobile' AND NEW.client_secret_hash IS NOT NULL
                     BEGIN SELECT RAISE(ABORT, 'Mobile OAuth clients are public'); END;
                     CREATE TRIGGER auth_mobile_oauth_public_update
                     BEFORE UPDATE OF app_type, client_secret_hash ON oauth_apps
                     WHEN NEW.app_type = 'mobile' AND NEW.client_secret_hash IS NOT NULL
                     BEGIN SELECT RAISE(ABORT, 'Mobile OAuth clients are public'); END;",
                )
                .await?;
            }
            _ => return Err(DbErr::Migration("unsupported mobile OAuth backend".into())),
        }
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // A downgrade removes the guard; unused legacy hashes are not restored.
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => {
                "ALTER TABLE oauth_apps DROP CONSTRAINT auth_mobile_oauth_client_is_public"
            }
            DatabaseBackend::Sqlite => {
                "DROP TRIGGER auth_mobile_oauth_public_update;
                 DROP TRIGGER auth_mobile_oauth_public_insert;"
            }
            _ => return Err(DbErr::Migration("unsupported mobile OAuth backend".into())),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{Database, Statement, TransactionTrait};

    #[tokio::test]
    async fn sqlite_removes_only_mobile_hashes_and_guards_future_writes() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE oauth_apps (app_type TEXT NOT NULL, client_secret_hash TEXT);
             INSERT INTO oauth_apps VALUES ('mobile', 'unused'), ('service', 'retained');",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();

        let rows = db
            .query_all_raw(Statement::from_string(
                DatabaseBackend::Sqlite,
                "SELECT client_secret_hash FROM oauth_apps ORDER BY app_type".to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(
            rows[0]
                .try_get::<Option<String>>("", "client_secret_hash")
                .unwrap(),
            None
        );
        assert_eq!(
            rows[1]
                .try_get::<Option<String>>("", "client_secret_hash")
                .unwrap()
                .as_deref(),
            Some("retained")
        );
        for sql in [
            "INSERT INTO oauth_apps VALUES ('mobile', 'invalid')",
            "UPDATE oauth_apps SET client_secret_hash = 'invalid' WHERE app_type = 'mobile'",
            "UPDATE oauth_apps SET app_type = 'mobile' WHERE app_type = 'service'",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        db.execute_unprepared("INSERT INTO oauth_apps VALUES ('mobile', NULL)")
            .await
            .unwrap();
    }
}

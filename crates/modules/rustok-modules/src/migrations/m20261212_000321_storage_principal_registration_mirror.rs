//! Allow an independently classified role to acquire its exact CAS registration.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const PG: &str = r#"
CREATE OR REPLACE FUNCTION module_storage_principal_purpose_mirror() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
    IF row_security_active('module_artifact_storage_principal_purposes'::regclass) THEN
        RAISE EXCEPTION 'storage principal purpose visibility incomplete' USING ERRCODE='42501';
    END IF;
    INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose)
        VALUES(NEW.identity_digest,NEW.purpose) ON CONFLICT(identity_digest) DO NOTHING;
    IF NOT EXISTS (SELECT 1 FROM module_artifact_storage_principal_purposes
        WHERE identity_digest=NEW.identity_digest AND purpose=NEW.purpose) THEN
        RAISE EXCEPTION 'storage principal purpose conflicts with permanent identity' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
"#;

const SQLITE: &str = r#"
DROP TRIGGER module_storage_principal_purpose_mirror;
CREATE TRIGGER module_storage_principal_purpose_mirror AFTER INSERT ON module_artifact_storage_principals
BEGIN
    SELECT RAISE(ABORT,'storage principal purpose conflicts with permanent identity')
        WHERE EXISTS(SELECT 1 FROM module_artifact_storage_principal_purposes
            WHERE identity_digest=NEW.identity_digest AND purpose<>NEW.purpose);
    INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose)
        SELECT NEW.identity_digest,NEW.purpose WHERE NOT EXISTS(
            SELECT 1 FROM module_artifact_storage_principal_purposes WHERE identity_digest=NEW.identity_digest);
END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        match SupportedBackend::new(manager.get_database_backend())? {
            SupportedBackend::Postgres => {
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_storage_principals IN ACCESS EXCLUSIVE MODE NOWAIT",
                )
                .await?;
                db.execute_unprepared(PG).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(SQLITE).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "storage principal registration compatibility cannot be removed safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, Statement};

    #[tokio::test]
    async fn principal_history_preclassified_registration_preserves_exact_purpose() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_artifact_storage_principals(
            principal_id TEXT PRIMARY KEY, identity_digest TEXT UNIQUE, purpose TEXT NOT NULL)",
        )
        .await
        .unwrap();
        let manager = SchemaManager::new(&db);
        super::super::m20261212_000319_storage_principal_purposes::Migration
            .up(&manager)
            .await
            .unwrap();
        Migration.up(&manager).await.unwrap();
        let generation = format!("sha256:{}", "a".repeat(64));
        let issuer = format!("sha256:{}", "b".repeat(64));
        let unknown = format!("sha256:{}", "c".repeat(64));
        for (id, purpose) in [(&generation, "generation"), (&issuer, "restore_issuer")] {
            db.execute_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                "INSERT INTO module_artifact_storage_principal_purposes VALUES (?,?)",
                vec![id.clone().into(), purpose.to_owned().into()],
            ))
            .await
            .unwrap();
        }
        for (principal, id, expected) in [
            ("generation", &generation, true),
            ("issuer", &issuer, false),
            ("unknown", &unknown, true),
            ("alias", &generation, false),
        ] {
            let result = db
                .execute_raw(Statement::from_sql_and_values(
                    db.get_database_backend(),
                    "INSERT INTO module_artifact_storage_principals VALUES (?,?,'generation')",
                    vec![principal.to_owned().into(), id.clone().into()],
                ))
                .await;
            assert_eq!(result.is_ok(), expected);
        }
        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM module_artifact_storage_principal_purposes",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), 3);
        let row = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM module_artifact_storage_principals",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.try_get::<i64>("", "count").unwrap(), 2);
        assert!(
            db.execute_unprepared(
                "UPDATE module_artifact_storage_principal_purposes SET purpose='legacy'"
            )
            .await
            .is_err()
        );
    }
}

//! One global immutable role-purpose namespace across CAS and restore.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

const PG: &str = r#"
CREATE TABLE module_artifact_storage_principal_purposes (
 identity_digest TEXT PRIMARY KEY NOT NULL CHECK(identity_digest ~ '^sha256:[0-9a-f]{64}$'),
 purpose TEXT NOT NULL CHECK(purpose IN ('legacy','generation','generation_issuer','restore_cleanup','restore_issuer'))
);
INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose)
 SELECT identity_digest,purpose FROM module_artifact_storage_principals;
CREATE FUNCTION module_storage_principal_purpose_immutable() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
 RAISE EXCEPTION 'storage principal purpose is permanent' USING ERRCODE='23514';
END $$;
CREATE TRIGGER module_storage_principal_purpose_immutable BEFORE UPDATE OR DELETE
 ON module_artifact_storage_principal_purposes FOR EACH ROW EXECUTE FUNCTION module_storage_principal_purpose_immutable();
CREATE TRIGGER module_storage_principal_purpose_no_truncate BEFORE TRUNCATE
 ON module_artifact_storage_principal_purposes FOR EACH STATEMENT EXECUTE FUNCTION module_storage_principal_purpose_immutable();
CREATE FUNCTION module_storage_principal_purpose_mirror() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
 INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose) VALUES(NEW.identity_digest,NEW.purpose);
 RETURN NEW;
END $$;
CREATE TRIGGER module_storage_principal_purpose_mirror AFTER INSERT ON module_artifact_storage_principals
 FOR EACH ROW EXECUTE FUNCTION module_storage_principal_purpose_mirror();
"#;

const SQLITE: &str = r#"
CREATE TABLE module_artifact_storage_principal_purposes (
 identity_digest TEXT PRIMARY KEY NOT NULL CHECK(typeof(identity_digest)='text' AND length(identity_digest)=71
 AND substr(identity_digest,1,7)='sha256:' AND substr(identity_digest,8) NOT GLOB '*[^0-9a-f]*'),
 purpose TEXT NOT NULL CHECK(purpose IN ('legacy','generation','generation_issuer','restore_cleanup','restore_issuer'))
) WITHOUT ROWID;
INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose)
 SELECT identity_digest,purpose FROM module_artifact_storage_principals;
CREATE TRIGGER module_storage_principal_purpose_no_replace BEFORE INSERT ON module_artifact_storage_principal_purposes
 WHEN EXISTS(SELECT 1 FROM module_artifact_storage_principal_purposes WHERE identity_digest=NEW.identity_digest)
 BEGIN SELECT RAISE(ABORT,'storage principal purpose is permanent'); END;
CREATE TRIGGER module_storage_principal_purpose_no_update BEFORE UPDATE ON module_artifact_storage_principal_purposes
 BEGIN SELECT RAISE(ABORT,'storage principal purpose is permanent'); END;
CREATE TRIGGER module_storage_principal_purpose_no_delete BEFORE DELETE ON module_artifact_storage_principal_purposes
 BEGIN SELECT RAISE(ABORT,'storage principal purpose is permanent'); END;
CREATE TRIGGER module_storage_principal_purpose_mirror AFTER INSERT ON module_artifact_storage_principals
 BEGIN INSERT INTO module_artifact_storage_principal_purposes(identity_digest,purpose) VALUES(NEW.identity_digest,NEW.purpose); END;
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
                // Prevent registration races during backfill/trigger install.
                db.execute_unprepared(
                    "LOCK TABLE module_artifact_storage_principals IN ACCESS EXCLUSIVE MODE NOWAIT",
                )
                .await?;
                let row=db.query_one_raw(sea_orm::Statement::from_string(manager.get_database_backend(),
                    "SELECT row_security_active('module_artifact_storage_principals'::regclass) AS incomplete"))
                    .await?.ok_or_else(||DbErr::Migration("principal visibility unavailable".into()))?;
                if row.try_get::<bool>("", "incomplete")? {
                    return Err(DbErr::Migration("principal visibility incomplete".into()));
                }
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
            "storage IAM purpose history cannot be discarded".into(),
        ))
    }
}

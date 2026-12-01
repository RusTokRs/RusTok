//! Old projection acknowledgements predate complete RBAC admission seals.
use crate::backend::SupportedBackend;
use sea_orm::ConnectionTrait;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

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
                    "LOCK TABLE module_artifact_admissions IN SHARE ROW EXCLUSIVE MODE NOWAIT;
                     DO $$ BEGIN
                        IF row_security_active('module_artifact_admissions'::regclass) THEN
                            RAISE EXCEPTION 'Permission registration cutover requires complete admission visibility' USING ERRCODE = '42501';
                        END IF;
                     END $$;"
                ).await?;
            }
            SupportedBackend::Sqlite => {
                db.execute_unprepared(
                    "UPDATE module_artifact_admissions SET permission_registration_status = permission_registration_status WHERE 0"
                ).await?;
            }
        }
        // Revoke only the old completion acknowledgement, not any grants,
        // active selection, revision, or original admission receipt. Replaying
        // the immutable command re-registers and checks the sealed projection.
        db.execute_unprepared(
            "UPDATE module_artifact_admissions SET permission_registration_status = 'pending'
             WHERE permission_registration_status = 'registered'",
        )
        .await?;
        let remaining = db.query_one_raw(sea_orm::Statement::from_string(
            manager.get_database_backend(),
            "SELECT count(*) AS count FROM module_artifact_admissions WHERE permission_registration_status = 'registered'",
        )).await?.ok_or_else(|| DbErr::Migration("permission registration cutover count missing".into()))?;
        if remaining.try_get::<i64>("", "count")? != 0 {
            return Err(DbErr::Migration(
                "permission registration cutover was suppressed".into(),
            ));
        }
        Ok(())
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "legacy permission registration acknowledgements cannot be restored safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DbBackend, Statement};

    #[tokio::test]
    async fn sqlite_cutover_requires_re_registration_without_rewriting_serving_state() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE module_artifact_admissions (id INTEGER PRIMARY KEY, status TEXT, revision INTEGER, permission_registration_status TEXT);
             INSERT INTO module_artifact_admissions VALUES (1,'active',7,'registered'), (2,'admitted',1,'not_required'), (3,'inactive',3,'pending')"
        ).await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        let rows = db.query_all_raw(Statement::from_string(DbBackend::Sqlite,
            "SELECT status, revision, permission_registration_status FROM module_artifact_admissions ORDER BY id"
        )).await.unwrap();
        assert_eq!(rows[0].try_get::<String>("", "status").unwrap(), "active");
        assert_eq!(rows[0].try_get::<i64>("", "revision").unwrap(), 7);
        assert_eq!(
            rows[0]
                .try_get::<String>("", "permission_registration_status")
                .unwrap(),
            "pending"
        );
        assert_eq!(
            rows[1]
                .try_get::<String>("", "permission_registration_status")
                .unwrap(),
            "not_required"
        );
        assert_eq!(
            rows[2]
                .try_get::<String>("", "permission_registration_status")
                .unwrap(),
            "pending"
        );
    }
}

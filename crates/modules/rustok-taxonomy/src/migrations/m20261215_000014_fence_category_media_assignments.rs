use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Temporary cutover fence. Legacy writers cannot detach a populated assignment
// before durable detachment exists; unprotected slots remain writable.
const POSTGRES_UP: &str = r#"
CREATE FUNCTION taxonomy_fence_category_media_assignments() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
    IF TG_OP = 'DELETE' THEN
        IF OLD.image_assignment_id IS NOT NULL OR OLD.cover_assignment_id IS NOT NULL THEN
            RAISE EXCEPTION 'Category Media assignment requires coordinated detachment';
        END IF;
        RETURN OLD;
    END IF;
    IF (OLD.image_assignment_id IS NOT NULL AND
        (NEW.image_assignment_id IS DISTINCT FROM OLD.image_assignment_id OR
         NEW.image_media_id IS DISTINCT FROM OLD.image_media_id))
        OR (OLD.cover_assignment_id IS NOT NULL AND
        (NEW.cover_assignment_id IS DISTINCT FROM OLD.cover_assignment_id OR
         NEW.cover_media_id IS DISTINCT FROM OLD.cover_media_id))
        OR ((OLD.image_assignment_id IS NOT NULL OR OLD.cover_assignment_id IS NOT NULL)
            AND (NEW.tenant_id IS DISTINCT FROM OLD.tenant_id OR NEW.term_id IS DISTINCT FROM OLD.term_id))
    THEN
        RAISE EXCEPTION 'Category Media assignment requires coordinated detachment';
    END IF;
    RETURN NEW;
END;
$$;
CREATE TRIGGER taxonomy_category_media_assignment_fence
BEFORE UPDATE OR DELETE ON taxonomy_category_presentations
FOR EACH ROW EXECUTE FUNCTION taxonomy_fence_category_media_assignments();
"#;

const SQLITE_UP: &str = r#"
CREATE TRIGGER taxonomy_category_media_assignment_update_fence
BEFORE UPDATE ON taxonomy_category_presentations
FOR EACH ROW
WHEN (OLD.image_assignment_id IS NOT NULL AND
      (NEW.image_assignment_id IS NOT OLD.image_assignment_id OR NEW.image_media_id IS NOT OLD.image_media_id))
  OR (OLD.cover_assignment_id IS NOT NULL AND
      (NEW.cover_assignment_id IS NOT OLD.cover_assignment_id OR NEW.cover_media_id IS NOT OLD.cover_media_id))
  OR ((OLD.image_assignment_id IS NOT NULL OR OLD.cover_assignment_id IS NOT NULL)
      AND (NEW.tenant_id IS NOT OLD.tenant_id OR NEW.term_id IS NOT OLD.term_id))
BEGIN
    SELECT RAISE(ABORT, 'Category Media assignment requires coordinated detachment');
END;
CREATE TRIGGER taxonomy_category_media_assignment_delete_fence
BEFORE DELETE ON taxonomy_category_presentations
FOR EACH ROW
WHEN OLD.image_assignment_id IS NOT NULL OR OLD.cover_assignment_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'Category Media assignment requires coordinated detachment');
END;
"#;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DbBackend::Postgres => POSTGRES_UP,
            DbBackend::Sqlite => SQLITE_UP,
            backend => {
                return Err(DbErr::Custom(format!(
                    "Category Media assignment fence unsupported on {backend:?}"
                )));
            }
        };
        let txn = manager.get_connection().begin().await?;
        txn.execute_unprepared(sql).await?;
        txn.commit().await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        let sql = match backend {
            DbBackend::Postgres => "DROP TRIGGER taxonomy_category_media_assignment_fence ON taxonomy_category_presentations;
                DROP FUNCTION taxonomy_fence_category_media_assignments();",
            DbBackend::Sqlite => "DROP TRIGGER taxonomy_category_media_assignment_update_fence;
                DROP TRIGGER taxonomy_category_media_assignment_delete_fence;",
            _ => return Err(DbErr::Custom(format!("Category Media assignment fence unsupported on {backend:?}"))),
        };
        let txn = manager.get_connection().begin().await?;
        if backend == DbBackend::Postgres {
            txn.execute_unprepared(
                "LOCK TABLE taxonomy_category_presentations IN ACCESS EXCLUSIVE MODE",
            )
            .await?;
        }
        let populated = txn.query_one_raw(sea_orm_migration::sea_orm::Statement::from_string(
            backend,
            "SELECT 1 FROM taxonomy_category_presentations WHERE image_assignment_id IS NOT NULL OR cover_assignment_id IS NOT NULL LIMIT 1".to_owned(),
        )).await?;
        if populated.is_some() {
            return Err(DbErr::Custom(
                "Cannot remove Category Media fence while assignments exist".into(),
            ));
        }
        txn.execute_unprepared(sql).await?;
        txn.commit().await
    }
}

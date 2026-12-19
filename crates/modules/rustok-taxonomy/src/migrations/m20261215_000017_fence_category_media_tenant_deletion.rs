//! Embedded tenant-parent guard. Extracted deployments need owner-port
//! retirement admission; absence of a local tenants table is not evidence.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION taxonomy_fence_media_tenant_delete() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
    -- A stale repeatable-read snapshot cannot prove absence of a new child.
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'Category Media tenant deletion requires read committed admission' USING ERRCODE = '55P03';
    END IF;
    LOCK TABLE taxonomy_category_presentations, taxonomy_category_media_retain_attempts IN SHARE MODE NOWAIT;
    IF row_security_active('taxonomy_category_presentations'::regclass)
       OR row_security_active('taxonomy_category_media_retain_attempts'::regclass) THEN
        RAISE EXCEPTION 'Category Media tenant deletion requires complete owner visibility' USING ERRCODE = '42501';
    END IF;
    IF EXISTS (SELECT 1 FROM taxonomy_category_presentations
               WHERE tenant_id=OLD.id AND (image_media_id IS NOT NULL OR cover_media_id IS NOT NULL
                   OR image_assignment_id IS NOT NULL OR cover_assignment_id IS NOT NULL))
       OR EXISTS (SELECT 1 FROM taxonomy_category_media_retain_attempts WHERE tenant_id=OLD.id)
    THEN
        RAISE EXCEPTION 'Category Media tenant retirement requires coordinated recovery' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END; $$;
CREATE TRIGGER taxonomy_media_tenant_delete_fence BEFORE DELETE ON tenants
FOR EACH ROW EXECUTE FUNCTION taxonomy_fence_media_tenant_delete();

CREATE FUNCTION taxonomy_require_media_tenant() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
    IF TG_TABLE_NAME = 'taxonomy_category_presentations' THEN
        IF NEW.image_media_id IS NULL AND NEW.cover_media_id IS NULL
           AND NEW.image_assignment_id IS NULL AND NEW.cover_assignment_id IS NULL THEN
            RETURN NEW;
        END IF;
    END IF;
    -- Fail rather than wait behind a tenant deletion while holding child locks.
    PERFORM 1 FROM tenants WHERE id=NEW.tenant_id FOR KEY SHARE NOWAIT;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'Category Media tenant is absent' USING ERRCODE = '23503';
    END IF;
    RETURN NEW;
END; $$;
CREATE TRIGGER taxonomy_media_presentation_tenant_guard BEFORE INSERT OR UPDATE ON taxonomy_category_presentations
FOR EACH ROW EXECUTE FUNCTION taxonomy_require_media_tenant();
CREATE TRIGGER taxonomy_media_attempt_tenant_guard BEFORE INSERT ON taxonomy_category_media_retain_attempts
FOR EACH ROW EXECUTE FUNCTION taxonomy_require_media_tenant();

CREATE FUNCTION taxonomy_refuse_media_tenant_truncate() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Tenant truncate bypasses Category Media retirement' USING ERRCODE = '23514';
END; $$;
CREATE TRIGGER taxonomy_media_tenant_truncate_fence BEFORE TRUNCATE ON tenants
FOR EACH STATEMENT EXECUTE FUNCTION taxonomy_refuse_media_tenant_truncate();
"#;

fn sqlite_uuid(column: &str) -> String {
    format!(
        "CASE typeof({column}) WHEN 'blob' THEN lower(hex({column})) WHEN 'text' THEN lower(replace({column}, '-', '')) END"
    )
}

fn sqlite_sql() -> String {
    let tenant = sqlite_uuid("id");
    let child = sqlite_uuid("tenant_id");
    let old = sqlite_uuid("OLD.id");
    let new = sqlite_uuid("NEW.tenant_id");
    let populated = "(NEW.image_media_id IS NOT NULL OR NEW.cover_media_id IS NOT NULL OR NEW.image_assignment_id IS NOT NULL OR NEW.cover_assignment_id IS NOT NULL)";
    format!(
        r#"
CREATE TRIGGER taxonomy_media_tenant_delete_fence BEFORE DELETE ON tenants
WHEN EXISTS (SELECT 1 FROM taxonomy_category_presentations WHERE ({child})=({old})
             AND (image_media_id IS NOT NULL OR cover_media_id IS NOT NULL OR image_assignment_id IS NOT NULL OR cover_assignment_id IS NOT NULL))
  OR EXISTS (SELECT 1 FROM taxonomy_category_media_retain_attempts WHERE ({child})=({old}))
BEGIN SELECT RAISE(ABORT, 'Category Media tenant retirement requires coordinated recovery'); END;
CREATE TRIGGER taxonomy_media_presentation_tenant_insert BEFORE INSERT ON taxonomy_category_presentations
WHEN {populated} AND NOT EXISTS (SELECT 1 FROM tenants WHERE ({tenant})=({new}))
BEGIN SELECT RAISE(ABORT, 'Category Media tenant is absent'); END;
CREATE TRIGGER taxonomy_media_presentation_tenant_update BEFORE UPDATE ON taxonomy_category_presentations
WHEN {populated} AND NOT EXISTS (SELECT 1 FROM tenants WHERE ({tenant})=({new}))
BEGIN SELECT RAISE(ABORT, 'Category Media tenant is absent'); END;
CREATE TRIGGER taxonomy_media_attempt_tenant_guard BEFORE INSERT ON taxonomy_category_media_retain_attempts
WHEN NOT EXISTS (SELECT 1 FROM tenants WHERE ({tenant})=({new}))
BEGIN SELECT RAISE(ABORT, 'Category Media tenant is absent'); END;
"#
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
            return Err(DbErr::Migration(
                "Unsupported Category Media tenant fence backend".into(),
            ));
        }
        let txn = manager.get_connection().begin().await?;
        // Taxonomy can be independently deployed without the Tenant owner.
        if SchemaManager::new(&txn).has_table("tenants").await? {
            let sql = match backend {
                DbBackend::Postgres => POSTGRES.to_owned(),
                DbBackend::Sqlite => sqlite_sql(),
                _ => unreachable!(),
            };
            txn.execute_unprepared(&sql).await?;
        }
        txn.commit().await
    }

    async fn down(&self, _: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Category Media tenant retirement fence cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn sqlite_tenant_fence_preserves_legacy_and_pending_evidence() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenants (id UUID PRIMARY KEY);
             CREATE TABLE taxonomy_category_presentations (
                tenant_id UUID, image_media_id UUID, cover_media_id UUID,
                image_assignment_id UUID, cover_assignment_id UUID);
             CREATE TABLE taxonomy_category_media_retain_attempts (tenant_id UUID, committed BOOLEAN);
             INSERT INTO tenants VALUES ('10000000-0000-0000-0000-000000000001'),
                 ('10000000-0000-0000-0000-000000000002'),
                 ('10000000-0000-0000-0000-000000000003');
             INSERT INTO taxonomy_category_presentations VALUES
                 (X'10000000000000000000000000000001','asset',NULL,NULL,NULL);
             INSERT INTO taxonomy_category_media_retain_attempts VALUES
                 ('10000000-0000-0000-0000-000000000002',FALSE);"
        ).await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        for id in [
            "10000000-0000-0000-0000-000000000001",
            "10000000-0000-0000-0000-000000000002",
        ] {
            assert!(
                db.execute_unprepared(&format!("DELETE FROM tenants WHERE id='{id}'"))
                    .await
                    .is_err()
            );
        }
        db.execute_unprepared(
            "DELETE FROM tenants WHERE id='10000000-0000-0000-0000-000000000003'",
        )
        .await
        .unwrap();
        assert!(
            db.execute_unprepared(
                "INSERT INTO taxonomy_category_media_retain_attempts VALUES
            ('10000000-0000-0000-0000-000000000003',FALSE)"
            )
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared(
                "INSERT INTO taxonomy_category_presentations VALUES
            ('10000000-0000-0000-0000-000000000003','asset',NULL,NULL,NULL)"
            )
            .await
            .is_err()
        );
        // Committed journal history still requires release/retirement evidence.
        db.execute_unprepared("UPDATE taxonomy_category_media_retain_attempts SET committed=TRUE")
            .await
            .unwrap();
        assert!(
            db.execute_unprepared(
                "DELETE FROM tenants WHERE id='10000000-0000-0000-0000-000000000002'"
            )
            .await
            .is_err()
        );
    }
}

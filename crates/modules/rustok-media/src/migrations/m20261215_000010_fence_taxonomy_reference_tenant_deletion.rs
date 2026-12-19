//! A native tenant cascade is not a committed Taxonomy detachment.
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DbBackend, TransactionTrait};

#[derive(DeriveMigrationName)]
pub struct Migration;

const POSTGRES: &str = r#"
CREATE FUNCTION media_fence_taxonomy_tenant_delete() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
    IF current_setting('transaction_isolation') <> 'read committed' THEN
        RAISE EXCEPTION 'Media tenant deletion requires read committed admission' USING ERRCODE = '55P03';
    END IF;
    LOCK TABLE media_asset_reference_holds IN SHARE MODE NOWAIT;
    IF row_security_active('media_asset_reference_holds'::regclass) THEN
        RAISE EXCEPTION 'Media tenant deletion requires complete hold visibility' USING ERRCODE = '42501';
    END IF;
    IF EXISTS (SELECT 1 FROM media_asset_reference_holds WHERE tenant_id=OLD.id AND owner_module='taxonomy') THEN
        RAISE EXCEPTION 'Tenant has retained Taxonomy Media references' USING ERRCODE = '23514';
    END IF;
    RETURN OLD;
END; $$;
CREATE TRIGGER media_taxonomy_tenant_delete_fence BEFORE DELETE ON tenants
FOR EACH ROW EXECUTE FUNCTION media_fence_taxonomy_tenant_delete();

CREATE FUNCTION media_require_taxonomy_reference_tenant() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $$
BEGIN
    IF NEW.owner_module='taxonomy' THEN
        PERFORM 1 FROM tenants WHERE id=NEW.tenant_id FOR KEY SHARE NOWAIT;
        IF NOT FOUND THEN
            RAISE EXCEPTION 'Taxonomy Media reference tenant is absent' USING ERRCODE = '23503';
        END IF;
    END IF;
    RETURN NEW;
END; $$;
CREATE TRIGGER media_taxonomy_reference_tenant_guard BEFORE INSERT OR UPDATE ON media_asset_reference_holds
FOR EACH ROW EXECUTE FUNCTION media_require_taxonomy_reference_tenant();

CREATE FUNCTION media_refuse_taxonomy_tenant_truncate() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'Tenant truncate bypasses Taxonomy Media release' USING ERRCODE = '23514';
END; $$;
CREATE TRIGGER media_taxonomy_tenant_truncate_fence BEFORE TRUNCATE ON tenants
FOR EACH STATEMENT EXECUTE FUNCTION media_refuse_taxonomy_tenant_truncate();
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
    format!(
        r#"
CREATE TRIGGER media_taxonomy_tenant_delete_fence BEFORE DELETE ON tenants
WHEN EXISTS (SELECT 1 FROM media_asset_reference_holds WHERE ({child})=({old}) AND owner_module='taxonomy')
BEGIN SELECT RAISE(ABORT, 'Tenant has retained Taxonomy Media references'); END;
CREATE TRIGGER media_taxonomy_reference_tenant_insert BEFORE INSERT ON media_asset_reference_holds
WHEN NEW.owner_module='taxonomy' AND NOT EXISTS (SELECT 1 FROM tenants WHERE ({tenant})=({new}))
BEGIN SELECT RAISE(ABORT, 'Taxonomy Media reference tenant is absent'); END;
CREATE TRIGGER media_taxonomy_reference_tenant_update BEFORE UPDATE ON media_asset_reference_holds
WHEN NEW.owner_module='taxonomy' AND NOT EXISTS (SELECT 1 FROM tenants WHERE ({tenant})=({new}))
BEGIN SELECT RAISE(ABORT, 'Taxonomy Media reference tenant is absent'); END;
"#
    )
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let backend = manager.get_database_backend();
        if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) {
            return Err(DbErr::Migration(
                "Unsupported Media tenant fence backend".into(),
            ));
        }
        let txn = manager.get_connection().begin().await?;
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
            "Taxonomy Media tenant fence cannot be downgraded safely".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::Database;

    #[tokio::test]
    async fn sqlite_tenant_cascade_cannot_delete_taxonomy_hold() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys=ON;
            CREATE TABLE tenants (id UUID PRIMARY KEY);
            CREATE TABLE media_asset_reference_holds (
                tenant_id UUID REFERENCES tenants(id) ON DELETE CASCADE, owner_module TEXT);
            INSERT INTO tenants VALUES ('10000000-0000-0000-0000-000000000001'),
                ('10000000-0000-0000-0000-000000000002');
            INSERT INTO media_asset_reference_holds VALUES ('10000000-0000-0000-0000-000000000001','taxonomy'),
                ('10000000-0000-0000-0000-000000000002','product');").await.unwrap();
        Migration.up(&SchemaManager::new(&db)).await.unwrap();
        assert!(
            db.execute_unprepared(
                "DELETE FROM tenants WHERE id='10000000-0000-0000-0000-000000000001'"
            )
            .await
            .is_err()
        );
        db.execute_unprepared(
            "DELETE FROM tenants WHERE id='10000000-0000-0000-0000-000000000002'",
        )
        .await
        .unwrap();
        assert!(
            db.execute_unprepared(
                "INSERT INTO media_asset_reference_holds VALUES
            ('10000000-0000-0000-0000-000000000002','taxonomy')"
            )
            .await
            .is_err()
        );
        // An explicit fixture release, not the tenant cascade, removes the hold.
        db.execute_unprepared(
            "DELETE FROM media_asset_reference_holds WHERE owner_module='taxonomy'",
        )
        .await
        .unwrap();
        db.execute_unprepared("DELETE FROM tenants").await.unwrap();
    }
}

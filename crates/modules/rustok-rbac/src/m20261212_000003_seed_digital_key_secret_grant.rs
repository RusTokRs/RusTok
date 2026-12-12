use sea_orm_migration::prelude::*;

pub(crate) const NAME: &str = "m20261212_000003_seed_digital_key_secret_grant";

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        crate::bootstrap::seed_digital_key_secret_grant(manager.get_connection())
            .await
            .map_err(|error| DbErr::Migration(error.to_string()))
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Migration(
            "Digital key access grants require explicit RBAC changes".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm_migration::sea_orm::{Database, Statement, TransactionTrait};

    #[tokio::test]
    async fn grants_digital_key_access_only_to_protected_super_admins() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE roles (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT, is_system BOOLEAN);
             CREATE TABLE permissions (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, resource TEXT, action TEXT,
                 description TEXT, UNIQUE (tenant_id, resource, action));
             CREATE TABLE role_permissions (id BLOB PRIMARY KEY, role_id BLOB NOT NULL, permission_id BLOB NOT NULL,
                 UNIQUE (role_id, permission_id));
             INSERT INTO roles VALUES
                 (X'00000000000000000000000000000001', X'00000000000000000000000000000011', 'super_admin', TRUE),
                 (X'00000000000000000000000000000002', X'00000000000000000000000000000011', 'manager', TRUE),
                 (X'00000000000000000000000000000003', X'00000000000000000000000000000012', 'super_admin', FALSE),
                 (X'00000000000000000000000000000004', X'00000000000000000000000000000013', 'super_admin', TRUE);
             INSERT INTO permissions VALUES
                 (X'00000000000000000000000000000021', X'00000000000000000000000000000011', 'digital_keys', 'manage', NULL);
             INSERT INTO role_permissions VALUES
                 (X'00000000000000000000000000000031', X'00000000000000000000000000000002', X'00000000000000000000000000000021');",
        ).await.unwrap();

        for _ in 0..2 {
            let transaction = db.begin().await.unwrap();
            Migration
                .up(&SchemaManager::new(&transaction))
                .await
                .unwrap();
            transaction.commit().await.unwrap();
        }

        let grants = db.query_all_raw(Statement::from_string(db.get_database_backend(),
            "SELECT hex(r.id) AS role_id, p.resource, p.action, r.tenant_id = p.tenant_id AS same_tenant
             FROM role_permissions g JOIN roles r ON r.id = g.role_id JOIN permissions p ON p.id = g.permission_id
             ORDER BY r.id",
        )).await.unwrap();
        assert_eq!(grants.len(), 3);
        for (row, (role_id, resource)) in grants.iter().zip([
            ("00000000000000000000000000000001", "digital_key_secrets"),
            ("00000000000000000000000000000002", "digital_keys"),
            ("00000000000000000000000000000004", "digital_key_secrets"),
        ]) {
            assert_eq!(row.try_get_by::<String, _>("role_id").unwrap(), role_id);
            assert_eq!(row.try_get_by::<String, _>("resource").unwrap(), resource);
            assert_eq!(row.try_get_by::<String, _>("action").unwrap(), "manage");
            assert!(row.try_get_by::<bool, _>("same_tenant").unwrap());
        }
    }
}

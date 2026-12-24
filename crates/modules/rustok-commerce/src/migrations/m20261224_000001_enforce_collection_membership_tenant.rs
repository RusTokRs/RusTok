use sea_orm::ConnectionTrait;
use sea_orm_migration::{prelude::*, sea_orm::DatabaseBackend};

#[derive(DeriveMigrationName)]
pub struct Migration;

// Keep the historical migration and the native Product deletion cascade.
// Legacy invalid links must refuse migration, not be silently discarded.
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => POSTGRES_UP,
            DatabaseBackend::Sqlite => SQLITE_UP,
            // Product's composite identity keys exist on PostgreSQL/SQLite.
            _ => return Ok(()),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let sql = match manager.get_database_backend() {
            DatabaseBackend::Postgres => POSTGRES_DOWN,
            DatabaseBackend::Sqlite => SQLITE_DOWN,
            _ => return Ok(()),
        };
        manager.get_connection().execute_unprepared(sql).await?;
        Ok(())
    }
}

const POSTGRES_UP: &str = r#"
ALTER TABLE collection_products ADD COLUMN tenant_id UUID;

UPDATE collection_products membership
SET tenant_id = collection.tenant_id
FROM collections collection
JOIN products product ON product.tenant_id = collection.tenant_id
WHERE membership.collection_id = collection.id
  AND membership.product_id = product.id;

ALTER TABLE collection_products ALTER COLUMN tenant_id SET NOT NULL;
ALTER TABLE collections ADD CONSTRAINT uq_collections_tenant_id UNIQUE (tenant_id, id);

ALTER TABLE collection_products
    ADD CONSTRAINT fk_collection_products_collection_tenant
        FOREIGN KEY (tenant_id, collection_id)
        REFERENCES collections (tenant_id, id) ON DELETE CASCADE,
    ADD CONSTRAINT fk_collection_products_product_tenant
        FOREIGN KEY (tenant_id, product_id)
        REFERENCES products (tenant_id, id) ON DELETE CASCADE;

-- Product deletion must not scan every collection membership.
CREATE INDEX idx_collection_products_product ON collection_products (product_id);
"#;

const POSTGRES_DOWN: &str = r#"
DROP INDEX idx_collection_products_product;
ALTER TABLE collection_products
    DROP CONSTRAINT fk_collection_products_collection_tenant,
    DROP CONSTRAINT fk_collection_products_product_tenant,
    DROP COLUMN tenant_id;
ALTER TABLE collections DROP CONSTRAINT uq_collections_tenant_id;
"#;

// SQLite cannot add composite foreign keys to an existing table. Copy first,
// using NOT NULL to reject invalid legacy rows even if FK checks are disabled.
const SQLITE_UP: &str = r#"
CREATE UNIQUE INDEX uq_collections_tenant_id ON collections (tenant_id, id);

CREATE TABLE collection_products_tenant_integrity (
    collection_id BLOB NOT NULL,
    product_id BLOB NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    tenant_id BLOB NOT NULL,
    PRIMARY KEY (collection_id, product_id),
    FOREIGN KEY (tenant_id, collection_id)
        REFERENCES collections (tenant_id, id) ON DELETE CASCADE,
    FOREIGN KEY (tenant_id, product_id)
        REFERENCES products (tenant_id, id) ON DELETE CASCADE
);

INSERT INTO collection_products_tenant_integrity
    (collection_id, product_id, position, created_at, tenant_id)
SELECT membership.collection_id, membership.product_id, membership.position,
       membership.created_at,
       CASE WHEN product.id IS NULL THEN NULL ELSE collection.tenant_id END
FROM collection_products membership
LEFT JOIN collections collection ON collection.id = membership.collection_id
LEFT JOIN products product
    ON product.id = membership.product_id AND product.tenant_id = collection.tenant_id;

DROP TABLE collection_products;
ALTER TABLE collection_products_tenant_integrity RENAME TO collection_products;
CREATE INDEX idx_collection_products_product ON collection_products (product_id);
"#;

const SQLITE_DOWN: &str = r#"
CREATE TABLE collection_products_legacy_schema (
    collection_id BLOB NOT NULL,
    product_id BLOB NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (collection_id, product_id),
    FOREIGN KEY (collection_id) REFERENCES collections (id) ON DELETE CASCADE,
    FOREIGN KEY (product_id) REFERENCES products (id) ON DELETE CASCADE
);

INSERT INTO collection_products_legacy_schema
    (collection_id, product_id, position, created_at)
SELECT collection_id, product_id, position, created_at FROM collection_products;

DROP TABLE collection_products;
ALTER TABLE collection_products_legacy_schema RENAME TO collection_products;
DROP INDEX uq_collections_tenant_id;
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{Database, DatabaseConnection, TransactionTrait};

    async fn legacy() -> DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE tenants (id BLOB PRIMARY KEY);
             CREATE TABLE products (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL,
                 UNIQUE (tenant_id, id));
             INSERT INTO tenants VALUES ('a'), ('b');
             INSERT INTO products VALUES ('p1', 'a'), ('p2', 'a'), ('p3', 'b');",
        )
        .await
        .unwrap();
        super::super::m20250130_000017_create_commerce_collections::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        db.execute_unprepared(
            "INSERT INTO collections (id, tenant_id) VALUES ('c1','a'), ('c2','b');
             INSERT INTO collection_products (collection_id, product_id, position, created_at)
                 VALUES ('c1','p1',9,'2026-01-01 00:00:00'), ('c1','p2',3,'2026-01-02 00:00:00'),
                        ('c2','p3',4,'2026-01-03 00:00:00');",
        )
        .await
        .unwrap();
        db
    }

    async fn count(db: &DatabaseConnection, sql: &str) -> i64 {
        db.query_one_raw(sea_orm::Statement::from_string(
            DatabaseBackend::Sqlite,
            sql,
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "n")
        .unwrap()
    }

    #[tokio::test]
    async fn collection_membership_preserves_rows_cascades_and_rejects_foreign_tenant() {
        let db = legacy().await;
        let tx = db.begin().await.unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(count(&db, "SELECT count(*) AS n FROM collection_products WHERE
             collection_id='c1' AND tenant_id='a' AND position=9 AND created_at='2026-01-01 00:00:00'").await, 1);
        for sql in [
            "INSERT INTO collection_products (tenant_id, collection_id, product_id) VALUES ('a','c1','p3')",
            "INSERT INTO collection_products (tenant_id, collection_id, product_id) VALUES ('b','c1','p3')",
            "UPDATE collection_products SET tenant_id='b' WHERE product_id='p1'",
            "UPDATE products SET tenant_id='b' WHERE id='p1'",
            "UPDATE collections SET tenant_id='b' WHERE id='c1'",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
        db.execute_unprepared("DELETE FROM products WHERE id='p1'")
            .await
            .unwrap();
        assert_eq!(
            count(&db, "SELECT count(*) AS n FROM collection_products").await,
            2
        );
        assert_eq!(
            count(
                &db,
                "SELECT count(*) AS n FROM collection_products WHERE product_id='p2' AND position=3"
            )
            .await,
            1
        );
        db.execute_unprepared("DELETE FROM collections WHERE id='c1'")
            .await
            .unwrap();
        assert_eq!(count(&db, "SELECT count(*) AS n FROM collection_products WHERE collection_id='c2' AND tenant_id='b'").await, 1);
        let tx = db.begin().await.unwrap();
        Migration.down(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(count(&db, "SELECT count(*) AS n FROM collection_products WHERE collection_id='c2' AND position=4").await, 1);
        let tx = db.begin().await.unwrap();
        Migration.up(&SchemaManager::new(&tx)).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(count(&db, "SELECT count(*) AS n FROM collection_products WHERE collection_id='c2' AND tenant_id='b'").await, 1);
    }

    #[tokio::test]
    async fn collection_membership_legacy_cross_tenant_refuses_upgrade_without_losing_data() {
        let db = legacy().await;
        db.execute_unprepared(
            "INSERT INTO collection_products (collection_id, product_id) VALUES ('c1','p3')",
        )
        .await
        .unwrap();
        let tx = db.begin().await.unwrap();
        assert!(Migration.up(&SchemaManager::new(&tx)).await.is_err());
        tx.rollback().await.unwrap();
        assert_eq!(
            count(&db, "SELECT count(*) AS n FROM collection_products").await,
            4
        );
        assert!(
            !SchemaManager::new(&db)
                .has_table("collection_products_tenant_integrity")
                .await
                .unwrap()
        );
        assert_eq!(count(&db, "SELECT count(*) AS n FROM pragma_table_info('collection_products') WHERE name='tenant_id'").await, 0);
    }
}

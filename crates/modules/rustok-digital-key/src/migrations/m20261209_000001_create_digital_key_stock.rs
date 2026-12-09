use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        for sql in [
            "CREATE TABLE digital_key_batches (
                tenant_id UUID NOT NULL REFERENCES tenants(id),
                id UUID NOT NULL, received_at BIGINT NOT NULL,
                recorded_by UUID NOT NULL, source VARCHAR(128) NOT NULL,
                location VARCHAR(128) NOT NULL, pool VARCHAR(128) NOT NULL,
                currency VARCHAR(3) NOT NULL, unit_cost BIGINT NOT NULL CHECK (unit_cost >= 0),
                fingerprint VARCHAR(64) NOT NULL, quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 1000),
                PRIMARY KEY (tenant_id, id), UNIQUE (tenant_id, id, pool)
            )",
            "CREATE TABLE digital_key_invoices (
                tenant_id UUID NOT NULL REFERENCES tenants(id),
                id UUID NOT NULL, client_id UUID NOT NULL, invoice_id VARCHAR(128) NOT NULL,
                invoice_number VARCHAR(128) NOT NULL, order_id VARCHAR(128) NOT NULL,
                store_id VARCHAR(128) NOT NULL, received_at BIGINT NOT NULL,
                approved_at BIGINT, approved_by UUID, rejected_at BIGINT, rejected_by UUID, delivery_started_at BIGINT, delivered_at BIGINT,
                CHECK ((approved_at IS NULL) = (approved_by IS NULL)),
                CHECK ((rejected_at IS NULL) = (rejected_by IS NULL)),
                CHECK (approved_at IS NULL OR rejected_at IS NULL),
                CHECK (delivery_started_at IS NULL OR approved_at IS NOT NULL),
                CHECK (delivered_at IS NULL OR delivery_started_at IS NOT NULL),
                PRIMARY KEY (tenant_id, id), UNIQUE (tenant_id, client_id, invoice_id)
            )",
            "CREATE TABLE digital_key_lines (
                tenant_id UUID NOT NULL, invoice_id UUID NOT NULL, line_id VARCHAR(128) NOT NULL,
                pool VARCHAR(128) NOT NULL, quantity INTEGER NOT NULL CHECK (quantity BETWEEN 1 AND 500),
                PRIMARY KEY (tenant_id, invoice_id, line_id),
                UNIQUE (tenant_id, invoice_id, line_id, pool),
                FOREIGN KEY (tenant_id, invoice_id) REFERENCES digital_key_invoices(tenant_id, id)
            )",
            "CREATE TABLE digital_key_units (
                tenant_id UUID NOT NULL,
                id UUID NOT NULL, batch_id UUID NOT NULL, pool VARCHAR(128) NOT NULL,
                fingerprint VARCHAR(64) NOT NULL, key_id VARCHAR(128) NOT NULL,
                nonce VARCHAR(24) NOT NULL, ciphertext TEXT NOT NULL,
                invoice_id UUID, line_id VARCHAR(128), issued_at BIGINT,
                CHECK ((invoice_id IS NULL) = (line_id IS NULL) AND
                       (invoice_id IS NULL) = (issued_at IS NULL)),
                PRIMARY KEY (tenant_id, id), UNIQUE (tenant_id, fingerprint),
                UNIQUE (key_id, nonce),
                FOREIGN KEY (tenant_id, batch_id, pool) REFERENCES digital_key_batches(tenant_id, id, pool),
                FOREIGN KEY (tenant_id, invoice_id, line_id, pool)
                    REFERENCES digital_key_lines(tenant_id, invoice_id, line_id, pool)
            )",
            "CREATE TABLE digital_key_disclosures (
                tenant_id UUID NOT NULL, id UUID NOT NULL, invoice_id UUID NOT NULL,
                disclosed_by UUID NOT NULL, disclosed_at BIGINT NOT NULL,
                PRIMARY KEY (tenant_id, id),
                FOREIGN KEY (tenant_id, invoice_id) REFERENCES digital_key_invoices(tenant_id, id)
            )",
            "CREATE INDEX digital_key_batches_pool ON digital_key_batches(tenant_id, pool, received_at, id)",
            "CREATE INDEX digital_key_units_stock ON digital_key_units(tenant_id, pool, batch_id, id) WHERE invoice_id IS NULL",
            "CREATE INDEX digital_key_units_issue ON digital_key_units(tenant_id, invoice_id, line_id)",
            "CREATE INDEX digital_key_invoices_queue ON digital_key_invoices(tenant_id, received_at, id)",
        ] {
            connection.execute_unprepared(sql).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Digital key inventory and issue history cannot be dropped by rollback".into(),
        ))
    }
}

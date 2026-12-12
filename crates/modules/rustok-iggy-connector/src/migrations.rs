use sea_orm_migration::prelude::*;

#[path = "consumer_poison_inspection.rs"]
mod consumer_poison_inspection;
#[path = "consumer_poison_receipt.rs"]
mod consumer_poison_receipt;

pub use consumer_poison_inspection::{
    ConsumerPoisonReceiptInspector, ConsumerPoisonReceiptSummary,
};
pub use consumer_poison_receipt::{
    ConsumerPoisonClaimGuard, ConsumerPoisonIdentity, ConsumerPoisonPublishClaim,
    ConsumerPoisonReceipt, ConsumerPoisonReceiptError, ConsumerPoisonReceiptState,
    ConsumerPoisonReceiptStore, fence_owner_poison_claim,
};

pub fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(m20260723_000002_create_iggy_connector_settings::Migration),
        Box::new(m20260728_000001_create_consumer_poison_receipts::Migration),
        Box::new(m20261211_000001_scope_consumer_poison_receipts::Migration),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_names_are_stable_and_distinct() {
        let names = migrations()
            .into_iter()
            .map(|migration| migration.name().to_string())
            .collect::<Vec<_>>();

        assert_eq!(
            names,
            [
                "m20260723_000002_create_iggy_connector_settings",
                "m20260728_000001_create_consumer_poison_receipts",
                "m20261211_000001_scope_consumer_poison_receipts",
            ]
        );
    }
}

mod m20260723_000002_create_iggy_connector_settings {
    use sea_orm_migration::prelude::*;

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &str {
            "m20260723_000002_create_iggy_connector_settings"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            manager
                .create_table(
                    Table::create()
                        .table(IggyConnectorSettings::Table)
                        .if_not_exists()
                        .col(
                            ColumnDef::new(IggyConnectorSettings::Id)
                                .integer()
                                .not_null()
                                .primary_key(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::Mode)
                                .string_len(16)
                                .not_null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::ExternalAddresses)
                                .json()
                                .not_null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::ExternalUsername)
                                .string_len(255)
                                .not_null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::PasswordResolver)
                                .string_len(64)
                                .null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::PasswordKey)
                                .string_len(512)
                                .null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::SecretTenantId)
                                .uuid()
                                .null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::TlsEnabled)
                                .boolean()
                                .not_null()
                                .default(false),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::TlsDomain)
                                .string_len(255)
                                .null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::UpdatedBy)
                                .uuid()
                                .null(),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::CreatedAt)
                                .timestamp_with_time_zone()
                                .not_null()
                                .default(Expr::current_timestamp()),
                        )
                        .col(
                            ColumnDef::new(IggyConnectorSettings::UpdatedAt)
                                .timestamp_with_time_zone()
                                .not_null()
                                .default(Expr::current_timestamp()),
                        )
                        .to_owned(),
                )
                .await
        }

        async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            manager
                .drop_table(Table::drop().table(IggyConnectorSettings::Table).to_owned())
                .await
        }
    }

    #[derive(Iden)]
    enum IggyConnectorSettings {
        Table,
        Id,
        Mode,
        ExternalAddresses,
        ExternalUsername,
        PasswordResolver,
        PasswordKey,
        SecretTenantId,
        TlsEnabled,
        TlsDomain,
        UpdatedBy,
        CreatedAt,
        UpdatedAt,
    }
}

mod m20260728_000001_create_consumer_poison_receipts {
    use sea_orm_migration::prelude::*;
    use sea_orm_migration::sea_orm::DatabaseBackend;

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &str {
            "m20260728_000001_create_consumer_poison_receipts"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            let sql = match manager.get_database_backend() {
                DatabaseBackend::Postgres => POSTGRES_UP,
                DatabaseBackend::Sqlite => SQLITE_UP,
                backend => {
                    return Err(DbErr::Custom(format!(
                        "Iggy consumer poison receipts do not support database backend {backend:?}"
                    )));
                }
            };
            manager
                .get_connection()
                .execute_unprepared(sql)
                .await
                .map(|_| ())
        }

        async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            manager
                .get_connection()
                .execute_unprepared("DROP TABLE IF EXISTS iggy_consumer_poison_receipts;")
                .await
                .map(|_| ())
        }
    }

    const POSTGRES_UP: &str = r#"
CREATE TABLE IF NOT EXISTS iggy_consumer_poison_receipts (
    delivery_id UUID PRIMARY KEY,
    consumer_group VARCHAR(191) NOT NULL,
    source_stream VARCHAR(191) NOT NULL,
    source_topic VARCHAR(191) NOT NULL,
    source_partition INTEGER NOT NULL,
    source_offset BIGINT NOT NULL,
    payload BYTEA NOT NULL,
    stable_error_code VARCHAR(191) NOT NULL,
    delivery_attempt_count INTEGER NOT NULL,
    state VARCHAR(16) NOT NULL DEFAULT 'reserved',
    publisher_id UUID,
    lease_expires_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP,
    published_at TIMESTAMPTZ,
    acknowledged_at TIMESTAMPTZ,
    CONSTRAINT uq_iggy_consumer_poison_source UNIQUE (
        consumer_group,
        source_stream,
        source_topic,
        source_partition,
        source_offset
    ),
    CONSTRAINT ck_iggy_consumer_poison_group CHECK (
        length(consumer_group) BETWEEN 1 AND 191
    ),
    CONSTRAINT ck_iggy_consumer_poison_stream CHECK (
        length(source_stream) BETWEEN 1 AND 191
    ),
    CONSTRAINT ck_iggy_consumer_poison_topic CHECK (
        length(source_topic) BETWEEN 1 AND 191
    ),
    CONSTRAINT ck_iggy_consumer_poison_partition CHECK (source_partition > 0),
    CONSTRAINT ck_iggy_consumer_poison_offset CHECK (source_offset >= 0),
    CONSTRAINT ck_iggy_consumer_poison_error CHECK (
        length(stable_error_code) BETWEEN 1 AND 191
    ),
    CONSTRAINT ck_iggy_consumer_poison_attempts CHECK (delivery_attempt_count > 0),
    CONSTRAINT ck_iggy_consumer_poison_state CHECK (
        state IN ('reserved', 'publishing', 'published', 'acknowledged')
    ),
    CONSTRAINT ck_iggy_consumer_poison_lease CHECK (
        (state = 'publishing' AND publisher_id IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR
        (state <> 'publishing' AND publisher_id IS NULL AND lease_expires_at IS NULL)
    ),
    CONSTRAINT ck_iggy_consumer_poison_publish_time CHECK (
        (state IN ('reserved', 'publishing') AND published_at IS NULL AND acknowledged_at IS NULL)
        OR
        (state = 'published' AND published_at IS NOT NULL AND acknowledged_at IS NULL)
        OR
        (state = 'acknowledged' AND published_at IS NOT NULL AND acknowledged_at IS NOT NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_iggy_consumer_poison_state
    ON iggy_consumer_poison_receipts (state, lease_expires_at, updated_at);
"#;

    const SQLITE_UP: &str = r#"
CREATE TABLE IF NOT EXISTS iggy_consumer_poison_receipts (
    delivery_id TEXT PRIMARY KEY,
    consumer_group TEXT NOT NULL,
    source_stream TEXT NOT NULL,
    source_topic TEXT NOT NULL,
    source_partition INTEGER NOT NULL,
    source_offset INTEGER NOT NULL,
    payload BLOB NOT NULL,
    stable_error_code TEXT NOT NULL,
    delivery_attempt_count INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'reserved',
    publisher_id TEXT,
    lease_expires_at TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    published_at TEXT,
    acknowledged_at TEXT,
    UNIQUE (
        consumer_group,
        source_stream,
        source_topic,
        source_partition,
        source_offset
    ),
    CHECK (length(consumer_group) BETWEEN 1 AND 191),
    CHECK (length(source_stream) BETWEEN 1 AND 191),
    CHECK (length(source_topic) BETWEEN 1 AND 191),
    CHECK (source_partition > 0),
    CHECK (source_offset >= 0),
    CHECK (length(stable_error_code) BETWEEN 1 AND 191),
    CHECK (delivery_attempt_count > 0),
    CHECK (state IN ('reserved', 'publishing', 'published', 'acknowledged')),
    CHECK (
        (state = 'publishing' AND publisher_id IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR
        (state <> 'publishing' AND publisher_id IS NULL AND lease_expires_at IS NULL)
    ),
    CHECK (
        (state IN ('reserved', 'publishing') AND published_at IS NULL AND acknowledged_at IS NULL)
        OR
        (state = 'published' AND published_at IS NOT NULL AND acknowledged_at IS NULL)
        OR
        (state = 'acknowledged' AND published_at IS NOT NULL AND acknowledged_at IS NOT NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_iggy_consumer_poison_state
    ON iggy_consumer_poison_receipts (state, lease_expires_at, updated_at);
"#;
}

mod m20261211_000001_scope_consumer_poison_receipts {
    use sea_orm_migration::prelude::*;
    use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};

    pub struct Migration;

    impl MigrationName for Migration {
        fn name(&self) -> &str {
            "m20261211_000001_scope_consumer_poison_receipts"
        }
    }

    #[async_trait::async_trait]
    impl MigrationTrait for Migration {
        async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            let transaction = manager.get_connection().begin().await?;
            match manager.get_database_backend() {
                DatabaseBackend::Postgres => {
                    transaction
                        .execute_unprepared(
                            r#"
ALTER TABLE iggy_consumer_poison_receipts ADD COLUMN publication_id UUID;
UPDATE iggy_consumer_poison_receipts SET publication_id = delivery_id;
ALTER TABLE iggy_consumer_poison_receipts
    ALTER COLUMN publication_id SET NOT NULL,
    DROP CONSTRAINT iggy_consumer_poison_receipts_pkey,
    ADD PRIMARY KEY (consumer_group, delivery_id);
"#,
                        )
                        .await?;
                }
                DatabaseBackend::Sqlite => {
                    transaction.execute_unprepared(RENAME_OLD).await?;
                    transaction.execute_unprepared(SQLITE_UP).await?;
                    transaction.execute_unprepared(&format!(
                        "INSERT INTO iggy_consumer_poison_receipts ({COLUMNS}, publication_id) SELECT {COLUMNS}, delivery_id FROM iggy_consumer_poison_receipts_previous; DROP TABLE iggy_consumer_poison_receipts_previous;"
                    )).await?;
                }
                backend => {
                    return Err(DbErr::Custom(format!(
                        "Unsupported poison receipt backend {backend:?}"
                    )));
                }
            }
            transaction.commit().await
        }

        async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
            let transaction = manager.get_connection().begin().await?;
            // A downgrade cannot discard the actual identity of a new publication.
            // Restoring the former primary key also rejects duplicate physical IDs.
            let incompatible = transaction.query_one_raw(sea_orm_migration::sea_orm::Statement::from_string(
                manager.get_database_backend(),
                "SELECT 1 FROM iggy_consumer_poison_receipts WHERE publication_id <> delivery_id LIMIT 1".to_owned(),
            )).await?;
            if incompatible.is_some() {
                return Err(DbErr::Custom(
                    "Cannot downgrade group-scoped poison publication receipts".to_owned(),
                ));
            }
            match manager.get_database_backend() {
                DatabaseBackend::Postgres => {
                    transaction
                        .execute_unprepared(
                            r#"
ALTER TABLE iggy_consumer_poison_receipts
    DROP CONSTRAINT iggy_consumer_poison_receipts_pkey,
    ADD PRIMARY KEY (delivery_id),
    DROP COLUMN publication_id;
"#,
                        )
                        .await?;
                }
                DatabaseBackend::Sqlite => {
                    transaction.execute_unprepared(RENAME_OLD).await?;
                    super::m20260728_000001_create_consumer_poison_receipts::Migration
                        .up(&SchemaManager::new(&transaction))
                        .await?;
                    transaction.execute_unprepared(&format!(
                        "INSERT INTO iggy_consumer_poison_receipts ({COLUMNS}) SELECT {COLUMNS} FROM iggy_consumer_poison_receipts_previous; DROP TABLE iggy_consumer_poison_receipts_previous;"
                    )).await?;
                }
                backend => {
                    return Err(DbErr::Custom(format!(
                        "Unsupported poison receipt backend {backend:?}"
                    )));
                }
            }
            transaction.commit().await
        }
    }

    const COLUMNS: &str = "delivery_id, consumer_group, source_stream, source_topic, source_partition, source_offset, payload, stable_error_code, delivery_attempt_count, state, publisher_id, lease_expires_at, created_at, updated_at, published_at, acknowledged_at";
    const RENAME_OLD: &str = "ALTER TABLE iggy_consumer_poison_receipts RENAME TO iggy_consumer_poison_receipts_previous; DROP INDEX idx_iggy_consumer_poison_state;";
    const SQLITE_UP: &str = r#"
CREATE TABLE IF NOT EXISTS iggy_consumer_poison_receipts (
    delivery_id TEXT NOT NULL,
    publication_id TEXT NOT NULL,
    consumer_group TEXT NOT NULL,
    source_stream TEXT NOT NULL,
    source_topic TEXT NOT NULL,
    source_partition INTEGER NOT NULL,
    source_offset INTEGER NOT NULL,
    payload BLOB NOT NULL,
    stable_error_code TEXT NOT NULL,
    delivery_attempt_count INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'reserved',
    publisher_id TEXT,
    lease_expires_at TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    published_at TEXT,
    acknowledged_at TEXT,
    PRIMARY KEY (consumer_group, delivery_id),
    UNIQUE (
        consumer_group,
        source_stream,
        source_topic,
        source_partition,
        source_offset
    ),
    CHECK (length(consumer_group) BETWEEN 1 AND 191),
    CHECK (length(source_stream) BETWEEN 1 AND 191),
    CHECK (length(source_topic) BETWEEN 1 AND 191),
    CHECK (source_partition > 0),
    CHECK (source_offset >= 0),
    CHECK (length(stable_error_code) BETWEEN 1 AND 191),
    CHECK (delivery_attempt_count > 0),
    CHECK (state IN ('reserved', 'publishing', 'published', 'acknowledged')),
    CHECK (
        (state = 'publishing' AND publisher_id IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR
        (state <> 'publishing' AND publisher_id IS NULL AND lease_expires_at IS NULL)
    ),
    CHECK (
        (state IN ('reserved', 'publishing') AND published_at IS NULL AND acknowledged_at IS NULL)
        OR
        (state = 'published' AND published_at IS NOT NULL AND acknowledged_at IS NULL)
        OR
        (state = 'acknowledged' AND published_at IS NOT NULL AND acknowledged_at IS NOT NULL)
    )
);

CREATE INDEX IF NOT EXISTS idx_iggy_consumer_poison_state
    ON iggy_consumer_poison_receipts (state, lease_expires_at, updated_at);
"#;
}

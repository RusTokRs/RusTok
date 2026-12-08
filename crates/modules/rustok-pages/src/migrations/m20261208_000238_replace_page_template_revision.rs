use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::{ConnectionTrait, DatabaseBackend, TransactionTrait};

/// Revisions are write preconditions, not historical sequence numbers. Give
/// each stored layout a fresh token without changing the layout or its bindings.
#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        replace_revision(manager, true).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        replace_revision(manager, false).await
    }
}

async fn replace_revision(manager: &SchemaManager<'_>, opaque: bool) -> Result<(), DbErr> {
    let tx = manager.get_connection().begin().await?;
    match (manager.get_database_backend(), opaque) {
        (DatabaseBackend::Postgres, true) => {
            tx.execute_unprepared(
                "ALTER TABLE page_templates DROP CONSTRAINT page_templates_revision_check, \
                 ALTER COLUMN revision DROP DEFAULT",
            )
            .await?;
            tx.execute_unprepared(
                "ALTER TABLE page_templates ALTER COLUMN revision TYPE UUID USING gen_random_uuid()",
            )
            .await?;
            tx.execute_unprepared(
                "ALTER TABLE page_templates ADD CONSTRAINT page_templates_revision_check \
                 CHECK (revision <> '00000000-0000-0000-0000-000000000000'::uuid)",
            )
            .await?;
        }
        (DatabaseBackend::Postgres, false) => {
            tx.execute_unprepared(
                "ALTER TABLE page_templates DROP CONSTRAINT page_templates_revision_check",
            )
            .await?;
            tx.execute_unprepared(
                "ALTER TABLE page_templates ALTER COLUMN revision TYPE BIGINT USING 1::bigint",
            )
            .await?;
            tx.execute_unprepared(
                "ALTER TABLE page_templates ALTER COLUMN revision SET DEFAULT 1, \
                 ADD CONSTRAINT page_templates_revision_check CHECK (revision > 0)",
            )
            .await?;
        }
        (DatabaseBackend::Sqlite, opaque) => {
            let (revision_column, new_value) = if opaque {
                (
                    "BLOB NOT NULL CHECK (typeof(revision) = 'blob' AND length(revision) = 16 \
                     AND revision <> zeroblob(16))",
                    "randomblob(16)",
                )
            } else {
                ("INTEGER NOT NULL DEFAULT 1 CHECK (revision > 0)", "1")
            };
            tx.execute_unprepared(&format!(
                "CREATE TABLE page_templates_revised (
                    tenant_id TEXT NOT NULL,
                    locale TEXT NOT NULL,
                    template_key TEXT NOT NULL,
                    header_symbol_ids TEXT NOT NULL,
                    footer_symbol_ids TEXT NOT NULL,
                    revision {revision_column},
                    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                    PRIMARY KEY (tenant_id, locale, template_key),
                    CHECK (template_key <> 'default')
                )",
            ))
            .await?;
            tx.execute_unprepared(&format!(
                "INSERT INTO page_templates_revised
                    (tenant_id, locale, template_key, header_symbol_ids, footer_symbol_ids,
                     revision, created_at, updated_at)
                 SELECT tenant_id, locale, template_key, header_symbol_ids, footer_symbol_ids,
                        {new_value}, created_at, updated_at FROM page_templates",
            ))
            .await?;
            tx.execute_unprepared("DROP TABLE page_templates").await?;
            tx.execute_unprepared("ALTER TABLE page_templates_revised RENAME TO page_templates")
                .await?;
        }
        (backend, _) => {
            return Err(DbErr::Custom(format!(
                "page template catalog does not support {backend:?}"
            )));
        }
    }
    tx.commit().await
}

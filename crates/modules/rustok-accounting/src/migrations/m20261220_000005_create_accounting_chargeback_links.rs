use sea_orm_migration::{prelude::*, sea_orm::DbBackend};

#[derive(DeriveMigrationName)]
pub(super) struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        for sql in [
            "CREATE TABLE accounting_chargeback_links (
                tenant_id UUID NOT NULL,
                journal_id UUID NOT NULL,
                capture_journal_id UUID NOT NULL CHECK (capture_journal_id <> journal_id),
                PRIMARY KEY (tenant_id, journal_id),
                FOREIGN KEY (tenant_id, journal_id) REFERENCES accounting_journal_transactions (tenant_id, id),
                FOREIGN KEY (tenant_id, capture_journal_id) REFERENCES accounting_journal_transactions (tenant_id, id)
            )",
            "CREATE INDEX accounting_chargeback_links_capture
                ON accounting_chargeback_links (tenant_id, capture_journal_id)",
            "CREATE UNIQUE INDEX accounting_linked_chargeback_document
                ON accounting_journal_transactions (tenant_id, document_type, document_id)
                WHERE document_operation_type = 'linked_chargeback'",
        ] {
            connection.execute_unprepared(sql).await?;
        }
        let sql: &[&str] = match manager.get_database_backend() {
            DbBackend::Postgres => &[
                "CREATE TRIGGER accounting_chargeback_links_immutable
                    BEFORE UPDATE OR DELETE ON accounting_chargeback_links FOR EACH ROW
                    EXECUTE FUNCTION accounting_reject_mutation()",
                "CREATE TRIGGER accounting_chargeback_links_immutable_truncate
                    BEFORE TRUNCATE ON accounting_chargeback_links FOR EACH STATEMENT
                    EXECUTE FUNCTION accounting_reject_mutation()",
            ],
            DbBackend::Sqlite => &[
                "CREATE TRIGGER accounting_chargeback_links_immutable_update
                    BEFORE UPDATE ON accounting_chargeback_links
                    BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END",
                "CREATE TRIGGER accounting_chargeback_links_immutable_delete
                    BEFORE DELETE ON accounting_chargeback_links
                    BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END",
                "CREATE TRIGGER accounting_chargeback_links_immutable_replace
                    BEFORE INSERT ON accounting_chargeback_links WHEN EXISTS (
                        SELECT 1 FROM accounting_chargeback_links
                        WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.journal_id
                    ) BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END",
            ],
            _ => return Err(DbErr::Custom("Unsupported accounting database".into())),
        };
        for statement in sql {
            connection.execute_unprepared(statement).await?;
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Accounting chargeback history cannot be dropped by rollback".into(),
        ))
    }
}

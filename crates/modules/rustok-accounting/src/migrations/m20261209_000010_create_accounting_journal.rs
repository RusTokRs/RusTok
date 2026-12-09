use sea_orm::DbBackend;
use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let connection = manager.get_connection();
        let db = manager.get_database_backend();
        if !matches!(db, DbBackend::Postgres | DbBackend::Sqlite) {
            return Err(DbErr::Custom(
                "Accounting supports PostgreSQL and SQLite".into(),
            ));
        }

        for sql in [
            "CREATE TABLE accounting_accounts (
                tenant_id UUID NOT NULL REFERENCES tenants(id),
                id UUID NOT NULL,
                code VARCHAR(64) NOT NULL CHECK (length(code) BETWEEN 1 AND 64),
                name VARCHAR(255) NOT NULL CHECK (length(name) BETWEEN 1 AND 255),
                account_type VARCHAR(16) NOT NULL CHECK (account_type IN ('asset', 'liability', 'equity', 'revenue', 'expense')),
                currency_code VARCHAR(3) CHECK (length(currency_code) = 3 AND upper(currency_code) = currency_code),
                is_active BOOLEAN NOT NULL DEFAULT TRUE,
                track_party BOOLEAN NOT NULL,
                track_contract BOOLEAN NOT NULL,
                track_item BOOLEAN NOT NULL,
                track_warehouse BOOLEAN NOT NULL,
                PRIMARY KEY (tenant_id, id),
                UNIQUE (tenant_id, code)
            )",
            "CREATE TABLE accounting_posting_rules (
                tenant_id UUID NOT NULL,
                document_type VARCHAR(64) NOT NULL CHECK (length(document_type) BETWEEN 1 AND 64),
                operation_type VARCHAR(64) NOT NULL CHECK (length(operation_type) BETWEEN 1 AND 64),
                debit_account_code VARCHAR(64) NOT NULL,
                credit_account_code VARCHAR(64) NOT NULL,
                description_template VARCHAR(1024),
                PRIMARY KEY (tenant_id, document_type, operation_type),
                CHECK (debit_account_code <> credit_account_code),
                FOREIGN KEY (tenant_id, debit_account_code) REFERENCES accounting_accounts (tenant_id, code),
                FOREIGN KEY (tenant_id, credit_account_code) REFERENCES accounting_accounts (tenant_id, code)
            )",
            "CREATE TABLE accounting_journal_transactions (
                tenant_id UUID NOT NULL REFERENCES tenants(id),
                id UUID NOT NULL,
                transaction_number VARCHAR(64) NOT NULL CHECK (length(transaction_number) BETWEEN 1 AND 64),
                document_type VARCHAR(64) NOT NULL CHECK (length(document_type) BETWEEN 1 AND 64),
                document_id UUID,
                description VARCHAR(1024),
                posted_at TIMESTAMP WITH TIME ZONE NOT NULL,
                reverses_id UUID,
                PRIMARY KEY (tenant_id, id),
                UNIQUE (tenant_id, transaction_number),
                UNIQUE (tenant_id, reverses_id),
                CHECK (reverses_id IS NULL OR reverses_id <> id),
                FOREIGN KEY (tenant_id, reverses_id) REFERENCES accounting_journal_transactions (tenant_id, id)
            )",
            "CREATE TABLE accounting_journal_sequences (
                tenant_id UUID PRIMARY KEY REFERENCES tenants(id),
                last_value BIGINT NOT NULL CHECK (last_value > 0)
            )",
            "CREATE TABLE accounting_journal_receipts (
                tenant_id UUID NOT NULL REFERENCES tenants(id),
                journal_id UUID NOT NULL,
                actor_kind VARCHAR(8) NOT NULL CHECK (actor_kind IN ('user', 'service', 'system')),
                actor_id VARCHAR(128) NOT NULL CHECK (length(actor_id) BETWEEN 1 AND 128),
                operation VARCHAR(16) NOT NULL CHECK (operation IN ('post', 'document', 'reverse')),
                operation_key VARCHAR(128) NOT NULL CHECK (length(operation_key) BETWEEN 1 AND 128),
                request_digest VARCHAR(71) NOT NULL,
                PRIMARY KEY (tenant_id, actor_kind, actor_id, operation, operation_key),
                UNIQUE (tenant_id, journal_id),
                FOREIGN KEY (tenant_id, journal_id) REFERENCES accounting_journal_transactions (tenant_id, id)
                    DEFERRABLE INITIALLY DEFERRED
            )",
            "CREATE TABLE accounting_journal_postings (
                tenant_id UUID NOT NULL,
                journal_id UUID NOT NULL,
                line_number INTEGER NOT NULL CHECK (line_number BETWEEN 1 AND 1000),
                id UUID NOT NULL,
                account_code VARCHAR(64) NOT NULL,
                direction VARCHAR(6) NOT NULL CHECK (direction IN ('debit', 'credit')),
                amount_minor BIGINT NOT NULL CHECK (amount_minor > 0),
                currency_code VARCHAR(3) NOT NULL CHECK (length(currency_code) = 3 AND upper(currency_code) = currency_code),
                party_id UUID,
                contract_id UUID,
                item_id UUID,
                warehouse_id UUID,
                description VARCHAR(1024),
                PRIMARY KEY (tenant_id, journal_id, line_number),
                UNIQUE (tenant_id, id),
                FOREIGN KEY (tenant_id, journal_id) REFERENCES accounting_journal_receipts (tenant_id, journal_id),
                FOREIGN KEY (tenant_id, account_code) REFERENCES accounting_accounts (tenant_id, code)
            )",
            "CREATE INDEX accounting_journal_account_turnover
                ON accounting_journal_postings (tenant_id, account_code, currency_code)",
        ] {
            connection.execute_unprepared(sql).await?;
        }

        match db {
            DbBackend::Postgres => {
                for sql in [
                    "CREATE FUNCTION accounting_reject_mutation() RETURNS trigger LANGUAGE plpgsql
                        AS $$ BEGIN
                            RAISE EXCEPTION 'Posted accounting records are immutable' USING ERRCODE = '23514';
                        END; $$",
                    "CREATE FUNCTION accounting_check_posting_insert() RETURNS trigger LANGUAGE plpgsql
                        AS $$ BEGIN
                            PERFORM 1 FROM accounting_journal_receipts WHERE tenant_id = NEW.tenant_id
                                AND journal_id = NEW.journal_id FOR UPDATE;
                            IF EXISTS (
                                SELECT 1 FROM accounting_journal_transactions WHERE tenant_id = NEW.tenant_id
                                    AND id = NEW.journal_id
                            ) THEN
                                RAISE EXCEPTION 'Posted accounting records are immutable' USING ERRCODE = '23514';
                            END IF;
                            RETURN NEW;
                        END; $$",
                    "CREATE TRIGGER accounting_posting_before_insert BEFORE INSERT ON accounting_journal_postings
                        FOR EACH ROW EXECUTE FUNCTION accounting_check_posting_insert()",
                ] {
                    connection.execute_unprepared(sql).await?;
                }
                let invalid = invalid_journal("NUMERIC");
                connection.execute_unprepared(&format!(
                    "CREATE FUNCTION accounting_seal_journal() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
                        PERFORM 1 FROM accounting_journal_receipts WHERE tenant_id = NEW.tenant_id
                            AND journal_id = NEW.id FOR UPDATE;
                        IF {invalid} THEN
                            RAISE EXCEPTION 'Invalid accounting journal' USING ERRCODE = '23514';
                        END IF;
                        RETURN NEW;
                    END; $$"
                )).await?;
                connection.execute_unprepared(
                    "CREATE TRIGGER accounting_seal_journal BEFORE INSERT ON accounting_journal_transactions
                        FOR EACH ROW EXECUTE FUNCTION accounting_seal_journal()"
                ).await?;
            }
            DbBackend::Sqlite => {
                connection.execute_unprepared(
                    "CREATE TRIGGER accounting_posting_before_insert BEFORE INSERT ON accounting_journal_postings
                        WHEN EXISTS (
                            SELECT 1 FROM accounting_journal_transactions WHERE tenant_id = NEW.tenant_id
                                AND id = NEW.journal_id
                        ) BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END"
                ).await?;
                connection.execute_unprepared(&format!(
                    "CREATE TRIGGER accounting_seal_journal BEFORE INSERT ON accounting_journal_transactions
                        WHEN {} BEGIN SELECT RAISE(ABORT, 'Invalid accounting journal'); END",
                    invalid_journal("INTEGER")
                )).await?;
                for sql in [
                    "CREATE TRIGGER accounting_receipt_replace_guard BEFORE INSERT ON accounting_journal_receipts
                        WHEN EXISTS (
                            SELECT 1 FROM accounting_journal_receipts old
                            WHERE old.tenant_id = NEW.tenant_id AND (
                                old.journal_id = NEW.journal_id OR (
                                    old.actor_kind = NEW.actor_kind AND old.actor_id = NEW.actor_id
                                    AND old.operation = NEW.operation AND old.operation_key = NEW.operation_key
                                )
                            )
                        ) BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END",
                    "CREATE TRIGGER accounting_header_replace_guard BEFORE INSERT ON accounting_journal_transactions
                        WHEN EXISTS (
                            SELECT 1 FROM accounting_journal_transactions old
                            WHERE old.tenant_id = NEW.tenant_id AND (
                                old.id = NEW.id OR old.transaction_number = NEW.transaction_number
                                OR old.reverses_id = NEW.reverses_id
                            )
                        ) BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END",
                    "CREATE TRIGGER accounting_posting_integer_guard BEFORE INSERT ON accounting_journal_postings
                        WHEN typeof(NEW.amount_minor) <> 'integer' OR typeof(NEW.line_number) <> 'integer'
                        BEGIN SELECT RAISE(ABORT, 'Accounting amounts and line numbers must be integers'); END",
                ] {
                    connection.execute_unprepared(sql).await?;
                }
            }
            _ => unreachable!("checked above"),
        };

        for table in [
            "accounting_journal_transactions",
            "accounting_journal_receipts",
            "accounting_journal_postings",
        ] {
            for event in ["UPDATE", "DELETE"] {
                let trigger = format!("{table}_immutable_{}", event.to_ascii_lowercase());
                let sql = match db {
                    DbBackend::Postgres => format!(
                        "CREATE TRIGGER {trigger} BEFORE {event} ON {table}
                         FOR EACH ROW EXECUTE FUNCTION accounting_reject_mutation()"
                    ),
                    DbBackend::Sqlite => format!(
                        "CREATE TRIGGER {trigger} BEFORE {event} ON {table}
                         BEGIN SELECT RAISE(ABORT, 'Posted accounting records are immutable'); END"
                    ),
                    _ => unreachable!("checked above"),
                };
                connection.execute_unprepared(&sql).await?;
            }
            if db == DbBackend::Postgres {
                connection
                    .execute_unprepared(&format!(
                        "CREATE TRIGGER {table}_immutable_truncate BEFORE TRUNCATE ON {table}
                     FOR EACH STATEMENT EXECUTE FUNCTION accounting_reject_mutation()"
                    ))
                    .await?;
            }
        }

        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        Err(DbErr::Custom(
            "Accounting journal history cannot be dropped by rollback".into(),
        ))
    }
}

fn invalid_journal(sum_type: &str) -> String {
    format!(
        "NOT EXISTS (
            SELECT 1 FROM accounting_journal_receipts
                WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.id
                    AND (operation = 'reverse') = (NEW.reverses_id IS NOT NULL)
        ) OR (
            SELECT count(*) FROM accounting_journal_postings
                WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.id
        ) < 2 OR EXISTS (
            SELECT 1 FROM accounting_journal_postings
                WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.id
                GROUP BY currency_code
                HAVING SUM(CASE WHEN direction = 'debit' THEN CAST(amount_minor AS {sum_type}) ELSE 0 END)
                    <> SUM(CASE WHEN direction = 'credit' THEN CAST(amount_minor AS {sum_type}) ELSE 0 END)
                    OR SUM(CASE WHEN direction = 'debit' THEN CAST(amount_minor AS {sum_type}) ELSE 0 END)
                        > 9223372036854775807
        ) OR (NEW.reverses_id IS NOT NULL AND (
            NOT EXISTS (
                SELECT 1 FROM accounting_journal_transactions
                    WHERE tenant_id = NEW.tenant_id AND id = NEW.reverses_id AND reverses_id IS NULL
            ) OR (
                SELECT count(*) FROM accounting_journal_postings
                    WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.id
            ) <> (
                SELECT count(*) FROM accounting_journal_postings
                    WHERE tenant_id = NEW.tenant_id AND journal_id = NEW.reverses_id
            ) OR EXISTS (
                SELECT 1 FROM accounting_journal_postings original
                    WHERE original.tenant_id = NEW.tenant_id AND original.journal_id = NEW.reverses_id
                    AND NOT EXISTS (
                        SELECT 1 FROM accounting_journal_postings inverse
                            WHERE inverse.tenant_id = original.tenant_id AND inverse.journal_id = NEW.id
                            AND inverse.line_number = original.line_number
                            AND inverse.account_code = original.account_code
                            AND inverse.direction <> original.direction
                            AND inverse.currency_code = original.currency_code
                            AND inverse.amount_minor = original.amount_minor
                            AND inverse.party_id IS NOT DISTINCT FROM original.party_id
                            AND inverse.contract_id IS NOT DISTINCT FROM original.contract_id
                            AND inverse.item_id IS NOT DISTINCT FROM original.item_id
                            AND inverse.warehouse_id IS NOT DISTINCT FROM original.warehouse_id
                    )
            )
        ))"
    )
}

use super::*;

const POSTGRES_GUARD: &str = r#"
CREATE OR REPLACE FUNCTION outbox_guard_consumer_completion() RETURNS TRIGGER LANGUAGE plpgsql AS $body$
DECLARE
    matched boolean;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'outbox consumer completion is immutable' USING ERRCODE = '23514';
    END IF;
    EXECUTE format('LOCK TABLE %I.outbox_consumer_positions IN ROW SHARE MODE NOWAIT', TG_TABLE_SCHEMA);
    EXECUTE format('SELECT true FROM %I.outbox_consumer_positions
        WHERE cursor_key = $1 AND outbox_event_id = $2 AND route = $3
          AND topic = $4 AND partition = $5 AND broker_offset = $6 FOR KEY SHARE NOWAIT', TG_TABLE_SCHEMA)
        INTO matched USING NEW.cursor_key, NEW.outbox_event_id, NEW.route, NEW.topic,
                           NEW.partition, NEW.broker_offset;
    IF matched IS DISTINCT FROM true THEN
        RAISE EXCEPTION 'outbox consumer completion requires its exact pending position' USING ERRCODE = '23514';
    END IF;
    RETURN NEW;
END $body$;

CREATE OR REPLACE TRIGGER outbox_consumer_completion_guard
BEFORE INSERT OR UPDATE OR DELETE ON outbox_consumer_completed_events
FOR EACH ROW EXECUTE FUNCTION outbox_guard_consumer_completion();

CREATE OR REPLACE TRIGGER outbox_consumer_completion_no_truncate
BEFORE TRUNCATE ON outbox_consumer_completed_events
FOR EACH STATEMENT EXECUTE FUNCTION outbox_guard_consumer_completion();
"#;

const SQLITE_GUARDS: &str = r#"
CREATE TRIGGER IF NOT EXISTS outbox_consumer_completion_insert_guard
BEFORE INSERT ON outbox_consumer_completed_events
BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM outbox_consumer_positions position
        WHERE position.cursor_key = NEW.cursor_key AND position.outbox_event_id = NEW.outbox_event_id
          AND position.route = NEW.route AND position.topic = NEW.topic
          AND position.partition = NEW.partition AND position.broker_offset = NEW.broker_offset
    ) THEN RAISE(ABORT, 'outbox consumer completion requires its exact pending position') END;
    SELECT CASE WHEN EXISTS (
        SELECT 1 FROM outbox_consumer_completed_events completed
        WHERE completed.cursor_key = NEW.cursor_key AND completed.outbox_event_id = NEW.outbox_event_id
    ) THEN RAISE(ABORT, 'outbox consumer completion is immutable') END;
END;

CREATE TRIGGER IF NOT EXISTS outbox_consumer_completion_update_guard
BEFORE UPDATE ON outbox_consumer_completed_events
BEGIN SELECT RAISE(ABORT, 'outbox consumer completion is immutable'); END;

CREATE TRIGGER IF NOT EXISTS outbox_consumer_completion_delete_guard
BEFORE DELETE ON outbox_consumer_completed_events
BEGIN SELECT RAISE(ABORT, 'outbox consumer completion is immutable'); END;
"#;

pub async fn create_outbox_consumer_completions(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let (digest_check, table_suffix, guards) = match txn.get_database_backend() {
        DbBackend::Postgres => ("envelope_digest ~ '^[0-9a-f]{64}$'", "", POSTGRES_GUARD),
        DbBackend::Sqlite => (
            "typeof(envelope_digest) = 'text' AND length(CAST(envelope_digest AS BLOB)) = 64
             AND instr(envelope_digest, char(0)) = 0 AND envelope_digest NOT GLOB '*[^0-9a-f]*'",
            " WITHOUT ROWID",
            SQLITE_GUARDS,
        ),
        _ => {
            return Err(DbErr::Migration(
                "unsupported Outbox completion backend".into(),
            ));
        }
    };
    txn.execute_unprepared(&format!(
        "CREATE TABLE IF NOT EXISTS outbox_consumer_completed_events (
            cursor_key VARCHAR(128) NOT NULL,
            outbox_event_id UUID NOT NULL,
            route VARCHAR(128) NOT NULL,
            topic VARCHAR(128) NOT NULL,
            partition BIGINT NOT NULL CHECK (partition BETWEEN 1 AND 4294967295),
            broker_offset BIGINT NOT NULL CHECK (broker_offset >= 0),
            envelope_digest VARCHAR(64) NOT NULL CHECK ({digest_check}),
            PRIMARY KEY (cursor_key, outbox_event_id)
        ){table_suffix}"
    ))
    .await?;
    txn.execute_unprepared(guards).await?;
    txn.commit().await
}

pub async fn drop_outbox_consumer_completions(manager: &SchemaManager<'_>) -> Result<(), DbErr> {
    let txn = manager.get_connection().begin().await?;
    let manager = SchemaManager::new(&txn);
    let backend = txn.get_database_backend();
    if manager
        .has_table("outbox_consumer_completed_events")
        .await?
    {
        let fence = match backend {
            DbBackend::Postgres => {
                "LOCK TABLE outbox_consumer_completed_events IN ACCESS EXCLUSIVE MODE NOWAIT"
            }
            DbBackend::Sqlite => {
                "UPDATE outbox_consumer_completed_events SET broker_offset = broker_offset WHERE 1 = 0"
            }
            _ => {
                return Err(DbErr::Migration(
                    "unsupported Outbox completion backend".into(),
                ));
            }
        };
        txn.execute_unprepared(fence).await?;
        if txn
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM outbox_consumer_completed_events LIMIT 1",
            ))
            .await?
            .is_some()
        {
            return Err(DbErr::Migration(
                "durable Outbox consumer completion evidence prevents rollback".into(),
            ));
        }
        txn.execute_unprepared("DROP TABLE outbox_consumer_completed_events")
            .await?;
        if backend == DbBackend::Postgres {
            txn.execute_unprepared("DROP FUNCTION IF EXISTS outbox_guard_consumer_completion()")
                .await?;
        }
    }
    txn.commit().await
}

#[derive(DeriveMigrationName)]
pub struct OutboxConsumerCompletionsMigration;

#[async_trait::async_trait]
impl MigrationTrait for OutboxConsumerCompletionsMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        create_outbox_consumer_completions(manager).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        drop_outbox_consumer_completions(manager).await
    }
}

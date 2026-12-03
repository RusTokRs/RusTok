use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

/// Publication and completion evidence for the standalone Iggy profile.
pub struct EventEvidenceMigration;

impl MigrationName for EventEvidenceMigration {
    fn name(&self) -> &str {
        "m20261203_000005_create_iggy_event_evidence"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for EventEvidenceMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager
            .get_connection()
            .execute_unprepared(
                "CREATE TABLE iggy_event_publications (
                    event_id uuid PRIMARY KEY CHECK (event_id <> '00000000-0000-0000-0000-000000000000'),
                    publication_hash bytea NOT NULL CHECK (octet_length(publication_hash) = 32)
                );
                CREATE TABLE iggy_module_completions (
                    route varchar(64) NOT NULL CHECK (length(route) = 64),
                    consumer_group varchar(255) NOT NULL CHECK (length(consumer_group) > 0),
                    topic varchar(255) NOT NULL CHECK (length(topic) > 0),
                    event_id uuid NOT NULL CHECK (event_id <> '00000000-0000-0000-0000-000000000000'),
                    partition bigint NOT NULL CHECK (partition > 0),
                    first_offset bigint NOT NULL CHECK (first_offset >= 0),
                    payload_hash bytea NOT NULL CHECK (octet_length(payload_hash) = 32),
                    PRIMARY KEY (route, consumer_group, topic, event_id)
                );
                CREATE FUNCTION iggy_guard_event_evidence() RETURNS trigger
                LANGUAGE plpgsql SET search_path = pg_catalog AS $$
                BEGIN
                    RAISE EXCEPTION 'Iggy event evidence is immutable';
                END;
                $$;
                CREATE TRIGGER iggy_event_publication_row_guard
                    BEFORE UPDATE OR DELETE ON iggy_event_publications
                    FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
                CREATE TRIGGER iggy_event_publication_truncate_guard
                    BEFORE TRUNCATE ON iggy_event_publications
                    FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();
                CREATE TRIGGER iggy_module_completion_row_guard
                    BEFORE UPDATE OR DELETE ON iggy_module_completions
                    FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
                CREATE TRIGGER iggy_module_completion_truncate_guard
                    BEFORE TRUNCATE ON iggy_module_completions
                    FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();",
            )
            .await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE iggy_event_publications, iggy_module_completions IN ACCESS EXCLUSIVE MODE;
                DO $$
                BEGIN
                    IF EXISTS (SELECT 1 FROM iggy_event_publications)
                       OR EXISTS (SELECT 1 FROM iggy_module_completions) THEN
                        RAISE EXCEPTION 'Retain Iggy event evidence during rollback';
                    END IF;
                END;
                $$;
                DROP TABLE iggy_event_publications, iggy_module_completions;
                DROP FUNCTION iggy_guard_event_evidence();",
            )
            .await?;
        Ok(())
    }
}

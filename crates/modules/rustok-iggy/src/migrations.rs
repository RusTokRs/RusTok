use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

/// The PostgreSQL Events journal schema in installation order. Hosts must
/// provision connector metadata separately and before this journal.
pub fn journal_migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
        Box::new(EventEvidenceMigration),
        Box::new(JournalCheckpointMigration),
        Box::new(JournalDrainMigration),
        Box::new(JournalRetirementMigration),
        Box::new(JournalRebindObservationMigration),
        Box::new(JournalPublicationGenerationMigration),
        Box::new(JournalClosedRebindMigration),
        Box::new(JournalSuccessorReleaseMigration),
        Box::new(JournalCompletionCompactionMigration),
        Box::new(JournalCheckpointFinalityMigration),
        Box::new(JournalFirstSubscriptionInventoryMigration),
        Box::new(JournalSubscriptionAdmissionKindMigration),
    ]
}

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

/// The durable acknowledgement boundary for the deployment's PostgreSQL journal.
pub struct JournalCheckpointMigration;

impl MigrationName for JournalCheckpointMigration {
    fn name(&self) -> &str {
        "m20261203_000006_create_iggy_journal_checkpoint"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalCheckpointMigration {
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
                "CREATE TABLE iggy_journal_checkpoint (
                    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                    slot_name name NOT NULL,
                    system_id text NOT NULL,
                    database_oid oid NOT NULL,
                    publication_oid oid NOT NULL,
                    broker_route varchar(64) CHECK (broker_route ~ '^[0-9a-f]{64}$'),
                    initial_lsn pg_lsn NOT NULL CHECK (initial_lsn > '0/0'),
                    admitted_lsn pg_lsn NOT NULL CHECK (admitted_lsn >= initial_lsn)
                );",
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
                "LOCK TABLE iggy_journal_checkpoint IN ACCESS EXCLUSIVE MODE;
                DO $$
                BEGIN
                    IF EXISTS (SELECT 1 FROM iggy_journal_checkpoint) THEN
                        RAISE EXCEPTION 'Retain the Iggy journal checkpoint during rollback';
                    END IF;
                END;
                $$;
                DROP TABLE iggy_journal_checkpoint;",
            )
            .await?;
        Ok(())
    }
}

/// Serializes closing Iggy write admission with in-flight publication reservations.
pub struct JournalDrainMigration;

impl MigrationName for JournalDrainMigration {
    fn name(&self) -> &str {
        "m20261206_000001_create_iggy_journal_admission"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalDrainMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "CREATE TABLE iggy_journal_admission (
                singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                drain_lsn pg_lsn CHECK (drain_lsn > '0/0')
            );
            INSERT INTO iggy_journal_admission DEFAULT VALUES;
            CREATE FUNCTION iggy_guard_journal_admission() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE
                admitted boolean;
            BEGIN
                EXECUTE format(
                    'SELECT drain_lsn IS NULL FROM %I.iggy_journal_admission WHERE singleton FOR SHARE',
                    TG_TABLE_SCHEMA
                ) INTO admitted;
                IF admitted IS DISTINCT FROM true THEN
                    RAISE EXCEPTION 'Iggy event journal write admission is closed' USING ERRCODE = '55000';
                END IF;
                RETURN NEW;
            END;
            $$;
            REVOKE ALL ON FUNCTION iggy_guard_journal_admission() FROM PUBLIC;
            CREATE TRIGGER iggy_event_publication_admission
                BEFORE INSERT ON iggy_event_publications
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_journal_admission();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_journal_admission IN ACCESS EXCLUSIVE MODE;
            DO $$
            BEGIN
                IF NOT EXISTS (SELECT 1 FROM iggy_journal_admission WHERE singleton AND drain_lsn IS NULL) THEN
                    RAISE EXCEPTION 'Reopen Iggy journal admission before rolling back its drain guard';
                END IF;
            END;
            $$;
            DROP TRIGGER iggy_event_publication_admission ON iggy_event_publications;
            DROP FUNCTION iggy_guard_journal_admission();
            DROP TABLE iggy_journal_admission;",
        ).await?;
        Ok(())
    }
}

/// Keeps the original journal permanently closed after Outbox takes ownership.
pub struct JournalRetirementMigration;

impl MigrationName for JournalRetirementMigration {
    fn name(&self) -> &str {
        "m20261206_000002_create_iggy_journal_retirement"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalRetirementMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "ALTER TABLE iggy_journal_admission ADD CONSTRAINT iggy_journal_admission_boundary
                UNIQUE (singleton, drain_lsn);
            CREATE TABLE iggy_journal_retirement (
                singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                drain_lsn pg_lsn NOT NULL CHECK (drain_lsn > '0/0'),
                route varchar(64) NOT NULL CHECK (route ~ '^[0-9a-f]{64}$'),
                actor uuid NOT NULL,
                retired_at timestamptz NOT NULL DEFAULT clock_timestamp(),
                consumer_boundaries jsonb NOT NULL CHECK (jsonb_typeof(consumer_boundaries) = 'array'),
                FOREIGN KEY (singleton, drain_lsn) REFERENCES iggy_journal_admission (singleton, drain_lsn)
            );
            CREATE TRIGGER iggy_journal_retirement_row_guard
                BEFORE UPDATE OR DELETE ON iggy_journal_retirement
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_journal_retirement_truncate_guard
                BEFORE TRUNCATE ON iggy_journal_retirement
                FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_retirement IN ACCESS EXCLUSIVE MODE;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_retirement) THEN
                    RAISE EXCEPTION 'Retain the Iggy journal retirement during rollback';
                END IF;
            END;
            $$;
            DROP TABLE iggy_journal_retirement;
            ALTER TABLE iggy_journal_admission DROP CONSTRAINT iggy_journal_admission_boundary;",
        ).await?;
        Ok(())
    }
}

/// Retains offline global settlement observations, never transition authority.
pub struct JournalRebindObservationMigration;

impl MigrationName for JournalRebindObservationMigration {
    fn name(&self) -> &str {
        "m20261211_000300_create_iggy_journal_rebind_observations"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalRebindObservationMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "CREATE TABLE iggy_journal_rebind_observations (
                observation_id uuid PRIMARY KEY CHECK (observation_id <> '00000000-0000-0000-0000-000000000000'),
                operator_id uuid NOT NULL CHECK (operator_id <> '00000000-0000-0000-0000-000000000000'),
                observed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
                evidence jsonb NOT NULL CHECK ((
                    jsonb_typeof(evidence) = 'object'
                    AND evidence->>'kind' = 'offline_journal_rebind_observation_v1'
                    AND evidence->>'old_route' ~ '^[0-9a-f]{64}$'
                    AND evidence->>'target_route' ~ '^[0-9a-f]{64}$'
                    AND evidence->>'old_route' <> evidence->>'target_route'
                    AND jsonb_typeof(evidence->'source'->'wal') = 'object'
                    AND jsonb_typeof(evidence->'old_groups') = 'array'
                    AND jsonb_typeof(evidence->'target_groups') = 'array'
                    AND jsonb_typeof(evidence->'owner_pairs') = 'array'
                ) IS TRUE)
            );
            CREATE TRIGGER iggy_journal_rebind_observation_row_guard
                BEFORE UPDATE OR DELETE ON iggy_journal_rebind_observations
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_journal_rebind_observation_truncate_guard
                BEFORE TRUNCATE ON iggy_journal_rebind_observations
                FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE iggy_journal_rebind_observations IN ACCESS EXCLUSIVE MODE;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_rebind_observations) THEN
                    RAISE EXCEPTION 'Retain Iggy journal rebind observations during rollback';
                END IF;
            END;
            $$;
            DROP TABLE iggy_journal_rebind_observations;",
            )
            .await?;
        Ok(())
    }
}

/// Record the publication's admitted route, generation and canonical topic.
/// Existing rows remain explicitly unscoped; never infer historical origin.
pub struct JournalPublicationGenerationMigration;

impl MigrationName for JournalPublicationGenerationMigration {
    fn name(&self) -> &str {
        "m20261211_000301_scope_iggy_journal_publications"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalPublicationGenerationMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_journal_checkpoint IN ACCESS EXCLUSIVE MODE NOWAIT;
            ALTER TABLE iggy_journal_checkpoint
                ADD COLUMN generation bigint NOT NULL DEFAULT 1 CHECK (generation > 0);
            ALTER TABLE iggy_event_publications
                ADD COLUMN journal_generation bigint,
                ADD COLUMN journal_route varchar(64),
                ADD COLUMN journal_topic varchar(255),
                ADD CONSTRAINT iggy_publication_scope_complete CHECK (
                    (journal_generation IS NULL AND journal_route IS NULL AND journal_topic IS NULL)
                    OR ((journal_generation > 0 AND journal_route ~ '^[0-9a-f]{64}$'
                        AND journal_topic IN ('domain', 'system', 'module-build')) IS TRUE)
                );
            CREATE FUNCTION iggy_guard_publication_scope() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE
                current_generation bigint;
                current_route text;
            BEGIN
                EXECUTE format(
                    'SELECT generation, broker_route FROM %I.iggy_journal_checkpoint WHERE singleton',
                    TG_TABLE_SCHEMA
                ) INTO current_generation, current_route;
                IF current_generation IS NULL OR current_route IS NULL
                   OR NEW.journal_topic IS NULL
                   OR NEW.journal_topic NOT IN ('domain', 'system', 'module-build')
                   OR NEW.journal_generation IS DISTINCT FROM current_generation
                   OR NEW.journal_route IS DISTINCT FROM current_route THEN
                    RAISE EXCEPTION 'Iggy publication requires its admitted journal scope' USING ERRCODE = '55000';
                END IF;
                RETURN NEW;
            END;
            $$;
            REVOKE ALL ON FUNCTION iggy_guard_publication_scope() FROM PUBLIC;
            CREATE TRIGGER iggy_event_publication_scope
                BEFORE INSERT ON iggy_event_publications
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_publication_scope();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_journal_checkpoint IN ACCESS EXCLUSIVE MODE NOWAIT;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_event_publications WHERE journal_generation IS NOT NULL)
                   OR EXISTS (SELECT 1 FROM iggy_journal_checkpoint WHERE generation <> 1) THEN
                    RAISE EXCEPTION 'Retain Iggy journal publication scope during rollback';
                END IF;
            END;
            $$;
            DROP TRIGGER iggy_event_publication_scope ON iggy_event_publications;
            DROP FUNCTION iggy_guard_publication_scope();
            ALTER TABLE iggy_event_publications DROP CONSTRAINT iggy_publication_scope_complete,
                DROP COLUMN journal_generation, DROP COLUMN journal_route, DROP COLUMN journal_topic;
            ALTER TABLE iggy_journal_checkpoint DROP COLUMN generation;",
        ).await?;
        Ok(())
    }
}

/// Atomic first route handover; the successor stays closed until a separate
/// activation protocol is implemented.
pub struct JournalClosedRebindMigration;

impl MigrationName for JournalClosedRebindMigration {
    fn name(&self) -> &str {
        "m20261211_000302_create_iggy_closed_journal_rebind"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalClosedRebindMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint IN ACCESS EXCLUSIVE MODE NOWAIT;
            CREATE TABLE iggy_journal_closed_rebind (
                singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                observation_id uuid NOT NULL UNIQUE REFERENCES iggy_journal_rebind_observations(observation_id),
                old_route varchar(64) NOT NULL CHECK (old_route ~ '^[0-9a-f]{64}$'),
                target_route varchar(64) NOT NULL CHECK (target_route ~ '^[0-9a-f]{64}$' AND target_route <> old_route),
                drain_lsn pg_lsn NOT NULL CHECK (drain_lsn > '0/0'),
                replay_floor pg_lsn NOT NULL CHECK (replay_floor >= drain_lsn),
                committed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
                FOREIGN KEY (singleton, drain_lsn) REFERENCES iggy_journal_admission(singleton, drain_lsn)
            );
            CREATE TRIGGER iggy_closed_rebind_row_guard
                BEFORE UPDATE OR DELETE ON iggy_journal_closed_rebind
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_closed_rebind_truncate_guard
                BEFORE TRUNCATE ON iggy_journal_closed_rebind
                FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE FUNCTION iggy_guard_checkpoint_generation() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE authorized boolean;
            BEGIN
                IF OLD.generation <> 1 THEN
                    RAISE EXCEPTION 'Iggy successor journal is closed pending activation';
                END IF;
                IF NEW.generation = OLD.generation AND
                   (NEW.broker_route IS NOT DISTINCT FROM OLD.broker_route OR
                    (OLD.broker_route IS NULL AND NEW.broker_route IS NOT NULL)) THEN
                    RETURN NEW;
                END IF;
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_closed_rebind r
                      WHERE r.singleton AND r.old_route = $1 AND r.target_route = $2
                        AND r.replay_floor = $3)',
                    TG_TABLE_SCHEMA
                ) INTO authorized USING OLD.broker_route, NEW.broker_route, OLD.admitted_lsn;
                IF NEW.generation <> 2 OR authorized IS DISTINCT FROM true
                   OR NEW.admitted_lsn IS DISTINCT FROM OLD.admitted_lsn
                   OR NEW.initial_lsn IS DISTINCT FROM OLD.initial_lsn
                   OR NEW.slot_name IS DISTINCT FROM OLD.slot_name
                   OR NEW.system_id IS DISTINCT FROM OLD.system_id
                   OR NEW.database_oid IS DISTINCT FROM OLD.database_oid
                   OR NEW.publication_oid IS DISTINCT FROM OLD.publication_oid THEN
                    RAISE EXCEPTION 'Iggy journal route change requires exact closed transition';
                END IF;
                RETURN NEW;
            END;
            $$;
            REVOKE ALL ON FUNCTION iggy_guard_checkpoint_generation() FROM PUBLIC;
            CREATE TRIGGER iggy_checkpoint_generation_guard
                BEFORE UPDATE ON iggy_journal_checkpoint
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_checkpoint_generation();
            CREATE TRIGGER iggy_checkpoint_delete_guard
                BEFORE DELETE ON iggy_journal_checkpoint
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_checkpoint_truncate_guard
                BEFORE TRUNCATE ON iggy_journal_checkpoint
                FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_closed_rebind IN ACCESS EXCLUSIVE MODE NOWAIT;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_closed_rebind)
                   OR EXISTS (SELECT 1 FROM iggy_journal_checkpoint WHERE generation <> 1) THEN
                    RAISE EXCEPTION 'Retain the committed Iggy journal transition';
                END IF;
            END;
            $$;
            DROP TRIGGER iggy_checkpoint_generation_guard ON iggy_journal_checkpoint;
            DROP TRIGGER iggy_checkpoint_delete_guard ON iggy_journal_checkpoint;
            DROP TRIGGER iggy_checkpoint_truncate_guard ON iggy_journal_checkpoint;
            DROP FUNCTION iggy_guard_checkpoint_generation();
            DROP TABLE iggy_journal_closed_rebind;",
        ).await?;
        Ok(())
    }
}

/// Preserve the historical drain boundary while authorizing exactly one
/// release of the first successor. All runtime scope remains generation-bound.
pub struct JournalSuccessorReleaseMigration;

impl MigrationName for JournalSuccessorReleaseMigration {
    fn name(&self) -> &str {
        "m20261211_000303_create_iggy_journal_successor_release"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalSuccessorReleaseMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_closed_rebind IN ACCESS EXCLUSIVE MODE NOWAIT;
            CREATE TABLE iggy_journal_successor_releases (
                observation_id uuid PRIMARY KEY REFERENCES iggy_journal_closed_rebind(observation_id),
                operator_id uuid NOT NULL CHECK (operator_id <> '00000000-0000-0000-0000-000000000000'),
                released_at timestamptz NOT NULL DEFAULT clock_timestamp()
            );
            CREATE TRIGGER iggy_successor_release_row_guard BEFORE UPDATE OR DELETE ON iggy_journal_successor_releases
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_successor_release_truncate_guard BEFORE TRUNCATE ON iggy_journal_successor_releases
                FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();
            ALTER TABLE iggy_journal_closed_rebind
                DROP CONSTRAINT iggy_journal_closed_rebind_singleton_drain_lsn_fkey,
                ADD FOREIGN KEY (singleton) REFERENCES iggy_journal_admission(singleton);
            CREATE FUNCTION iggy_guard_closed_rebind_boundary() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE exact boolean;
            BEGIN
                EXECUTE format('SELECT drain_lsn = $1 FROM %I.iggy_journal_admission WHERE singleton FOR SHARE', TG_TABLE_SCHEMA)
                    INTO exact USING NEW.drain_lsn;
                IF exact IS DISTINCT FROM true THEN
                    RAISE EXCEPTION 'Iggy closed handover requires exact current drain';
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE TRIGGER iggy_closed_rebind_boundary_guard BEFORE INSERT ON iggy_journal_closed_rebind
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_closed_rebind_boundary();
            CREATE FUNCTION iggy_guard_successor_release_admission() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE closed boolean;
            BEGIN
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_closed_rebind r
                        WHERE r.singleton AND NOT EXISTS
                        (SELECT 1 FROM %I.iggy_journal_successor_releases u WHERE u.observation_id = r.observation_id))',
                    TG_TABLE_SCHEMA, TG_TABLE_SCHEMA
                ) INTO closed;
                IF closed AND NEW.drain_lsn IS DISTINCT FROM OLD.drain_lsn THEN
                    RAISE EXCEPTION 'Iggy closed successor requires committed release';
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE TRIGGER iggy_successor_admission_guard BEFORE UPDATE ON iggy_journal_admission
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_successor_release_admission();
            CREATE FUNCTION iggy_guard_successor_release_insert() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE exact boolean;
            BEGIN
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_closed_rebind r
                    JOIN %I.iggy_journal_checkpoint c USING (singleton)
                    JOIN %I.iggy_journal_admission a USING (singleton)
                    WHERE r.observation_id = $1 AND c.generation = 2
                      AND c.broker_route = r.target_route AND c.admitted_lsn = r.replay_floor
                      AND a.drain_lsn = r.drain_lsn)',
                    TG_TABLE_SCHEMA, TG_TABLE_SCHEMA, TG_TABLE_SCHEMA
                ) INTO exact USING NEW.observation_id;
                IF exact IS DISTINCT FROM true THEN
                    RAISE EXCEPTION 'Iggy successor release requires exact closed checkpoint';
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE TRIGGER iggy_successor_release_insert_guard BEFORE INSERT ON iggy_journal_successor_releases
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_successor_release_insert();
            CREATE FUNCTION iggy_guard_successor_release_commit() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE opened boolean;
            BEGIN
                EXECUTE format('SELECT drain_lsn IS NULL FROM %I.iggy_journal_admission WHERE singleton', TG_TABLE_SCHEMA)
                    INTO opened;
                IF opened IS DISTINCT FROM true THEN
                    RAISE EXCEPTION 'Iggy successor release must open admission in the same transaction';
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE CONSTRAINT TRIGGER iggy_successor_release_commit_guard
                AFTER INSERT ON iggy_journal_successor_releases DEFERRABLE INITIALLY DEFERRED
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_successor_release_commit();
            REVOKE ALL ON FUNCTION iggy_guard_closed_rebind_boundary(), iggy_guard_successor_release_admission(),
                iggy_guard_successor_release_insert(), iggy_guard_successor_release_commit() FROM PUBLIC;
            CREATE OR REPLACE FUNCTION iggy_guard_checkpoint_generation() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE authorized boolean;
            BEGIN
                IF OLD.generation = 2 THEN
                    EXECUTE format(
                        'SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_successor_releases u
                         JOIN %I.iggy_journal_closed_rebind r USING (observation_id)
                         WHERE r.singleton AND r.target_route = $1 AND $2 >= r.replay_floor)',
                        TG_TABLE_SCHEMA, TG_TABLE_SCHEMA
                    ) INTO authorized USING OLD.broker_route, OLD.admitted_lsn;
                    IF authorized IS DISTINCT FROM true OR NEW.generation <> 2
                       OR NEW.broker_route IS DISTINCT FROM OLD.broker_route
                       OR NEW.admitted_lsn < OLD.admitted_lsn
                       OR NEW.initial_lsn IS DISTINCT FROM OLD.initial_lsn
                       OR NEW.slot_name IS DISTINCT FROM OLD.slot_name
                       OR NEW.system_id IS DISTINCT FROM OLD.system_id
                       OR NEW.database_oid IS DISTINCT FROM OLD.database_oid
                       OR NEW.publication_oid IS DISTINCT FROM OLD.publication_oid THEN
                        RAISE EXCEPTION 'Iggy successor checkpoint scope or replay floor violation';
                    END IF;
                    RETURN NEW;
                ELSIF OLD.generation <> 1 THEN
                    RAISE EXCEPTION 'Unsupported Iggy journal generation';
                END IF;
                IF NEW.generation = OLD.generation AND
                   (NEW.broker_route IS NOT DISTINCT FROM OLD.broker_route OR
                    (OLD.broker_route IS NULL AND NEW.broker_route IS NOT NULL)) THEN
                    RETURN NEW;
                END IF;
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_closed_rebind r
                      WHERE r.singleton AND r.old_route = $1 AND r.target_route = $2
                        AND r.replay_floor = $3)',
                    TG_TABLE_SCHEMA
                ) INTO authorized USING OLD.broker_route, NEW.broker_route, OLD.admitted_lsn;
                IF NEW.generation <> 2 OR authorized IS DISTINCT FROM true
                   OR NEW.admitted_lsn IS DISTINCT FROM OLD.admitted_lsn
                   OR NEW.initial_lsn IS DISTINCT FROM OLD.initial_lsn
                   OR NEW.slot_name IS DISTINCT FROM OLD.slot_name
                   OR NEW.system_id IS DISTINCT FROM OLD.system_id
                   OR NEW.database_oid IS DISTINCT FROM OLD.database_oid
                   OR NEW.publication_oid IS DISTINCT FROM OLD.publication_oid THEN
                    RAISE EXCEPTION 'Iggy journal route change requires exact closed transition';
                END IF;
                RETURN NEW;
            END;
            $$;",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_closed_rebind, iggy_journal_successor_releases IN ACCESS EXCLUSIVE MODE NOWAIT;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_successor_releases) THEN
                    RAISE EXCEPTION 'Retain the committed Iggy successor release';
                END IF;
            END;
            $$;
            DROP TRIGGER iggy_closed_rebind_boundary_guard ON iggy_journal_closed_rebind;
            DROP TRIGGER iggy_successor_admission_guard ON iggy_journal_admission;
            DROP FUNCTION iggy_guard_closed_rebind_boundary();
            DROP FUNCTION iggy_guard_successor_release_admission();
            DROP TABLE iggy_journal_successor_releases;
            DROP FUNCTION iggy_guard_successor_release_insert();
            DROP FUNCTION iggy_guard_successor_release_commit();
            ALTER TABLE iggy_journal_closed_rebind DROP CONSTRAINT iggy_journal_closed_rebind_singleton_fkey,
                ADD FOREIGN KEY (singleton, drain_lsn) REFERENCES iggy_journal_admission(singleton, drain_lsn);
            CREATE OR REPLACE FUNCTION iggy_guard_checkpoint_generation() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog AS $$
            DECLARE authorized boolean;
            BEGIN
                IF OLD.generation <> 1 THEN
                    RAISE EXCEPTION 'Iggy successor journal is closed pending activation';
                END IF;
                IF NEW.generation = OLD.generation AND
                   (NEW.broker_route IS NOT DISTINCT FROM OLD.broker_route OR
                    (OLD.broker_route IS NULL AND NEW.broker_route IS NOT NULL)) THEN
                    RETURN NEW;
                END IF;
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_closed_rebind r
                      WHERE r.singleton AND r.old_route = $1 AND r.target_route = $2
                        AND r.replay_floor = $3)',
                    TG_TABLE_SCHEMA
                ) INTO authorized USING OLD.broker_route, NEW.broker_route, OLD.admitted_lsn;
                IF NEW.generation <> 2 OR authorized IS DISTINCT FROM true
                   OR NEW.admitted_lsn IS DISTINCT FROM OLD.admitted_lsn
                   OR NEW.initial_lsn IS DISTINCT FROM OLD.initial_lsn
                   OR NEW.slot_name IS DISTINCT FROM OLD.slot_name
                   OR NEW.system_id IS DISTINCT FROM OLD.system_id
                   OR NEW.database_oid IS DISTINCT FROM OLD.database_oid
                   OR NEW.publication_oid IS DISTINCT FROM OLD.publication_oid THEN
                    RAISE EXCEPTION 'Iggy journal route change requires exact closed transition';
                END IF;
                RETURN NEW;
            END;
            $$;",
        ).await?;
        Ok(())
    }
}

/// Losslessly folds retired host completions into their permanent publication
/// identities. No owner or neutral receipt lifecycle is changed.
pub struct JournalCompletionCompactionMigration;

impl MigrationName for JournalCompletionCompactionMigration {
    fn name(&self) -> &str {
        "m20261211_000304_compact_retired_iggy_completions"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalCompletionCompactionMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement,
                        iggy_event_publications, iggy_module_completions IN ACCESS EXCLUSIVE MODE NOWAIT;
            ALTER TABLE iggy_event_publications
                ADD COLUMN completion_partition bigint,
                ADD COLUMN completion_offset bigint,
                ADD COLUMN completion_hash bytea,
                ADD COLUMN completion_legacy_topic varchar(255),
                ADD CONSTRAINT iggy_compacted_completion_complete CHECK (
                    (completion_partition IS NULL AND completion_offset IS NULL
                        AND completion_hash IS NULL AND completion_legacy_topic IS NULL)
                    OR ((completion_partition > 0 AND completion_offset >= 0
                        AND octet_length(completion_hash) = 32
                        AND ((journal_topic IS NULL AND completion_legacy_topic IN ('domain', 'system', 'module-build'))
                             OR (journal_topic IS NOT NULL AND completion_legacy_topic IS NULL))) IS TRUE)
                );
            CREATE VIEW iggy_host_completion_evidence WITH (security_invoker = true) AS
                SELECT route, consumer_group, topic, event_id, partition, first_offset, payload_hash
                FROM iggy_module_completions
                UNION ALL
                SELECT COALESCE(p.journal_route, r.old_route), 'rustok-events-journal',
                       COALESCE(p.journal_topic, p.completion_legacy_topic),
                       p.event_id, p.completion_partition, p.completion_offset, p.completion_hash
                FROM iggy_event_publications p CROSS JOIN iggy_journal_closed_rebind r
                WHERE r.singleton AND p.completion_partition IS NOT NULL;

            CREATE FUNCTION iggy_guard_publication_compaction() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog SET row_security = off AS $$
            DECLARE
                predecessor text;
                exact boolean;
            BEGIN
                IF TG_OP = 'INSERT' THEN
                    IF NEW.completion_partition IS NOT NULL OR NEW.completion_offset IS NOT NULL
                       OR NEW.completion_hash IS NOT NULL OR NEW.completion_legacy_topic IS NOT NULL THEN
                        RAISE EXCEPTION 'Iggy publication cannot insert compacted evidence';
                    END IF;
                    RETURN NEW;
                END IF;
                IF OLD.completion_partition IS NOT NULL
                   OR NEW.completion_partition IS NULL
                   OR ROW(NEW.event_id, NEW.publication_hash, NEW.journal_generation, NEW.journal_route, NEW.journal_topic)
                      IS DISTINCT FROM ROW(OLD.event_id, OLD.publication_hash, OLD.journal_generation, OLD.journal_route, OLD.journal_topic) THEN
                    RAISE EXCEPTION 'Iggy publication identity and compacted evidence are immutable';
                END IF;
                EXECUTE format(
                    'SELECT r.old_route FROM %1$I.iggy_journal_closed_rebind r
                     JOIN %1$I.iggy_journal_successor_releases u USING (observation_id)
                     JOIN %1$I.iggy_journal_checkpoint c USING (singleton)
                     JOIN %1$I.iggy_journal_admission a USING (singleton)
                     JOIN %1$I.iggy_journal_retirement t USING (singleton)
                     WHERE r.singleton AND c.generation = 2 AND c.broker_route = r.target_route
                       AND t.route = r.target_route AND t.drain_lsn = a.drain_lsn
                       AND t.drain_lsn > r.replay_floor AND c.admitted_lsn >= t.drain_lsn',
                    TG_TABLE_SCHEMA
                ) INTO predecessor;
                IF predecessor IS NULL THEN
                    RAISE EXCEPTION 'Iggy completion compaction requires a retired released successor';
                END IF;
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %I.iggy_module_completions
                     WHERE event_id = $1 AND route = $2 AND consumer_group = ''rustok-events-journal''
                       AND topic = $3 AND partition = $4 AND first_offset = $5 AND payload_hash = $6)',
                    TG_TABLE_SCHEMA
                ) INTO exact USING NEW.event_id, COALESCE(NEW.journal_route, predecessor),
                    COALESCE(NEW.journal_topic, NEW.completion_legacy_topic),
                    NEW.completion_partition, NEW.completion_offset, NEW.completion_hash;
                IF exact IS DISTINCT FROM true THEN
                    RAISE EXCEPTION 'Iggy compacted evidence must exactly match its completion';
                END IF;
                RETURN NEW;
            END;
            $$;

            CREATE FUNCTION iggy_guard_completion_mutation() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog SET row_security = off AS $$
            DECLARE
                fenced boolean;
                exact boolean;
            BEGIN
                IF TG_OP = 'INSERT' THEN
                    EXECUTE format('SELECT singleton FROM %I.iggy_journal_admission WHERE singleton FOR SHARE NOWAIT',
                                   TG_TABLE_SCHEMA) INTO fenced;
                    EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_retirement)',
                                   TG_TABLE_SCHEMA) INTO exact;
                    IF fenced IS DISTINCT FROM true OR exact IS DISTINCT FROM false THEN
                        RAISE EXCEPTION 'Iggy retired journal cannot record new completions';
                    END IF;
                    RETURN NEW;
                END IF;
                EXECUTE format(
                    'SELECT EXISTS (SELECT 1 FROM %1$I.iggy_event_publications p
                     CROSS JOIN %1$I.iggy_journal_closed_rebind r
                     WHERE r.singleton AND p.event_id = $1 AND COALESCE(p.journal_route, r.old_route) = $2
                       AND $3 = ''rustok-events-journal'' AND COALESCE(p.journal_topic, p.completion_legacy_topic) = $4
                       AND p.completion_partition = $5 AND p.completion_offset = $6 AND p.completion_hash = $7)',
                    TG_TABLE_SCHEMA
                ) INTO exact USING OLD.event_id, OLD.route, OLD.consumer_group, OLD.topic,
                    OLD.partition, OLD.first_offset, OLD.payload_hash;
                IF exact IS DISTINCT FROM true THEN
                    RAISE EXCEPTION 'Iggy completion deletion requires exact permanent compacted evidence';
                END IF;
                RETURN OLD;
            END;
            $$;

            CREATE FUNCTION iggy_finish_completion_compaction() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog SET row_security = off AS $$
            DECLARE removed bigint;
            BEGIN
                EXECUTE format(
                    'DELETE FROM %1$I.iggy_module_completions c USING %1$I.iggy_journal_closed_rebind r
                     WHERE r.singleton AND c.event_id = $1 AND c.route = COALESCE($2, r.old_route)
                       AND c.consumer_group = ''rustok-events-journal'' AND c.topic = $3
                       AND c.partition = $4 AND c.first_offset = $5 AND c.payload_hash = $6',
                    TG_TABLE_SCHEMA
                ) USING NEW.event_id, NEW.journal_route, COALESCE(NEW.journal_topic, NEW.completion_legacy_topic),
                    NEW.completion_partition, NEW.completion_offset, NEW.completion_hash;
                GET DIAGNOSTICS removed = ROW_COUNT;
                IF removed <> 1 THEN
                    RAISE EXCEPTION 'Iggy completion transfer did not delete exactly one matching row';
                END IF;
                RETURN NEW;
            END;
            $$;

            DROP TRIGGER iggy_event_publication_row_guard ON iggy_event_publications;
            CREATE TRIGGER iggy_event_publication_row_guard BEFORE DELETE ON iggy_event_publications
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_publication_compaction_guard BEFORE INSERT OR UPDATE ON iggy_event_publications
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_publication_compaction();
            CREATE TRIGGER iggy_publication_compaction_finish AFTER UPDATE ON iggy_event_publications
                FOR EACH ROW EXECUTE FUNCTION iggy_finish_completion_compaction();
            DROP TRIGGER iggy_module_completion_row_guard ON iggy_module_completions;
            CREATE TRIGGER iggy_module_completion_row_guard BEFORE UPDATE ON iggy_module_completions
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_completion_mutation_guard BEFORE INSERT OR DELETE ON iggy_module_completions
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_completion_mutation();
            REVOKE ALL ON FUNCTION iggy_guard_publication_compaction(), iggy_guard_completion_mutation(),
                iggy_finish_completion_compaction() FROM PUBLIC;",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_event_publications, iggy_module_completions IN ACCESS EXCLUSIVE MODE NOWAIT;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_event_publications WHERE completion_partition IS NOT NULL) THEN
                    RAISE EXCEPTION 'Retain compacted Iggy completion evidence during rollback';
                END IF;
            END;
            $$;
            DROP VIEW iggy_host_completion_evidence;
            DROP TRIGGER iggy_publication_compaction_guard ON iggy_event_publications;
            DROP TRIGGER iggy_publication_compaction_finish ON iggy_event_publications;
            DROP TRIGGER iggy_completion_mutation_guard ON iggy_module_completions;
            DROP FUNCTION iggy_guard_publication_compaction(), iggy_guard_completion_mutation(),
                iggy_finish_completion_compaction();
            DROP TRIGGER iggy_event_publication_row_guard ON iggy_event_publications;
            CREATE TRIGGER iggy_event_publication_row_guard BEFORE UPDATE OR DELETE ON iggy_event_publications
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            DROP TRIGGER iggy_module_completion_row_guard ON iggy_module_completions;
            CREATE TRIGGER iggy_module_completion_row_guard BEFORE UPDATE OR DELETE ON iggy_module_completions
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            ALTER TABLE iggy_event_publications DROP CONSTRAINT iggy_compacted_completion_complete,
                DROP COLUMN completion_partition, DROP COLUMN completion_offset,
                DROP COLUMN completion_hash, DROP COLUMN completion_legacy_topic;",
        ).await?;
        Ok(())
    }
}

/// Freeze the checkpoint after retirement and preserve its original identity
/// even on generation 1. Generation transitions remain governed by the
/// existing transition/release trigger.
pub struct JournalCheckpointFinalityMigration;

impl MigrationName for JournalCheckpointFinalityMigration {
    fn name(&self) -> &str {
        "m20261211_000305_fence_retired_iggy_checkpoint"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalCheckpointFinalityMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN ACCESS EXCLUSIVE MODE NOWAIT;
            CREATE FUNCTION iggy_guard_checkpoint_finality() RETURNS trigger
            LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog SET row_security = off AS $$
            DECLARE retired boolean;
            BEGIN
                EXECUTE format('SELECT EXISTS (SELECT 1 FROM %I.iggy_journal_retirement)', TG_TABLE_SCHEMA)
                    INTO retired;
                IF retired IS DISTINCT FROM false THEN
                    RAISE EXCEPTION 'Iggy retired checkpoint is immutable';
                END IF;
                IF TG_OP = 'UPDATE' THEN
                    IF NEW.slot_name IS DISTINCT FROM OLD.slot_name
                       OR NEW.system_id IS DISTINCT FROM OLD.system_id
                       OR NEW.database_oid IS DISTINCT FROM OLD.database_oid
                       OR NEW.publication_oid IS DISTINCT FROM OLD.publication_oid
                       OR NEW.initial_lsn IS DISTINCT FROM OLD.initial_lsn
                       OR NEW.admitted_lsn < OLD.admitted_lsn THEN
                        RAISE EXCEPTION 'Iggy checkpoint identity and admitted WAL floor are immutable';
                    END IF;
                END IF;
                RETURN NEW;
            END;
            $$;
            CREATE TRIGGER iggy_checkpoint_finality_guard BEFORE INSERT OR UPDATE ON iggy_journal_checkpoint
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_checkpoint_finality();
            REVOKE ALL ON FUNCTION iggy_guard_checkpoint_finality() FROM PUBLIC;",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN ACCESS EXCLUSIVE MODE NOWAIT;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_checkpoint)
                   OR EXISTS (SELECT 1 FROM iggy_journal_retirement) THEN
                    RAISE EXCEPTION 'Retain Iggy checkpoint finality for initialized journals';
                END IF;
            END;
            $$;
            DROP TRIGGER iggy_checkpoint_finality_guard ON iggy_journal_checkpoint;
            DROP FUNCTION iggy_guard_checkpoint_finality();",
        ).await?;
        Ok(())
    }
}

/// One immutable enrollment of the original journal's physical subscription
/// inventory. Generation two continues to use the released rebind evidence.
pub struct JournalFirstSubscriptionInventoryMigration;

impl MigrationName for JournalFirstSubscriptionInventoryMigration {
    fn name(&self) -> &str {
        "m20261212_000390_create_iggy_first_subscription_inventory"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalFirstSubscriptionInventoryMigration {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager.get_connection().execute_unprepared(
            "CREATE TABLE iggy_journal_first_subscription_inventory (
                singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
                route varchar(64) NOT NULL CHECK (route ~ '^[0-9a-f]{64}$'),
                operator_id uuid NOT NULL CHECK (operator_id <> '00000000-0000-0000-0000-000000000000'),
                recorded_at timestamptz NOT NULL DEFAULT clock_timestamp(),
                boundaries jsonb NOT NULL CHECK ((
                    jsonb_typeof(boundaries) = 'array' AND jsonb_array_length(boundaries) > 0
                ) IS TRUE)
            );
            CREATE TRIGGER iggy_first_subscription_inventory_row_guard
                BEFORE UPDATE OR DELETE ON iggy_journal_first_subscription_inventory
                FOR EACH ROW EXECUTE FUNCTION iggy_guard_event_evidence();
            CREATE TRIGGER iggy_first_subscription_inventory_truncate_guard
                BEFORE TRUNCATE ON iggy_journal_first_subscription_inventory
                FOR EACH STATEMENT EXECUTE FUNCTION iggy_guard_event_evidence();",
        ).await?;
        Ok(())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() != DbBackend::Postgres {
            return Ok(());
        }
        manager
            .get_connection()
            .execute_unprepared(
                "LOCK TABLE iggy_journal_first_subscription_inventory IN ACCESS EXCLUSIVE MODE;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_first_subscription_inventory) THEN
                    RAISE EXCEPTION 'Retain the admitted Iggy subscription inventory';
                END IF;
            END;
            $$;
            DROP TABLE iggy_journal_first_subscription_inventory;",
            )
            .await?;
        Ok(())
    }
}

/// Distinguish pristine enrollment from an explicitly settled historical
/// baseline without rewriting the existing immutable inventory.
pub struct JournalSubscriptionAdmissionKindMigration;

impl MigrationName for JournalSubscriptionAdmissionKindMigration {
    fn name(&self) -> &str {
        "m20261212_000391_scope_iggy_subscription_admission_kind"
    }
}

#[async_trait::async_trait]
impl MigrationTrait for JournalSubscriptionAdmissionKindMigration {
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
                "ALTER TABLE iggy_journal_first_subscription_inventory
                ADD COLUMN admission_kind text NOT NULL DEFAULT 'fresh'
                    CHECK (admission_kind IN ('fresh', 'historical'));",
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
                "LOCK TABLE iggy_journal_first_subscription_inventory IN ACCESS EXCLUSIVE MODE;
            DO $$
            BEGIN
                IF EXISTS (SELECT 1 FROM iggy_journal_first_subscription_inventory
                           WHERE admission_kind <> 'fresh') THEN
                    RAISE EXCEPTION 'Retain historical Iggy subscription admission evidence';
                END IF;
            END;
            $$;
            ALTER TABLE iggy_journal_first_subscription_inventory DROP COLUMN admission_kind;",
            )
            .await?;
        Ok(())
    }
}

#![cfg(feature = "iggy")]

use pgwire_replication::{config::ReplicationConfig, lsn::Lsn};
use rustok_core::events::{
    DomainEvent, EventTransport, TransactionalEventBus, TransactionalEventWriter,
};
use rustok_events::{
    ContractEventEnvelope, ContractEventPayload, EventEnvelope, InventorySourceEvent,
};
use rustok_iggy::{
    ExternalConfig, IggyConfig, IggyDrainObserver, IggyMode, IggyTransport, TopologyConfig,
    migrations::{
        EventEvidenceMigration, JournalCheckpointFinalityMigration, JournalCheckpointMigration,
        JournalClosedRebindMigration, JournalCompletionCompactionMigration, JournalDrainMigration,
        JournalFirstSubscriptionInventoryMigration, JournalPublicationGenerationMigration,
        JournalRebindObservationMigration, JournalRetirementMigration,
        JournalSubscriptionAdmissionKindMigration, JournalSuccessorReleaseMigration,
    },
    postgres_journal::{JOURNAL_MODULE_GROUP, PostgresEventJournal, PostgresJournalTransport},
};
use sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use std::{error::Error, num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::{process::Command, sync::watch};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
#[ignore = "requires PostgreSQL schema creation privileges"]
async fn full_journal_schema_provisions_current_delivery_without_outbox() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let tx = db.begin().await?;
    let schema = format!("journal_full_{}", Uuid::new_v4().simple());
    tx.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    let manager = SchemaManager::new(&tx);
    for migration in rustok_iggy::migrations::journal_migrations() {
        migration.up(&manager).await?;
    }
    assert!(!manager.has_table("sys_events").await?);
    for sql in [
        "SELECT generation, broker_route FROM iggy_journal_checkpoint LIMIT 0",
        "SELECT publication_hash, journal_generation, journal_route, journal_topic
         FROM iggy_event_publications LIMIT 0",
        "SELECT 1 FROM iggy_host_completion_evidence LIMIT 0",
    ] {
        tx.execute_unprepared(sql).await?;
    }
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn journal_writer_rejects_sqlite() -> TestResult<()> {
    let db = Database::connect("sqlite::memory:").await?;
    EventEvidenceMigration.up(&SchemaManager::new(&db)).await?;
    JournalCheckpointMigration
        .up(&SchemaManager::new(&db))
        .await?;
    JournalDrainMigration.up(&SchemaManager::new(&db)).await?;
    assert!(
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT 1 FROM sqlite_master
             WHERE name IN ('iggy_event_publications', 'iggy_journal_checkpoint', 'iggy_journal_admission')",
        ))
        .await?
        .is_none()
    );
    let txn = db.begin().await?;
    let result = PostgresEventJournal::new("fixture")?
        .append_root(&txn, product_updated(Uuid::new_v4()))
        .await;
    assert!(matches!(result, Err(rustok_core::Error::Validation(_))));
    txn.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL schema creation privileges"]
async fn journal_rejects_historical_outbox_publication_identity() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let tx = db.begin().await?;
    let schema = format!("journal_old_outbox_{}", Uuid::new_v4().simple());
    tx.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    // The permanent Outbox UUID survives source retention. No Outbox relay,
    // source table, replication slot or broker is required for this refusal.
    tx.execute_unprepared("CREATE TABLE outbox_event_identities (event_id uuid PRIMARY KEY)")
        .await?;
    let envelope = product_updated(Uuid::new_v4());
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO outbox_event_identities VALUES ($1)",
        [envelope.id.into()],
    ))
    .await?;
    let error = PostgresEventJournal::new("fixture")?
        .append_root(&tx, envelope)
        .await
        .expect_err("historical identity must not be republished");
    assert!(matches!(error, rustok_core::Error::Validation(message)
        if message.contains("conflicts with an existing identity")));
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL schema creation privileges and two connections"]
async fn journal_consumer_operation_excludes_offline_settlement_and_retirement() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let schema = format!("journal_ack_fence_{}", Uuid::new_v4().simple());
    let fixture = db.begin().await?;
    fixture
        .execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
        ))
        .await?;
    let manager = SchemaManager::new(&fixture);
    EventEvidenceMigration.up(&manager).await?;
    JournalCheckpointMigration.up(&manager).await?;
    JournalDrainMigration.up(&manager).await?;
    JournalRetirementMigration.up(&manager).await?;
    // Legacy generation-1 publication: the exact digest is still required
    // by the independent Module Build dispatcher's ACK fence.
    let tenant = Uuid::new_v4();
    let envelope = ContractEventEnvelope::from_root_envelope(EventEnvelope::new(
        tenant,
        Some(Uuid::new_v4()),
        DomainEvent::ModuleBuildQueued {
            request_id: Uuid::new_v4(),
            tenant_id: tenant,
            project_id: "journal-ack-fence".to_owned(),
            attempt: 1,
        },
    ))?;
    fixture
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iggy_event_publications (event_id, publication_hash) VALUES ($1, $2)",
            [
                envelope.id().into(),
                rustok_iggy::postgres_journal::publication_hash(&envelope)?.into(),
            ],
        ))
        .await?;
    JournalPublicationGenerationMigration.up(&manager).await?;
    let route = "a".repeat(64);
    fixture.execute_unprepared(&format!(
        "INSERT INTO iggy_journal_checkpoint
            (slot_name, system_id, database_oid, publication_oid, broker_route, initial_lsn, admitted_lsn)
         VALUES ('fixture', 'system', 1, 1, '{route}', '0/10', '0/30');
         UPDATE iggy_journal_admission SET drain_lsn = '0/20' WHERE singleton"
    )).await?;
    fixture.commit().await?;
    let result: TestResult<()> = async {
        let open = || async {
            let tx = db.begin().await?;
            tx.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED").await?;
            tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}")).await?;
            Ok::<_, sea_orm::DbErr>(tx)
        };
        // Closed writer admission is intentional: draining consumers must
        // still ACK, while the maintenance observer cannot settle in flight.
        let ack = open().await?;
        PostgresJournalTransport::verify_consumer_publication_on(&ack, &route, 1, &envelope).await?;
        let settlement = open().await?;
        assert!(settlement.execute_unprepared(
            "LOCK TABLE iggy_journal_admission IN SHARE MODE NOWAIT"
        ).await.is_err());
        settlement.rollback().await?;
        ack.commit().await?;

        // The opposite direction must also fail before a broker side effect.
        let settlement = open().await?;
        settlement.execute_unprepared(
            "LOCK TABLE iggy_journal_admission IN SHARE MODE NOWAIT"
        ).await?;
        let stale = open().await?;
        assert!(PostgresJournalTransport::verify_consumer_publication_on(&stale, &route, 1, &envelope).await.is_err());
        stale.rollback().await?;
        settlement.rollback().await?;

        let probe = open().await?;
        assert!(PostgresJournalTransport::fence_consumer_operation_on(&probe, &route, 2).await.is_err());
        probe.rollback().await?;
        let retire = open().await?;
        retire.execute_unprepared(
            "LOCK TABLE iggy_journal_admission, iggy_journal_checkpoint, iggy_journal_retirement IN EXCLUSIVE MODE NOWAIT"
        ).await?;
        // Storage fixture, not production settlement authority.
        retire.execute_unprepared(&format!(
            "INSERT INTO iggy_journal_retirement (drain_lsn, route, actor, consumer_boundaries)
             VALUES ('0/20', '{route}', '{}', '[]'::jsonb)", Uuid::new_v4(),
        )).await?;
        retire.commit().await?;
        let stale = open().await?;
        assert!(PostgresJournalTransport::verify_consumer_publication_on(&stale, &route, 1, &envelope).await.is_err());
        stale.rollback().await?;
        Ok(())
    }.await;
    let cleanup = db
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await;
    result?;
    cleanup?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL schema creation privileges"]
async fn closed_journal_rebind_retains_checkpoint_and_admission_fences() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let tx = db.begin().await?;
    let schema = format!("journal_closed_rebind_{}", Uuid::new_v4().simple());
    tx.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .await?;
    tx.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}; SET LOCAL row_security = off"
    ))
    .await?;
    let manager = SchemaManager::new(&tx);
    EventEvidenceMigration.up(&manager).await?;
    JournalCheckpointMigration.up(&manager).await?;
    JournalDrainMigration.up(&manager).await?;
    JournalRetirementMigration.up(&manager).await?;
    JournalRebindObservationMigration.up(&manager).await?;
    let legacy_event = Uuid::new_v4();
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_event_publications VALUES ('{legacy_event}', decode(repeat('03', 32), 'hex'))"
    )).await?;
    JournalPublicationGenerationMigration.up(&manager).await?;
    JournalClosedRebindMigration.up(&manager).await?;
    JournalCheckpointFinalityMigration.up(&manager).await?;

    let old_route = "a".repeat(64);
    let target_route = "b".repeat(64);
    let observation_id = Uuid::new_v4();
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_module_completions VALUES
         ('{old_route}', 'rustok-events-journal', 'domain', '{legacy_event}', 1, 3, decode(repeat('04', 32), 'hex'))"
    )).await?;
    let boundaries = |route: &str, domain_tail: Option<u64>| {
        ["domain", "system", "module-build"]
            .into_iter()
            .enumerate()
            .map(|(index, topic)| {
                serde_json::json!({
                    "route": route,
                    "group": {
                        "stream": "fixture", "topic": topic, "group": "rustok-events-journal",
                        "group_id": 1, "incarnation": {
                            "id": index + 1, "created_at": 100, "partitions": [[0, 101]],
                            "policy_fingerprint": "fixture",
                        },
                        "offsets": {"1": if topic == "domain" { domain_tail } else { None }},
                        "partition_incarnations": {"1": 101}
                    }
                })
            })
            .collect::<Vec<_>>()
    };
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_journal_checkpoint
            (slot_name, system_id, database_oid, publication_oid, broker_route, initial_lsn, admitted_lsn)
         VALUES ('fixture', 'system', 1, 1, '{old_route}', '0/10', '0/30');
         UPDATE iggy_journal_admission SET drain_lsn = '0/20' WHERE singleton"
    )).await?;
    for mutation in [
        "UPDATE iggy_journal_checkpoint SET admitted_lsn = '0/25' WHERE singleton",
        "UPDATE iggy_journal_checkpoint SET initial_lsn = '0/15' WHERE singleton",
        "UPDATE iggy_journal_checkpoint SET slot_name = 'replacement' WHERE singleton",
    ] {
        let probe = tx.begin().await?;
        assert!(probe.execute_unprepared(mutation).await.is_err());
        probe.rollback().await?;
    }
    let change = format!(
        "UPDATE iggy_journal_checkpoint SET generation = 2, broker_route = '{target_route}' WHERE singleton"
    );
    let probe = tx.begin().await?;
    assert!(probe.execute_unprepared(&change).await.is_err());
    probe.rollback().await?;
    assert_eq!(
        PostgresJournalTransport::consumer_generation(&tx, &old_route).await?,
        1
    );

    // Storage-layer fixture only: the real operator additionally checks
    // live WAL and both broker inventories before writing this evidence.
    let evidence = serde_json::json!({
        "kind": "offline_journal_rebind_observation_v1",
        "old_route": old_route,
        "target_route": target_route,
        "source": {"wal": {"confirmed_lsn": "0/30"}},
        "old_groups": boundaries(&old_route, Some(3)),
        "target_groups": boundaries(&target_route, None),
        "owner_pairs": [],
    });
    PostgresJournalTransport::record_offline_rebind_observation_on(
        &tx,
        observation_id,
        Uuid::new_v4(),
        &evidence,
    )
    .await?;
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iggy_journal_closed_rebind
            (observation_id, old_route, target_route, drain_lsn, replay_floor)
         VALUES ($1, $2, $3, '0/20', '0/30')",
        [
            observation_id.into(),
            old_route.clone().into(),
            target_route.clone().into(),
        ],
    ))
    .await?;
    tx.execute_unprepared(&change).await?;
    let row = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT generation = 2 AND admitted_lsn = '0/30' AND initial_lsn = '0/10' AS exact
         FROM iggy_journal_checkpoint WHERE singleton",
        ))
        .await?
        .ok_or("checkpoint missing")?;
    assert!(row.try_get::<bool>("", "exact")?);
    assert!(
        PostgresJournalTransport::consumer_generation(&tx, &old_route)
            .await
            .is_err()
    );
    // Generation 2 cannot run before the successor-release migration exists.
    // Its SQL lookup may raise undefined_table; isolate the expected error
    // instead of poisoning the outer transaction with PostgreSQL 25P02.
    let probe = tx.begin().await?;
    let unavailable = PostgresJournalTransport::consumer_generation(&probe, &target_route).await;
    probe.rollback().await?;
    assert!(
        unavailable.is_err(),
        "successor admitted without its release schema"
    );
    for mutation in [
        "UPDATE iggy_journal_admission SET drain_lsn = NULL WHERE singleton",
        "UPDATE iggy_journal_checkpoint SET admitted_lsn = '0/40' WHERE singleton",
        "DELETE FROM iggy_journal_closed_rebind",
        "TRUNCATE iggy_journal_closed_rebind",
        "DELETE FROM iggy_journal_checkpoint",
    ] {
        let probe = tx.begin().await?;
        assert!(probe.execute_unprepared(mutation).await.is_err());
        probe.rollback().await?;
    }
    let probe = tx.begin().await?;
    assert!(
        JournalClosedRebindMigration
            .down(&SchemaManager::new(&probe))
            .await
            .is_err()
    );
    probe.rollback().await?;

    JournalSuccessorReleaseMigration.up(&manager).await?;
    assert!(
        PostgresJournalTransport::consumer_generation(&tx, &target_route)
            .await
            .is_err()
    );
    let probe = tx.begin().await?;
    assert!(
        probe
            .execute_unprepared(
                "UPDATE iggy_journal_admission SET drain_lsn = NULL WHERE singleton"
            )
            .await
            .is_err()
    );
    probe.rollback().await?;
    let release_operator = Uuid::new_v4();
    let release = || {
        Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO iggy_journal_successor_releases (observation_id, operator_id) VALUES ($1, $2)",
            [observation_id.into(), release_operator.into()],
        )
    };
    // The deferred constraint must reject a release without reopening.
    let probe = tx.begin().await?;
    probe.execute_raw(release()).await?;
    assert!(
        probe
            .execute_unprepared("SET CONSTRAINTS iggy_successor_release_commit_guard IMMEDIATE")
            .await
            .is_err()
    );
    probe.rollback().await?;

    // Storage-layer fixture only: production release additionally requires
    // the live global and owner verification within the same transaction.
    tx.execute_raw(release()).await?;
    tx.execute_unprepared(
        "UPDATE iggy_journal_admission SET drain_lsn = NULL WHERE singleton;
         SET CONSTRAINTS iggy_successor_release_commit_guard IMMEDIATE",
    )
    .await?;
    assert_eq!(
        PostgresJournalTransport::consumer_generation(&tx, &target_route).await?,
        2
    );
    PostgresJournalTransport::fence_consumer_operation_on(&tx, &target_route, 2).await?;
    assert!(
        PostgresJournalTransport::fence_consumer_operation_on(&tx, &old_route, 1)
            .await
            .is_err()
    );
    assert!(
        PostgresJournalTransport::fence_consumer_operation_on(&tx, &target_route, 1)
            .await
            .is_err()
    );
    assert!(
        PostgresJournalTransport::consumer_generation(&tx, &old_route)
            .await
            .is_err()
    );
    assert!(
        PostgresJournalTransport::consumer_group_generation(
            &tx,
            &target_route,
            "not-in-inventory",
            "domain",
        )
        .await
        .is_err()
    );
    let event = Uuid::new_v4();
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_event_publications (event_id, publication_hash, journal_generation, journal_route, journal_topic)
         VALUES ('{event}', decode(repeat('01', 32), 'hex'), 2, '{target_route}', 'domain');
         INSERT INTO iggy_module_completions VALUES
         ('{target_route}', 'rustok-events-journal', 'domain', '{event}', 1, 7, decode(repeat('02', 32), 'hex'))"
    )).await?;
    JournalCompletionCompactionMigration.up(&manager).await?;
    let transfer = format!(
        "UPDATE iggy_event_publications SET completion_partition = 1, completion_offset = 7,
         completion_hash = decode(repeat('02', 32), 'hex') WHERE event_id = '{event}'"
    );
    let probe = tx.begin().await?;
    assert!(probe.execute_unprepared(&transfer).await.is_err());
    probe.rollback().await?;
    tx.execute_unprepared(
        "UPDATE iggy_journal_checkpoint SET admitted_lsn = '0/40' WHERE singleton",
    )
    .await?;
    for mutation in [
        "UPDATE iggy_journal_checkpoint SET admitted_lsn = '0/30' WHERE singleton",
        "UPDATE iggy_journal_checkpoint SET generation = 1 WHERE singleton",
        "UPDATE iggy_journal_checkpoint SET broker_route = NULL WHERE singleton",
        "UPDATE iggy_journal_closed_rebind SET replay_floor = '0/40'",
        "DELETE FROM iggy_journal_successor_releases",
        "TRUNCATE iggy_journal_successor_releases",
    ] {
        let probe = tx.begin().await?;
        assert!(probe.execute_unprepared(mutation).await.is_err());
        probe.rollback().await?;
    }
    let probe = tx.begin().await?;
    assert!(
        JournalSuccessorReleaseMigration
            .down(&SchemaManager::new(&probe))
            .await
            .is_err()
    );
    probe.rollback().await?;

    // A committed successor release is not a retirement proof. The journal
    // owner must refuse an invented host report without a real stopped WAL
    // slot and complete generation-aware boundaries.
    tx.execute_unprepared("UPDATE iggy_journal_admission SET drain_lsn = '0/40' WHERE singleton")
        .await?;
    let probe = tx.begin().await?;
    assert!(
        PostgresJournalTransport::retire_released_successor_on(
            &probe,
            &target_route,
            &[],
            &serde_json::json!({
                "observation_id": observation_id,
                "host_settled": true,
            }),
            Uuid::new_v4(),
        )
        .await
        .is_err()
    );
    probe.rollback().await?;
    assert!(!PostgresEventJournal::is_retired(&tx).await?);
    // Storage-only retirement fixture; no live broker settlement is claimed.
    tx.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO iggy_journal_retirement (drain_lsn, route, actor, consumer_boundaries)
         VALUES ('0/40', $1, $2, $3)",
        [
            target_route.clone().into(),
            release_operator.into(),
            serde_json::json!(boundaries(&target_route, Some(7))).into(),
        ],
    ))
    .await?;
    for mutation in [
        "UPDATE iggy_journal_checkpoint SET admitted_lsn = '0/50' WHERE singleton".to_owned(),
        "UPDATE iggy_journal_admission SET drain_lsn = NULL WHERE singleton".to_owned(),
        "DELETE FROM iggy_journal_retirement".to_owned(),
        format!("DELETE FROM iggy_module_completions WHERE event_id = '{event}'"),
        transfer.replace("completion_offset = 7", "completion_offset = 8"),
        format!(
            "INSERT INTO iggy_module_completions VALUES ('{target_route}', 'rustok-events-journal',
            'domain', '{}', 1, 8, decode(repeat('02', 32), 'hex'))",
            Uuid::new_v4()
        ),
    ] {
        let probe = tx.begin().await?;
        assert!(probe.execute_unprepared(&mutation).await.is_err());
        probe.rollback().await?;
    }
    let probe = tx.begin().await?;
    probe.execute_unprepared(&transfer).await?;
    probe.rollback().await?;
    let row = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT count(*) AS count FROM iggy_module_completions WHERE event_id = '{event}'"
            ),
        ))
        .await?
        .ok_or("missing count")?;
    assert_eq!(row.try_get::<i64>("", "count")?, 1);
    assert!(
        PostgresJournalTransport::compact_retired_completions_on(&tx, Uuid::new_v4(), 1)
            .await
            .is_err()
    );
    assert!(
        PostgresJournalTransport::compact_retired_completions_on(&tx, observation_id, 0)
            .await
            .is_err()
    );
    assert_eq!(
        PostgresJournalTransport::compact_retired_completions_on(&tx, observation_id, 1).await?,
        1
    );
    assert_eq!(
        PostgresJournalTransport::compact_retired_completions_on(&tx, observation_id, 1).await?,
        1
    );
    assert_eq!(
        PostgresJournalTransport::compact_retired_completions_on(&tx, observation_id, 1).await?,
        0
    );
    let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres,
        format!("SELECT EXISTS (SELECT 1 FROM iggy_host_completion_evidence
                  WHERE event_id = '{event}' AND route = '{target_route}' AND partition = 1 AND first_offset = 7
                    AND payload_hash = decode(repeat('02', 32), 'hex')) AND NOT EXISTS
                  (SELECT 1 FROM iggy_module_completions WHERE event_id = '{event}') AS exact"),
    )).await?.ok_or("missing evidence")?;
    assert!(row.try_get::<bool>("", "exact")?);
    let row = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT EXISTS (SELECT 1 FROM iggy_host_completion_evidence
                  WHERE event_id = '{legacy_event}' AND route = '{old_route}' AND topic = 'domain'
                    AND first_offset = 3 AND payload_hash = decode(repeat('04', 32), 'hex'))
                  AND EXISTS (SELECT 1 FROM iggy_event_publications
                  WHERE event_id = '{legacy_event}' AND journal_generation IS NULL
                    AND journal_route IS NULL AND journal_topic IS NULL
                    AND publication_hash = decode(repeat('03', 32), 'hex')) AS exact"
            ),
        ))
        .await?
        .ok_or("missing legacy evidence")?;
    assert!(row.try_get::<bool>("", "exact")?);
    let probe = tx.begin().await?;
    assert!(probe.execute_unprepared(&transfer).await.is_err());
    probe.rollback().await?;
    let probe = tx.begin().await?;
    assert!(
        JournalCompletionCompactionMigration
            .down(&SchemaManager::new(&probe))
            .await
            .is_err()
    );
    probe.rollback().await?;
    let probe = tx.begin().await?;
    assert!(
        JournalCheckpointFinalityMigration
            .down(&SchemaManager::new(&probe))
            .await
            .is_err()
    );
    probe.rollback().await?;
    assert!(
        PostgresJournalTransport::consumer_generation(&tx, &target_route)
            .await
            .is_err()
    );
    assert!(
        PostgresJournalTransport::fence_consumer_operation_on(&tx, &target_route, 2)
            .await
            .is_err()
    );
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL schema creation privileges"]
async fn journal_publication_scope_preserves_legacy_and_rejects_unscoped_new_rows() -> TestResult<()>
{
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let tx = db.begin().await?;
    let schema = format!("journal_scope_{}", Uuid::new_v4().simple());
    tx.execute_unprepared(&format!(
        "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
    ))
    .await?;
    let manager = SchemaManager::new(&tx);
    EventEvidenceMigration.up(&manager).await?;
    JournalCheckpointMigration.up(&manager).await?;
    JournalDrainMigration.up(&manager).await?;
    let legacy = Uuid::new_v4();
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_event_publications VALUES ('{legacy}', decode(repeat('01', 32), 'hex'))"
    ))
    .await?;
    JournalPublicationGenerationMigration.up(&manager).await?;
    let route = "a".repeat(64);
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_journal_checkpoint (slot_name, system_id, database_oid, publication_oid, broker_route, initial_lsn, admitted_lsn)
         VALUES ('fixture', 'system', 1, 1, '{route}', '0/10', '0/10')"
    )).await?;
    let row = tx.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT journal_generation IS NULL AND journal_route IS NULL AND journal_topic IS NULL AS unscoped FROM iggy_event_publications"
    )).await?.ok_or("legacy row missing")?;
    assert!(row.try_get::<bool>("", "unscoped")?);
    let new_id = Uuid::new_v4();
    for sql in [
        format!(
            "INSERT INTO iggy_event_publications (event_id, publication_hash) VALUES ('{new_id}', decode(repeat('01', 32), 'hex'))"
        ),
        format!(
            "INSERT INTO iggy_event_publications VALUES ('{new_id}', decode(repeat('01', 32), 'hex'), 2, '{route}', 'domain')"
        ),
        format!(
            "INSERT INTO iggy_event_publications VALUES ('{new_id}', decode(repeat('01', 32), 'hex'), 1, '{}', 'domain')",
            "b".repeat(64)
        ),
        format!(
            "INSERT INTO iggy_event_publications VALUES ('{new_id}', decode(repeat('01', 32), 'hex'), 1, '{route}', 'invalid')"
        ),
    ] {
        let probe = tx.begin().await?;
        assert!(probe.execute_unprepared(&sql).await.is_err());
        probe.rollback().await?;
    }
    tx.execute_unprepared(&format!(
        "INSERT INTO iggy_event_publications VALUES ('{new_id}', decode(repeat('01', 32), 'hex'), 1, '{route}', 'domain')"
    )).await?;
    let probe = tx.begin().await?;
    assert!(probe.execute_unprepared(&format!(
        "INSERT INTO iggy_event_publications VALUES ('{legacy}', decode(repeat('01', 32), 'hex'), 1, '{route}', 'domain')"
    )).await.is_err());
    probe.rollback().await?;
    let probe = tx.begin().await?;
    assert!(
        JournalPublicationGenerationMigration
            .down(&SchemaManager::new(&probe))
            .await
            .is_err()
    );
    probe.rollback().await?;
    tx.rollback().await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires PostgreSQL schema creation privileges"]
async fn rebind_observation_is_immutable_and_replay_requires_exact_evidence() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let schema = format!("journal_observation_{}", Uuid::new_v4().simple());
    let setup = db.begin().await?;
    setup
        .execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}"
        ))
        .await?;
    EventEvidenceMigration
        .up(&SchemaManager::new(&setup))
        .await?;
    JournalRebindObservationMigration
        .up(&SchemaManager::new(&setup))
        .await?;
    setup.commit().await?;

    let id = Uuid::new_v4();
    let operator = Uuid::new_v4();
    // Storage-layer fixture only: no assertion of real broker settlement.
    let evidence = serde_json::json!({
        "kind": "offline_journal_rebind_observation_v1",
        "old_route": "a".repeat(64),
        "target_route": "b".repeat(64),
        "source": {"wal": {}},
        "old_groups": [],
        "target_groups": [],
        "owner_pairs": [],
    });
    for _ in 0..2 {
        let tx = db.begin().await?;
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await?;
        PostgresJournalTransport::record_offline_rebind_observation_on(
            &tx, id, operator, &evidence,
        )
        .await?;
        tx.commit().await?;
    }
    let tx = db.begin().await?;
    tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await?;
    assert!(
        PostgresJournalTransport::record_offline_rebind_observation_on(
            &tx,
            id,
            Uuid::new_v4(),
            &evidence,
        )
        .await
        .is_err()
    );
    tx.rollback().await?;
    let mut changed = evidence.clone();
    changed["target_route"] = serde_json::json!("c".repeat(64));
    let tx = db.begin().await?;
    tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await?;
    assert!(PostgresJournalTransport::record_offline_rebind_observation_on(
        &tx, id, operator, &changed,
    ).await.is_err());
    tx.rollback().await?;
    for mutation in [
        "UPDATE iggy_journal_rebind_observations SET operator_id = operator_id",
        "DELETE FROM iggy_journal_rebind_observations",
        "TRUNCATE iggy_journal_rebind_observations",
    ] {
        let tx = db.begin().await?;
        tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
            .await?;
        assert!(tx.execute_unprepared(mutation).await.is_err());
        tx.rollback().await?;
    }
    let tx = db.begin().await?;
    tx.execute_unprepared(&format!("SET LOCAL search_path TO {schema}"))
        .await?;
    assert!(
        JournalRebindObservationMigration
            .down(&SchemaManager::new(&tx))
            .await
            .is_err()
    );
    tx.rollback().await?;
    db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a fresh PostgreSQL database with logical WAL"]
async fn initialized_journal_refuses_writes_before_first_broker_admission() -> TestResult<()> {
    let db = Database::connect(std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?).await?;
    let manager = SchemaManager::new(&db);
    EventEvidenceMigration.up(&manager).await?;
    JournalCheckpointMigration.up(&manager).await?;
    JournalDrainMigration.up(&manager).await?;

    // Existing writer roles retain their publication grants. The trigger can
    // lock the admission row without granting them authority to change it.
    let restricted = db.begin().await?;
    let role = format!("journal_writer_{}", Uuid::new_v4().simple());
    restricted
        .execute_unprepared(&format!(
            "CREATE ROLE {role} NOLOGIN;
         GRANT USAGE ON SCHEMA public TO {role};
         GRANT INSERT ON iggy_event_publications TO {role};
         SET LOCAL ROLE {role};
         INSERT INTO iggy_event_publications VALUES ('{}', decode(repeat('01', 32), 'hex'));",
            Uuid::new_v4()
        ))
        .await?;
    restricted.rollback().await?;
    JournalPublicationGenerationMigration.up(&manager).await?;
    JournalRetirementMigration.up(&manager).await?;

    const SLOT: &str = "unbound_journal";
    db.execute_unprepared("CREATE PUBLICATION unbound_journal")
        .await?;
    db.execute_unprepared(
        "SELECT pg_catalog.pg_create_logical_replication_slot('unbound_journal', 'pgoutput')",
    )
    .await?;
    let writer = PostgresEventJournal::new(SLOT)?;
    assert!(
        writer
            .verify_initialized_checkpoint(&db, SLOT)
            .await
            .is_err()
    );
    let journal = Arc::new(PostgresJournalTransport::new(db.clone(), writer.clone())?);
    journal.initialize_checkpoint(SLOT).await?;
    assert!(journal.begin_drain(SLOT).await.is_err());
    writer.verify_initialized_checkpoint(&db, SLOT).await?;
    assert!(
        writer
            .verify_initialized_checkpoint(&db, "missing_publication")
            .await
            .is_err()
    );
    let before = position(&db, SLOT).await?;
    let nonce = Uuid::new_v4();
    db.execute_unprepared("CREATE TABLE journal_owner_fixture (id uuid PRIMARY KEY)")
        .await?;
    let txn = db.begin().await?;
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO journal_owner_fixture VALUES ($1)",
        [nonce.into()],
    ))
    .await?;
    let result = TransactionalEventBus::new(journal)
        .write_event(&txn, product_updated(nonce))
        .await;
    assert!(matches!(result, Err(rustok_core::Error::External(message))
        if message.contains("admitted broker route")));
    txn.rollback().await?;
    let evidence = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT NOT EXISTS (SELECT 1 FROM journal_owner_fixture)
            AND NOT EXISTS (SELECT 1 FROM iggy_event_publications)
            AND EXISTS (SELECT 1 FROM iggy_journal_checkpoint WHERE broker_route IS NULL)
            AS prevented",
        ))
        .await?
        .ok_or("expected journal admission evidence")?;
    assert!(evidence.try_get::<bool>("", "prevented")?);
    assert_eq!(position(&db, SLOT).await?, before);
    assert_outbox_absent(&db).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires an isolated PostgreSQL with logical WAL and an isolated Iggy broker"]
async fn committed_journal_messages_reach_iggy_without_outbox() -> TestResult<()> {
    check_journal_delivery(IggyConfig {
        mode: IggyMode::External,
        external: ExternalConfig {
            addresses: vec![std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BROKER")?],
            ..Default::default()
        },
        ..Default::default()
    })
    .await
}

#[cfg(not(target_os = "windows"))]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL with logical WAL and the bundled Iggy executable"]
async fn committed_journal_messages_reach_bundled_iggy_without_outbox() -> TestResult<()> {
    use rustok_iggy::BundledConfig;
    use std::io::ErrorKind;

    let tcp_port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_TCP_PORT")?.parse()?;
    let address = ("127.0.0.1", tcp_port);
    // Prove this endpoint is free. Otherwise a connector could authenticate
    // against an unrelated process while its own child is still starting.
    drop(std::net::TcpListener::bind(address)?);
    check_journal_delivery(IggyConfig {
        mode: IggyMode::Bundled,
        bundled: BundledConfig {
            executable: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_EXECUTABLE")?,
            data_dir: std::env::var("RUSTOK_IGGY_JOURNAL_TEST_BUNDLED_DATA_DIR")?,
            tcp_port,
            http_port: 0,
            environment: [
                ("IGGY_QUIC_ENABLED".into(), "false".into()),
                ("IGGY_WEBSOCKET_ENABLED".into(), "false".into()),
            ]
            .into(),
            ..Default::default()
        },
        external: ExternalConfig {
            addresses: vec![format!("127.0.0.1:{tcp_port}")],
            password: format!("JournalFixture-{}", Uuid::new_v4().simple()),
            ..Default::default()
        },
        ..Default::default()
    })
    .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match tokio::net::TcpStream::connect(address).await {
                Err(error) if error.kind() == ErrorKind::ConnectionRefused => return Ok(()),
                // The kernel can reset a connection queued while the listener closes.
                Err(error) if error.kind() == ErrorKind::ConnectionReset => {}
                Err(error) => return Err(error),
                Ok(_) => {}
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .map_err(|_| "bundled connector left its broker listening")??;
    Ok(())
}

async fn check_journal_delivery(mut config: IggyConfig) -> TestResult<()> {
    let database_url = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_URL")?;
    let db = Database::connect(&database_url).await?;
    let fixture = Uuid::new_v4().simple();
    let slot = format!("journal_{fixture}");
    let publication = format!("journal_{fixture}");
    let orders = format!("journal_order_{fixture}");
    let database_name: String = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.current_database() AS database",
        ))
        .await?
        .ok_or("expected fixture database name")?
        .try_get("", "database")?;
    let mut replication = ReplicationConfig::new(
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_HOST")?,
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_USER")?,
        std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PASSWORD").unwrap_or_default(),
        database_name,
        &slot,
        publication.as_str(),
    );
    replication.port = std::env::var("RUSTOK_IGGY_JOURNAL_TEST_DATABASE_PORT")
        .unwrap_or_else(|_| "5432".to_owned())
        .parse()?;
    replication.status_interval = Duration::from_millis(100);
    let journal = PostgresEventJournal::new(&slot)?;
    config.topology = TopologyConfig {
        stream_name: format!("journal-{fixture}"),
        domain_partitions: 1,
        ..Default::default()
    };
    let mode = config.mode.clone();
    let broker = Arc::new(IggyTransport::new(config).await?);
    assert_eq!(broker.config().mode, mode);
    let result = async {
        EventEvidenceMigration.up(&SchemaManager::new(&db)).await?;
        JournalCheckpointMigration.up(&SchemaManager::new(&db)).await?;
        JournalDrainMigration.up(&SchemaManager::new(&db)).await?;
        JournalRetirementMigration.up(&SchemaManager::new(&db)).await?;
        JournalPublicationGenerationMigration.up(&SchemaManager::new(&db)).await?;
        JournalFirstSubscriptionInventoryMigration.up(&SchemaManager::new(&db)).await?;
        JournalSubscriptionAdmissionKindMigration.up(&SchemaManager::new(&db)).await?;
        let missing_slot = db.begin().await?;
        let no_retention = journal
            .append_root(&missing_slot, product_updated(Uuid::new_v4()))
            .await;
        assert!(matches!(no_retention, Err(rustok_core::Error::External(_))));
        missing_slot.rollback().await?;
        db.execute_unprepared(&format!("CREATE TABLE {orders} (id uuid PRIMARY KEY)"))
            .await?;
        db.execute_unprepared(&format!("CREATE PUBLICATION {publication}"))
            .await?;
        db.execute_unprepared(&format!(
            "SELECT pg_catalog.pg_create_logical_replication_slot('{slot}', 'pgoutput')"
        ))
        .await?;
        assert_outbox_absent(&db).await?;
        let initial = position(&db, &slot).await?;
        let transport = Arc::new(PostgresJournalTransport::new(db.clone(), journal.clone())?);
        match transport
            .open_publisher(replication.clone(), broker.clone())
            .await
        {
            Err(rustok_core::Error::Validation(message)) => {
                assert_eq!(message, "Iggy publisher checkpoint missing");
            }
            Err(error) => return Err(format!("unexpected uninitialized publisher refusal: {error}").into()),
            Ok(publisher) => {
                publisher.shutdown().await?;
                return Err("publisher admitted without an initialized checkpoint".into());
            }
        }
        assert_slot_idle(&db, &slot).await?;
        assert_eq!(position(&db, &slot).await?, initial);
        let journal_command = |command: &str| {
            let mut process = Command::new(env!("CARGO_BIN_EXE_rustok-iggy-journal"));
            process
                .env("RUSTOK_IGGY_JOURNAL_DATABASE_URL", &database_url)
                .args([command, &slot, &publication]);
            process
        };
        let mut initialize = journal_command("initialize-checkpoint");
        let initialized = initialize.output().await?;
        assert!(
            initialized.status.success(),
            "{}",
            String::from_utf8_lossy(&initialized.stderr)
        );
        let repeated = initialize.output().await?;
        assert!(!repeated.status.success());
        assert!(String::from_utf8_lossy(&repeated.stderr).contains("fresh journal"));
        assert_eq!(position(&db, &slot).await?, initial);
        let rollback = db.begin().await?;
        let refused = JournalCheckpointMigration
            .down(&SchemaManager::new(&rollback))
            .await
            .expect_err("migration must preserve the active journal checkpoint");
        assert!(refused.to_string().contains("Retain the Iggy journal checkpoint"));
        rollback.rollback().await?;
        let unprepared = transport.open_publisher(replication.clone(), broker.clone()).await;
        match unprepared {
            Err(rustok_core::Error::Validation(message)) => {
                assert!(message.contains("Prepare the initial Iggy subscription inventory"), "{message}");
            }
            Err(error) => return Err(format!("unexpected unprepared publisher refusal: {error}").into()),
            Ok(publisher) => {
                publisher.shutdown().await?;
                return Err("publisher admitted before subscription preparation".into());
            }
        }
        assert_slot_idle(&db, &slot).await?;
        let required = std::collections::BTreeMap::from([
            ("domain".to_owned(), vec!["journal-fixture".to_owned(), "drain-domain-pending".to_owned()]),
            ("system".to_owned(), vec!["drain-system-required".to_owned(), "drain-system-other".to_owned()]),
        ]);
        let topics: std::collections::BTreeSet<_> = rustok_events::event_schemas()
            .map(|schema| rustok_iggy::producer::event_topic(schema.event_type)).collect();
        for topic in topics {
            for group in std::iter::once(JOURNAL_MODULE_GROUP)
                .chain(required.get(topic).into_iter().flatten().map(String::as_str))
            {
                broker.open_persistent_contract_consumer_group(group, topic).await?.shutdown().await?;
            }
        }
        let observer = IggyDrainObserver::connect(
            broker.config().clone(), broker.admitted_route_fingerprint(),
        ).await?;
        let operator = Uuid::new_v4();
        let prepared = async {
            assert!(transport.prepare_initial_subscription_inventory(
                &publication, &observer, &std::collections::BTreeMap::new(), operator,
            ).await.is_err());
            transport.prepare_initial_subscription_inventory(
                &publication, &observer, &required, operator,
            ).await?;
            transport.prepare_initial_subscription_inventory(
                &publication, &observer, &required, operator,
            ).await?;
            assert!(transport.prepare_initial_subscription_inventory(
                &publication, &observer, &required, Uuid::new_v4(),
            ).await.is_err());
            Ok::<(), rustok_core::Error>(())
        }.await;
        let closed = observer.shutdown().await;
        prepared?;
        closed?;
        assert_eq!(position(&db, &slot).await?, initial);
        transport.verify_initial_subscription_inventory(&broker, &required).await?;
        assert!(PostgresJournalTransport::verify_installation_admission(&db).await.is_err());

        let mut wrong_database = replication.clone();
        wrong_database.database = "template1".into();
        let mismatch = transport
            .open_publisher(wrong_database, broker.clone())
            .await;
        assert!(matches!(mismatch, Err(rustok_core::Error::Validation(message))
            if message.contains("different database")));
        assert_eq!(position(&db, &slot).await?, initial);

        db.execute_unprepared(&format!("ALTER PUBLICATION {publication} ADD TABLE {orders}"))
            .await?;
        let table_publication = transport
            .open_publisher(replication.clone(), broker.clone())
            .await;
        assert!(matches!(table_publication, Err(rustok_core::Error::Validation(message))
            if message.contains("empty publication")));
        db.execute_unprepared(&format!("ALTER PUBLICATION {publication} DROP TABLE {orders}"))
            .await?;

        let publisher = transport
            .open_publisher(replication.clone(), broker.clone())
            .await?;
        PostgresJournalTransport::verify_installation_admission(&db).await?;
        let duplicate_reader = transport
            .open_publisher(replication.clone(), broker.clone())
            .await;
        assert!(matches!(duplicate_reader, Err(rustok_core::Error::External(message))
            if message.contains("already has a reader")));
        let consumer = broker
            .open_persistent_contract_consumer_group("journal-fixture", "domain")
            .await?;

        let tenant = Uuid::new_v4();
        let events = TransactionalEventBus::new(transport.clone());
        let rolled_back = db.begin().await?;
        events
            .write_event(&rolled_back, product_updated(tenant))
            .await?;
        rolled_back.rollback().await?;

        let root = product_updated(tenant);
        let typed = ContractEventEnvelope::new(
            tenant,
            None,
            InventorySourceEvent::Changed {
                baseline_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
                source_version: 1,
            },
        )?;
        let committed = db.begin().await?;
        committed
            .execute_unprepared(&format!("INSERT INTO {orders} VALUES ('{}')", root.id))
            .await?;
        events.write_event(&committed, root.clone()).await?;
        let first_write = events
            .publish_contract_once_in_tx(&committed, typed.clone())
            .await;
        assert_eq!(first_write, Ok(typed.id()));
        let replay = events
            .publish_contract_once_in_tx(&committed, typed.clone())
            .await;
        assert_eq!(replay, Ok(typed.id()));
        committed.commit().await?;
        transport.publish(root.clone()).await?;
        let mut conflicting_root = root.clone();
        conflicting_root.event = DomainEvent::ProductUpdated { product_id: Uuid::new_v4() };
        let conflict = transport.publish(conflicting_root).await;
        assert!(matches!(conflict, Err(rustok_core::Error::Validation(message))
            if message.contains("conflicts with an existing identity")));
        let next = product_updated(tenant);
        transport.publish(next.clone()).await?;

        let publisher = tokio::time::timeout(
            Duration::from_secs(12),
            publisher.forward_batch(NonZeroUsize::new(2).unwrap(), Duration::from_secs(3)),
        )
        .await??;
        let first_checkpoint = checkpoint_position(&db).await?;
        assert!(first_checkpoint > initial);
        for expected in [root.id, typed.id(), next.id] {
            let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
                .await??
                .ok_or("expected event from PostgreSQL journal")?;
            assert_eq!(message.envelope.id(), expected);
            assert_eq!(message.envelope.tenant_id(), tenant);
            if expected == root.id || expected == next.id {
                assert!(matches!(
                    message.envelope.payload()?,
                    ContractEventPayload::Root(DomainEvent::ProductUpdated { .. })
                ));
            } else {
                assert_eq!(message.envelope.payload()?, typed.payload()?);
            }
            consumer.acknowledge(&message).await?;
        }
        wait_for_position(&db, &slot, first_checkpoint).await?;
        db.execute_unprepared(&format!("INSERT INTO {orders} VALUES ('{}')", Uuid::new_v4()))
            .await?;
        let publisher = tokio::time::timeout(Duration::from_secs(18), publisher.forward_transaction())
            .await??;
        let idle_checkpoint = checkpoint_position(&db).await?;
        assert!(idle_checkpoint > first_checkpoint);
        wait_for_position(&db, &slot, idle_checkpoint).await?;
        assert_outbox_absent(&db).await?;
        publisher.shutdown().await?;
        assert_slot_idle(&db, &slot).await?;
        let mut replacement_config = broker.config().clone();
        replacement_config.mode = IggyMode::External;
        replacement_config.topology.stream_name = format!("other-journal-{fixture}");
        let replacement = Arc::new(IggyTransport::new(replacement_config).await?);
        let wrong_route = transport.open_publisher(replication.clone(), replacement.clone()).await;
        replacement.shutdown().await?;
        assert!(matches!(wrong_route, Err(rustok_core::Error::Validation(message))
            if message.contains("broker route differs from the saved journal checkpoint")));
        assert_eq!(position(&db, &slot).await?, idle_checkpoint);
        let rollback = db.begin().await?;
        let refused = EventEvidenceMigration
            .down(&SchemaManager::new(&rollback))
            .await
            .expect_err("migration must preserve populated evidence");
        assert!(refused.to_string().contains("Retain Iggy event evidence"));
        rollback.rollback().await?;
        broker.publish(root.clone()).await?;
        let duplicate = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected replay fixture message")?;
        assert_eq!(duplicate.envelope.id(), root.id);
        consumer.acknowledge(&duplicate).await?;

        let last = product_updated(tenant);
        // The previously admitted route still accepts owner writes while the
        // publisher's slot is idle. Restart must deliver the parked event.
        transport.publish(last.clone()).await?;
        let publisher = transport.open_publisher(replication.clone(), broker.clone()).await?;
        let publisher = tokio::time::timeout(
            Duration::from_secs(5),
            publisher.forward_batch(NonZeroUsize::new(2).unwrap(), Duration::from_millis(40)),
        )
        .await??;
        let last_message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected the transaction flushed by the batch deadline")?;
        assert_eq!(last_message.envelope.id(), last.id);
        consumer.acknowledge(&last_message).await?;
        let before_shutdown = checkpoint_position(&db).await?;
        assert!(before_shutdown > idle_checkpoint);
        wait_for_position(&db, &slot, before_shutdown).await?;

        // One accepted transaction leaves the next batch below its size limit.
        // Host shutdown must checkpoint it immediately and release the slot.
        let accepted = product_updated(tenant);
        transport.publish(accepted.clone()).await?;
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(publisher.run(NonZeroUsize::new(8).unwrap(), Duration::from_secs(60), stopped));
        let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected publication before graceful shutdown")?;
        assert_eq!(message.envelope.id(), accepted.id);
        stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(5), task).await???;
        assert_slot_idle(&db, &slot).await?;
        consumer.acknowledge(&message).await?;
        let admitted = checkpoint_position(&db).await?;
        assert!(admitted > before_shutdown);
        let confirmed_after_shutdown = position(&db, &slot).await?;
        assert!(confirmed_after_shutdown <= admitted);
        let mut publisher = transport.open_publisher(replication.clone(), broker.clone()).await?;
        if confirmed_after_shutdown < admitted {
            // The replication client may close before its periodic feedback.
            // Reopen from the slot and handle that permitted replay explicitly.
            publisher = tokio::time::timeout(Duration::from_secs(5), publisher.forward_transaction()).await??;
            let replay = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
                .await??
                .ok_or("expected replay after stopping before WAL feedback")?;
            assert_eq!(replay.envelope.id(), accepted.id);
            consumer.acknowledge(&replay).await?;
        }
        wait_for_position(&db, &slot, admitted).await?;

        // Closing admission must fence writers that have selected Iggy and
        // already reserved an event in an open owner transaction.
        let before_drain = product_updated(tenant);
        let in_flight = db.begin().await?;
        journal.append_root(&in_flight, before_drain.clone()).await?;
        let busy = transport.begin_drain(&publication).await.expect_err("in-flight reservation");
        assert!(busy.to_string().contains("could not obtain lock"), "{busy}");
        assert!(transport.drain_status(&publication).await?.is_none());
        in_flight.commit().await?;

        let first_drain = transport.begin_drain(&publication).await?;
        assert!(PostgresJournalTransport::verify_installation_admission(&db).await.is_err());
        assert_eq!(transport.begin_drain(&publication).await?, first_drain);
        let repeated = journal_command("begin-drain").output().await?;
        assert!(repeated.status.success(), "{}", String::from_utf8_lossy(&repeated.stderr));
        assert!(String::from_utf8_lossy(&repeated.stdout).contains(&first_drain.to_string()));
        let rejected = transport.publish(product_updated(tenant)).await.expect_err("closed journal");
        assert!(rejected.to_string().contains("write admission is closed"));
        let rollback = db.begin().await?;
        assert!(JournalDrainMigration.down(&SchemaManager::new(&rollback)).await.is_err());
        rollback.rollback().await?;
        let canceled = journal_command("cancel-drain").arg(first_drain.to_string()).output().await?;
        assert!(canceled.status.success(), "{}", String::from_utf8_lossy(&canceled.stderr));
        assert!(transport.drain_status(&publication).await?.is_none());
        PostgresJournalTransport::verify_installation_admission(&db).await?;

        let drain = transport.begin_drain(&publication).await?;
        assert!(drain > first_drain);
        assert!(transport.cancel_drain(&publication, first_drain).await.is_err());
        let pending = transport.drain_status(&publication).await?.ok_or("pending drain")?;
        assert_eq!(pending.through, drain);
        assert!(!pending.wal_confirmed());
        let unconfirmed = transport.verify_drained_group(&publication, drain, &broker, "journal-fixture", "domain").await.expect_err("WAL still pending");
        assert!(unconfirmed.to_string().contains("WAL is still pending"));
        publisher.shutdown().await?;
        assert_slot_idle(&db, &slot).await?;
        let publisher = transport.open_publisher(replication.clone(), broker.clone()).await?;
        assert_eq!(transport.begin_drain(&publication).await?, drain);
        let publisher = tokio::time::timeout(
            Duration::from_secs(6),
            publisher.forward_batch(NonZeroUsize::new(3).unwrap(), Duration::from_secs(3)),
        ).await??;
        let admitted = checkpoint_position(&db).await?;
        wait_for_position(&db, &slot, admitted).await?;
        let drained = transport.drain_status(&publication).await?.ok_or("confirmed drain")?;
        assert_eq!(drained.through, drain);
        assert!(drained.wal_confirmed());
        let status = journal_command("drain-status").output().await?;
        assert!(status.status.success(), "{}", String::from_utf8_lossy(&status.stderr));
        assert!(String::from_utf8_lossy(&status.stdout).contains("WAL drain confirmed true"));
        consumer.shutdown().await?;
        let unacknowledged = transport.verify_drained_group(&publication, drain, &broker, "journal-fixture", "domain").await.expect_err("broker acknowledgement still pending");
        assert!(unacknowledged.to_string().contains("outside the initialized delivery boundary"), "{unacknowledged}");
        let consumer = broker.open_persistent_contract_consumer_group("journal-fixture", "domain").await?;
        let message = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??.ok_or("expected the event committed before the drain")?;
        assert_eq!(message.envelope.id(), before_drain.id);
        consumer.acknowledge(&message).await?;
        consumer.shutdown().await?;
        let boundary = transport.verify_drained_group(&publication, drain, &broker, "journal-fixture", "domain").await?;
        assert_eq!(boundary.offsets().get(&message.partition), Some(&message.offset()));

        broker.open_persistent_contract_consumer_group("drain-domain-pending", "domain")
            .await?.shutdown().await?;
        let pending_group = transport.verify_topic_drain(&publication, drain, &broker, "domain", &["journal-fixture"])
            .await.expect_err("an additional registered group is still pending");
        assert!(pending_group.to_string().contains("outside the initialized delivery boundary"), "{pending_group}");
        for group in ["drain-system-required", "drain-system-other"] {
            broker.open_persistent_contract_consumer_group(group, "system").await?.shutdown().await?;
        }
        let boundaries = transport.verify_topic_drain(&publication, drain, &broker, "system", &["drain-system-required"]).await?;
        assert_eq!(boundaries.iter().map(|boundary| boundary.group_name()).collect::<Vec<_>>(),
            ["drain-system-other", "drain-system-required", JOURNAL_MODULE_GROUP]);
        let missing_group = transport.verify_topic_drain(&publication, drain, &broker, "system", &["drain-system-missing"])
            .await.expect_err("deployment group is missing");
        assert!(missing_group.to_string().contains("lacks a required consumer group"));

        transport.cancel_drain(&publication, drain).await?;
        let consumer = broker.open_persistent_contract_consumer_group("journal-fixture", "domain").await?;

        let partial = product_updated(tenant);
        let batch = db.begin().await?;
        journal.append_root(&batch, partial.clone()).await?;
        batch.execute_unprepared(
            "SELECT pg_catalog.pg_logical_emit_message(true, 'rustok.events', 'invalid fixture frame')",
        ).await?;
        batch.commit().await?;
        let (_stop, stopped) = watch::channel(false);
        assert!(
            tokio::time::timeout(
                Duration::from_secs(8),
                publisher.run(NonZeroUsize::new(1).unwrap(), Duration::from_millis(40), stopped),
            )
            .await?
            .is_err(),
        );
        assert_slot_idle(&db, &slot).await?;
        let first = tokio::time::timeout(Duration::from_secs(5), consumer.receive())
            .await??
            .ok_or("expected first event in partial transaction")?;
        assert_eq!(first.envelope.id(), partial.id);
        assert_eq!(position(&db, &slot).await?, admitted);
        assert_eq!(checkpoint_position(&db).await?, admitted);
        consumer.acknowledge(&first).await?;
        consumer.shutdown().await?;

        // The next incarnation starts beyond the unconfirmed transaction, even
        // though it has exactly the same slot name and publication.
        db.execute_unprepared(&format!(
            "SELECT pg_catalog.pg_drop_replication_slot('{slot}');
             SELECT pg_catalog.pg_create_logical_replication_slot('{slot}', 'pgoutput')"
        ))
        .await?;
        assert!(position(&db, &slot).await? > admitted);
        let replaced_slot = transport.open_publisher(replication, broker.clone()).await;
        assert!(matches!(replaced_slot, Err(rustok_core::Error::Validation(message))
            if message.contains("outside its initialized checkpoint")));
        assert!(transport.initialize_checkpoint(&publication).await.is_err());
        assert!(matches!(transport.publish(product_updated(tenant)).await,
            Err(rustok_core::Error::External(message)) if message.contains("checkpoint for WAL slot")));
        Ok::<(), Box<dyn Error + Send + Sync>>(())
    }
    .await;
    let cleanup = db
        .execute_unprepared(&format!(
            "SELECT pg_catalog.pg_drop_replication_slot(slot_name)
             FROM pg_catalog.pg_replication_slots WHERE slot_name = '{slot}';
             DROP PUBLICATION IF EXISTS {publication}; DROP TABLE IF EXISTS {orders}"
        ))
        .await;
    let shutdown = broker.shutdown().await;
    result?;
    cleanup?;
    shutdown?;
    Ok(())
}

async fn assert_slot_idle(db: &DatabaseConnection, slot: &str) -> TestResult<()> {
    let active = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT active FROM pg_catalog.pg_replication_slots WHERE slot_name::text = $1",
            [slot.into()],
        ))
        .await?
        .ok_or("expected replication slot")?;
    assert!(!active.try_get::<bool>("", "active")?);
    Ok(())
}

async fn wait_for_position(db: &DatabaseConnection, slot: &str, expected: Lsn) -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if position(db, slot).await? == expected {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

async fn checkpoint_position(db: &DatabaseConnection) -> TestResult<Lsn> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT admitted_lsn::text AS position FROM iggy_journal_checkpoint",
        ))
        .await?
        .ok_or("journal checkpoint is missing")?;
    Ok(row.try_get::<String>("", "position")?.parse()?)
}

fn product_updated(tenant: Uuid) -> EventEnvelope {
    EventEnvelope::new(
        tenant,
        None,
        DomainEvent::ProductUpdated {
            product_id: Uuid::new_v4(),
        },
    )
}

async fn position(db: &DatabaseConnection, slot: &str) -> TestResult<Lsn> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT confirmed_flush_lsn::text AS position
             FROM pg_catalog.pg_replication_slots WHERE slot_name::text = $1",
            [slot.into()],
        ))
        .await?
        .ok_or("expected journal slot")?;
    let position: String = row.try_get("", "position")?;
    Ok(position.parse()?)
}

async fn assert_outbox_absent(db: &DatabaseConnection) -> TestResult<()> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.to_regclass('sys_events') IS NULL AS absent",
        ))
        .await?
        .ok_or("expected Outbox presence check")?;
    assert!(row.try_get::<bool>("", "absent")?);
    Ok(())
}

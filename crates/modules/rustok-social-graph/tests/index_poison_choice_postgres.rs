#![cfg(feature = "index-consumer")]

use std::{error::Error, sync::Arc, time::Duration};

use rustok_core::MigrationSource;
use rustok_iggy_connector::migrations::{
    ConsumerPoisonIdentity, ConsumerPoisonPublishClaim, ConsumerPoisonReceiptError,
    ConsumerPoisonReceiptStore,
};
use rustok_social_graph::SocialGraphModule;
use rustok_social_graph::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
use rustok_social_graph::index_dlq_receipt::{
    SocialGraphIndexDlqIdentity, SocialGraphIndexDlqPublishClaim, SocialGraphIndexDlqReceiptError,
    SocialGraphIndexDlqReceiptStore,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use sha2::Digest;
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
const DATABASE_ENV: &str = "RUSTOK_SOCIAL_GRAPH_INDEX_POISON_TEST_DATABASE_URL";
const LEASE: Duration = Duration::from_secs(30);

async fn connect(url: &str, schema: Option<&str>) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await?;
    if let Some(schema) = schema {
        db.execute_unprepared(&format!(r#"SET search_path TO "{schema}", public"#))
            .await?;
    }
    Ok(db)
}

fn identities(
    tenant: Uuid,
    offset: u64,
) -> TestResult<(SocialGraphIndexDlqIdentity, ConsumerPoisonIdentity)> {
    let bytes = vec![0xff, 0x01];
    Ok((
        SocialGraphIndexDlqIdentity::new(
            tenant,
            Uuid::new_v4(),
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
            "rustok",
            "domain",
            1,
            offset,
            bytes.clone(),
        )?,
        ConsumerPoisonIdentity::new(
            Uuid::new_v4(),
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
            "rustok",
            "domain",
            1,
            offset,
            bytes,
        )?,
    ))
}

#[tokio::test]
async fn owner_and_neutral_poison_choices_are_mutually_exclusive() -> TestResult<()> {
    let url = match std::env::var(DATABASE_ENV).or_else(|_| std::env::var("DATABASE_URL")) {
        Ok(url) if url.starts_with("postgres://") || url.starts_with("postgresql://") => url,
        _ => {
            tracing::warn!(
                "{DATABASE_ENV} is not configured; skipping PostgreSQL poison-choice fixture"
            );
            return Ok(());
        }
    };
    let control = connect(&url, None).await?;
    let schema = format!("rustok_sg_choice_{}", Uuid::new_v4().simple());
    control
        .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema}""#))
        .await?;
    let result: TestResult<()> = async {
        let owner_db = connect(&url, Some(&schema)).await?;
        let neutral_db = connect(&url, Some(&schema)).await?;
        let projection_db = connect(&url, Some(&schema)).await?;
        owner_db.execute_unprepared("CREATE TABLE tenants (id UUID PRIMARY KEY)").await?;
        let manager = SchemaManager::new(&owner_db);
        for migration in rustok_iggy_connector::migrations::migrations() {
            migration.up(&manager).await?;
        }
        let migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20260727_000004_create_index_dlq_receipts")
            .ok_or("missing Social Graph owner receipt migration")?;
        migration.up(&manager).await?;
        let migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000050_record_index_source_completions")
            .ok_or("missing Social Graph physical completion migration")?;
        migration.up(&manager).await?;
        let migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000051_bind_index_source_routes")
            .ok_or("missing Social Graph physical route migration")?;
        migration.up(&manager).await?;
        let migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000052_record_index_source_route_adoptions")
            .ok_or("missing Social Graph legacy route adoption migration")?;
        migration.up(&manager).await?;
        let admission_migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000053_record_index_source_admission_changes")
            .ok_or("missing Social Graph source admission migration")?;
        admission_migration.up(&manager).await?;
        let drain_migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000054_record_index_source_drain_observations")
            .ok_or("missing Social Graph drain observation migration")?;
        drain_migration.up(&manager).await?;
        let successor_migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000055_record_index_source_successors")
            .ok_or("missing Social Graph successor selection migration")?;
        successor_migration.up(&manager).await?;
        let target_migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000056_record_index_source_target_admissions")
            .ok_or("missing Social Graph target admission migration")?;
        target_migration.up(&manager).await?;
        let transition_migration = SocialGraphModule::new().migrations().into_iter()
            .find(|migration| migration.name() == "m20261211_000057_record_index_source_transitions")
            .ok_or("missing Social Graph namespace transition migration")?;
        transition_migration.up(&manager).await?;
        let tenant = Uuid::new_v4();
        owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres, "INSERT INTO tenants (id) VALUES ($1)", vec![tenant.into()],
        )).await?;
        let owner = SocialGraphIndexDlqReceiptStore::new(owner_db.clone(), std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)).with_source_fence(Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction));
        let neutral = ConsumerPoisonReceiptStore::new(neutral_db)
            .with_claim_guard(Arc::new(owner.clone()));

        let route = "a".repeat(64);
        let other_route = "b".repeat(64);
        let fresh_group = "fixture-fresh-physical-route";
        let second_owner = SocialGraphIndexDlqReceiptStore::new(projection_db.clone(), std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)).with_source_fence(Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction));
        let (first, second) = tokio::join!(
            owner.bind_physical_route(fresh_group, &route),
            second_owner.bind_physical_route(fresh_group, &other_route),
        );
        assert!(matches!((&first, &second),
            (Ok(0), Err(SocialGraphIndexDlqReceiptError::RouteConflict))
            | (Err(SocialGraphIndexDlqReceiptError::RouteConflict), Ok(0))
        ));
        let winner = if first.is_ok() { &route } else { &other_route };
        assert_eq!(owner.bind_physical_route(fresh_group, winner).await?, 0);
        owner.check_physical_route_admission(fresh_group, winner, 0).await?;
        let (pause_a, pause_b) = tokio::join!(
            owner.change_physical_route_admission(fresh_group, winner, 0, false, "fixture-a"),
            second_owner.change_physical_route_admission(fresh_group, winner, 0, false, "fixture-b"),
        );
        assert!(matches!((&pause_a, &pause_b),
            (Ok(1), Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict))
            | (Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict), Ok(1))
        ));
        assert!(matches!(owner.bind_physical_route(fresh_group, winner).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed)));
        assert!(matches!(owner.check_physical_route_admission(fresh_group, winner, 0).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed)));
        assert!(matches!(owner.change_physical_route_admission(fresh_group, winner, 0, true, "fixture").await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)));
        assert_eq!(owner.change_physical_route_admission(fresh_group, winner, 1, true, "fixture").await?, 2);
        assert_eq!(owner.bind_physical_route(fresh_group, winner).await?, 2);
        assert!(matches!(owner.check_physical_route_admission(fresh_group, winner, 0).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed)));
        owner.check_physical_route_admission(fresh_group, winner, 2).await?;
        let status = owner.physical_route_admission(fresh_group).await?.ok_or("missing admission")?;
        assert_eq!(status.generation, 2);
        assert!(status.is_open());
        assert!(admission_migration.down(&manager).await.is_err());
        assert!(matches!(owner.verify_paused_receipt_drain(fresh_group, winner, 1, false).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)));
        assert_eq!(owner.change_physical_route_admission(fresh_group, winner, 2, false, "fixture").await?, 3);
        owner.verify_paused_receipt_drain(fresh_group, winner, 3, false).await?;
        // Exercise evidence lifecycle independently of a live broker. This
        // synthetic SQL fixture is not proof that the route is drained.
        assert!(owner.current_drain_observation(fresh_group).await?.is_none());
        owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_drain_observations (consumer_group, generation, operator_id, evidence) VALUES ($1, 3, 'fixture', '{}'::jsonb)",
            vec![fresh_group.to_owned().into()],
        )).await?;
        assert!(owner.current_drain_observation(fresh_group).await?.is_some());
        assert!(drain_migration.down(&manager).await.is_err());
        // Synthetic selection fixture: exercise durable constraints and
        // invalidation without claiming a live broker drain.
        let reserved = "rustok-social-graph-index-g-0123456789abcdef0123456789abcdef";
        let target = if winner == &route { &other_route } else { &route };
        assert!(owner.current_successor_selection(fresh_group).await?.is_none());
        assert!(owner.current_successor_target_admission(fresh_group).await?.is_none());
        assert!(owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_successors (predecessor_group, predecessor_generation, successor_group, target_route, operator_id) VALUES ($1, 1, $2, $3, 'fixture')",
            vec![fresh_group.to_owned().into(), reserved.into(), target.to_owned().into()],
        )).await.is_err(), "selection without recorded drain evidence must fail");
        owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_successors (predecessor_group, predecessor_generation, successor_group, target_route, operator_id) VALUES ($1, 3, $2, $3, 'fixture')",
            vec![fresh_group.to_owned().into(), reserved.into(), target.to_owned().into()],
        )).await?;
        let selected = owner.current_successor_selection(fresh_group).await?.ok_or("missing selection")?;
        assert_eq!(selected.successor_group, reserved);
        assert_eq!(selected.target_route, *target);
        assert_eq!(selected.predecessor_generation, 3);
        assert!(matches!(owner.bind_physical_route(reserved, target).await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated)));
        assert!(matches!(owner.adopt_legacy_physical_route(reserved, target, "fixture", &"a".repeat(64)).await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated)));
        assert!(owner.current_successor_target_admission(fresh_group).await?.is_none());
        // Synthetic fixture for relational constraints and invalidation only.
        assert!(owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_target_admissions (successor_group, operator_id, boundary) VALUES ($1, 'fixture', '{}'::jsonb)",
            vec!["unreserved".into()],
        )).await.is_err());
        owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_target_admissions (successor_group, operator_id, boundary) VALUES ($1, 'fixture', '{}'::jsonb)",
            vec![reserved.into()],
        )).await?;
        assert!(owner.current_successor_target_admission(fresh_group).await?.is_some());
        assert!(matches!(owner.bind_physical_route(reserved, target).await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated)));
        assert!(target_migration.down(&manager).await.is_err());
        assert!(successor_migration.down(&manager).await.is_err());
        assert_eq!(owner.change_physical_route_admission(fresh_group, winner, 3, true, "fixture").await?, 4);
        assert!(owner.current_successor_selection(fresh_group).await?.is_none());
        assert!(owner.current_successor_target_admission(fresh_group).await?.is_none());
        assert!(owner.current_drain_observation(fresh_group).await?.is_none());
        assert_eq!(owner.change_physical_route_admission(fresh_group, winner, 4, false, "fixture").await?, 5);
        assert!(owner.current_drain_observation(fresh_group).await?.is_none());
        assert!(owner.current_successor_selection(fresh_group).await?.is_none());
        assert!(owner.current_successor_target_admission(fresh_group).await?.is_none());
        let stale_snapshot = projection_db.begin().await?;
        stale_snapshot.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ").await?;
        assert!(matches!(SocialGraphIndexDlqReceiptStore::verify_paused_receipt_drain_on(&rustok_iggy_connector_ports::NeutralGroupReceiptBinding::new(std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction)),
            &stale_snapshot, fresh_group, winner, 3,
        ).await, Err(SocialGraphIndexDlqReceiptError::Storage(_))));
        stale_snapshot.rollback().await?;
        assert!(matches!(owner.verify_paused_receipt_drain(fresh_group, winner, 1, false).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)));
        assert!(matches!(owner.verify_paused_receipt_drain(fresh_group, winner, 5, true).await,
            Err(SocialGraphIndexDlqReceiptError::OutboxDrainIncomplete))); // fixture has no Outbox schema

        // A synthetic transition exercises storage constraints and the
        // retirement guard, not the live broker/WAL observation.
        owner_db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_drain_observations (consumer_group, generation, operator_id, evidence) VALUES ($1, 5, 'fixture', '{}'::jsonb)",
            vec![fresh_group.to_owned().into()],
        )).await?;
        let next = "rustok-social-graph-index-g-abcdef0123456789abcdef0123456789";
        let tx = owner_db.begin().await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_successors (predecessor_group, predecessor_generation, successor_group, target_route, operator_id) VALUES ($1, 5, $2, $3, 'fixture')",
            vec![fresh_group.to_owned().into(), next.into(), target.to_owned().into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_target_admissions (successor_group, operator_id, boundary) VALUES ($1, 'fixture', '{}'::jsonb)",
            vec![next.into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_routes (consumer_group, route_fingerprint) VALUES ($1, $2)",
            vec![next.into(), target.to_owned().into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_admission_changes (consumer_group, generation, operator_id) VALUES ($1, 1, 'fixture')",
            vec![next.into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_transitions (predecessor_group, predecessor_generation, successor_group, operator_id) VALUES ($1, 5, $2, 'fixture')",
            vec![fresh_group.to_owned().into(), next.into()])).await?;
        tx.commit().await?;
        assert!(matches!(owner.change_physical_route_admission(fresh_group, winner, 5, true, "fixture").await,
            Err(SocialGraphIndexDlqReceiptError::NamespaceRetired)));
        assert!(matches!(owner.change_physical_route_admission(next, target, 1, true, "fixture").await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorReleaseRequired)));
        assert!(matches!(owner.bind_physical_route(next, target).await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated)));
        assert!(matches!(owner.check_physical_route_admission(next, target, 1).await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorReleaseRequired)));
        assert!(matches!(owner.check_physical_route_admission(fresh_group, winner, 4).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed)));
        assert!(matches!(owner.verify_paused_receipt_drain(fresh_group, winner, 5, false).await,
            Err(SocialGraphIndexDlqReceiptError::NamespaceRetired)));
        assert_eq!(owner.selected_physical_group().await?, SOCIAL_GRAPH_INDEX_CONSUMER_GROUP);
        assert!(!owner.physical_route_admission(next).await?.ok_or("missing closed successor")?.is_open());
        assert!(owner.current_drain_observation(fresh_group).await?.is_none());
        assert!(owner.current_successor_selection(fresh_group).await?.is_none());
        assert!(owner.current_successor_target_admission(fresh_group).await?.is_none());
        assert!(transition_migration.down(&manager).await.is_err());

        let (owner_id, neutral_id) = identities(tenant, 10)?;
        assert_eq!(owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE).await?,
            SocialGraphIndexDlqPublishClaim::Claimed);
        assert!(matches!(neutral.reserve_and_claim(&neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE).await,
            Err(ConsumerPoisonReceiptError::IdentityConflict)));
        assert!(neutral.find(&neutral_id).await?.is_none());

        // A distinct physical group on another route must not collide with
        // this decision, even if broker coordinates and logical event match.
        let successor = "fixture-successor-namespace";
        owner.bind_physical_route(successor, &other_route).await?;
        let successor_neutral = ConsumerPoisonIdentity::new(
            Uuid::new_v4(), successor, "rustok", "domain", 1, 10, vec![0xff, 0x01],
        )?;
        let successor_owner = SocialGraphIndexDlqIdentity::new(
            tenant, owner_id.event_id, successor, "rustok", "domain", 1, 10, vec![0xff, 0x01],
        )?;
        assert!(owner.find(&successor_owner).await?.is_none());
        assert_eq!(neutral.reserve_and_claim(&successor_neutral, "fixture.neutral", 1, Uuid::new_v4(), LEASE).await?.claim,
            ConsumerPoisonPublishClaim::Claimed);
        assert!(matches!(owner.reserve_and_claim(&successor_owner, "fixture.owner", 1, Uuid::new_v4(), LEASE).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)));
        assert!(owner.find(&owner_id).await?.is_some());

        let (owner_id, neutral_id) = identities(tenant, 11)?;
        assert_eq!(neutral.reserve_and_claim(&neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE).await?.claim,
            ConsumerPoisonPublishClaim::Claimed);
        assert!(matches!(owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)));
        assert!(owner.find(&owner_id).await?.is_none());

        // Two independent connections: whichever transaction commits its
        // choice first makes the competing claim fail without inserting a row.
        for offset in 12..20 {
            let (owner_id, neutral_id) = identities(tenant, offset)?;
            let (owner_claim, neutral_claim) = tokio::time::timeout(Duration::from_secs(10), async {
                tokio::join!(
                    owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE),
                    neutral.reserve_and_claim(&neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE),
                )
            }).await?;
            assert!(matches!((&owner_claim, neutral_claim.as_ref().map(|proof| proof.claim)),
                (Ok(SocialGraphIndexDlqPublishClaim::Claimed), Err(ConsumerPoisonReceiptError::IdentityConflict))
                | (Err(SocialGraphIndexDlqReceiptError::IdentityConflict), Ok(ConsumerPoisonPublishClaim::Claimed))
            ), "unexpected concurrent outcomes: {owner_claim:?}, {neutral_claim:?}");
            assert_ne!(owner.find(&owner_id).await?.is_some(), neutral.find(&neutral_id).await?.is_some());
        }
        // Model the positive completion write on a separate connection.
        // While its transaction holds the shared fence, the neutral claim
        // must not complete. After commit, both poison paths must reject it.
        let (owner_id, neutral_id) = identities(tenant, 30)?;
        let transaction = projection_db.begin().await?;
        let source = rustok_iggy_connector_ports::NeutralSourceCoordinate {
            consumer_group: owner_id.consumer_group.clone(), stream: owner_id.source_stream.clone(),
            topic: owner_id.source_topic.clone(), partition: owner_id.source_partition, offset: owner_id.source_offset,
        };
        use rustok_iggy_connector_ports::ConsumerPoisonSourceFencePort;
        rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction.fence_owner_choice_on(&transaction, &source).await?.validate_for(&source)?;
        transaction.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_completions (consumer_group, source_stream, source_topic, source_partition, source_offset, tenant_id, event_id, payload_sha256) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
            vec![owner_id.consumer_group.clone().into(), owner_id.source_stream.clone().into(),
                owner_id.source_topic.clone().into(), i64::from(owner_id.source_partition).into(),
                (owner_id.source_offset as i64).into(), tenant.into(), owner_id.event_id.into(),
                sha2::Sha256::digest(&owner_id.payload).to_vec().into()],
        )).await?;
        let neutral_claim = neutral.reserve_and_claim(
            &neutral_id, "fixture.neutral", 1, Uuid::new_v4(), LEASE,
        );
        tokio::pin!(neutral_claim);
        assert!(tokio::time::timeout(Duration::from_millis(150), &mut neutral_claim).await.is_err(),
            "neutral claim must wait while projection owns the source fence");
        transaction.commit().await?;
        assert!(matches!(tokio::time::timeout(Duration::from_secs(10), &mut neutral_claim).await?,
            Err(ConsumerPoisonReceiptError::IdentityConflict)));
        assert!(matches!(owner.reserve_and_claim(&owner_id, "fixture.owner", 1, Uuid::new_v4(), LEASE).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)));
        assert!(owner.find(&owner_id).await?.is_none());
        assert!(neutral.find(&neutral_id).await?.is_none());
        assert!(matches!(owner.bind_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route).await,
            Err(SocialGraphIndexDlqReceiptError::UnboundPhysicalHistory)));
        assert!(matches!(owner.bind_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &other_route).await,
            Err(SocialGraphIndexDlqReceiptError::UnboundPhysicalHistory)));
        let evidence = "c".repeat(64);
        let other_evidence = "d".repeat(64);
        // A fresh binding cannot be relabelled as a historical adoption.
        assert!(matches!(owner.adopt_legacy_physical_route(fresh_group, winner, "fixture", &evidence).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdoptionConflict)));
        // An active receipt write makes offline adoption fail immediately.
        let blocking = projection_db.begin().await?;
        blocking.execute_unprepared("LOCK TABLE social_graph_index_source_completions IN ROW EXCLUSIVE MODE").await?;
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), owner.adopt_legacy_physical_route(
                SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, "fixture", &evidence,
            )).await?,
            Err(SocialGraphIndexDlqReceiptError::Storage(_))
        ));
        blocking.rollback().await?;
        owner.adopt_legacy_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, "fixture", &evidence).await?;
        owner.adopt_legacy_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, "fixture", &evidence).await?;
        owner.bind_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route).await?;
        assert!(matches!(owner.adopt_legacy_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, "fixture", &other_evidence).await,
            Err(SocialGraphIndexDlqReceiptError::RouteAdoptionConflict)));
        assert!(matches!(owner.bind_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &other_route).await,
            Err(SocialGraphIndexDlqReceiptError::RouteConflict)));
        assert!(matches!(owner.adopt_legacy_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &other_route, "fixture", &evidence).await,
            Err(SocialGraphIndexDlqReceiptError::RouteConflict)));
        assert!(matches!(migration.down(&manager).await, Err(_)));
        assert_eq!(owner.change_physical_route_admission(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, 0, false, "fixture").await?, 1);
        assert!(matches!(owner.verify_paused_receipt_drain(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, 1, false).await,
            Err(SocialGraphIndexDlqReceiptError::OwnerDrainIncomplete)));
        // Exercise both independently. These test-only settlements are not
        // maintenance operations and do not authorize real broker ACKs.
        owner_db.execute_unprepared("UPDATE social_graph_index_dlq_receipts SET state = 'acknowledged', published_at = CURRENT_TIMESTAMP, acknowledged_at = CURRENT_TIMESTAMP, publisher_id = NULL, lease_expires_at = NULL").await?;
        assert!(matches!(owner.verify_paused_receipt_drain(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, 1, false).await,
            Err(SocialGraphIndexDlqReceiptError::NeutralDrainIncomplete)));

        // Synthetic canonical transition for selected-group inspection only.
        // In production the preceding incomplete drain would block this.
        let canonical_next = "rustok-social-graph-index-g-11111111111111111111111111111111";
        let tx = owner_db.begin().await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_drain_observations (consumer_group, generation, operator_id, evidence) VALUES ($1, 1, 'fixture', '{}'::jsonb)",
            vec![SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_successors (predecessor_group, predecessor_generation, successor_group, target_route, operator_id) VALUES ($1, 1, $2, $3, 'fixture')",
            vec![SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into(), canonical_next.into(), other_route.clone().into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_target_admissions (successor_group, operator_id, boundary) VALUES ($1, 'fixture', '{}'::jsonb)",
            vec![canonical_next.into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_routes (consumer_group, route_fingerprint) VALUES ($1, $2)",
            vec![canonical_next.into(), other_route.clone().into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_admission_changes (consumer_group, generation, operator_id) VALUES ($1, 1, 'fixture')",
            vec![canonical_next.into()])).await?;
        tx.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_transitions (predecessor_group, predecessor_generation, successor_group, operator_id) VALUES ($1, 1, $2, 'fixture')",
            vec![SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.into(), canonical_next.into()])).await?;
        tx.commit().await?;
        assert_eq!(owner.selected_physical_group().await?, canonical_next);
        assert!(matches!(owner.change_physical_route_admission(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, &route, 1, true, "fixture").await,
            Err(SocialGraphIndexDlqReceiptError::NamespaceRetired)));
        Ok(())
    }.await;
    control
        .execute_unprepared(&format!(r#"DROP SCHEMA "{schema}" CASCADE"#))
        .await?;
    result
}

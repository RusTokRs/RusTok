#![cfg(feature = "mod-flex")]

#[path = "support/flex_journal_order.rs"]
mod flex_journal_order;
mod support;

use std::{collections::HashMap, error::Error, io, sync::Arc, time::Duration};

use flex::{
    CreateFlexEntryCommand, CreateFlexSchemaCommand, FlexModule, FlexStandaloneService,
    FlexStandaloneTranslationProgressOwnerPort, UpdateFlexSchemaCommand,
};
use rustok_api::{PortActor, PortContext, PortErrorKind, TenantLocale};
use rustok_core::{
    ModuleRegistry,
    field_schema::{FieldDefinition, FieldType},
};
use rustok_migrations::Migrator;
use rustok_server::{
    auth::AuthConfig,
    common::settings::RustokSettings,
    services::{
        flex_standalone_service::FlexStandaloneSeaOrmService,
        flex_standalone_translation_owner::ServerFlexStandaloneTranslationOwner,
        module_event_dispatcher::build_shared_runtime_extensions_with_host_providers,
        server_runtime_context::ServerRuntimeContext,
    },
};
use rustok_test_utils::translation::assert_change_cursor_replay;
use rustok_test_utils::{
    assert_postgres_url, connect_postgres,
    postgres_fixture::{FixtureFailure, PostgresDatabase, with_postgres_database},
    unique_postgres_database_name,
};
use rustok_translation_targets::{
    ListTranslationResourcesRequest, OwnerSlug, ReadTranslationResourceRequest, ResourceKind,
    TranslationFieldPatch, TranslationPatchRequest, TranslationResourceLifecycle,
    TranslationTargetChangesRequest, TranslationTargetProgressRequest, TranslationTargetProvider,
    translation_target_registry,
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, RuntimeErr, Statement, TransactionTrait,
};
use sea_orm_migration::{MigratorTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

const ADMIN_URL_ENV: &str = "RUSTOK_MIGRATION_SMOKE_ADMIN_URL";
const OWNER_SLUG: &str = "flex";
const RESOURCE_KIND: &str = "standalone_localized_value";

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[tokio::test]
#[ignore = "requires explicit disposable PostgreSQL admin access and logical WAL"]
async fn flex_schema_writes_use_the_selected_journal_without_outbox() -> TestResult<()> {
    let admin_url = std::env::var(ADMIN_URL_ENV)?;
    assert_postgres_url(&admin_url);
    let database_name = unique_postgres_database_name("rustok_flex_selected_journal");
    let slot = format!("flex_events_{}", Uuid::new_v4().simple());
    let owned_slot = slot.clone();
    with_postgres_database(&admin_url, &database_name, move |fixture| async move {
        check_selected_journal(fixture.connection(), &owned_slot).await
    })
    .await?;
    // PostgreSQL drops inactive database-specific logical slots under the
    // exclusive database lock. Never drop a cluster-global slot by name.
    assert_slot_removed(&admin_url, &database_name, &slot).await
}

async fn create_logical_slot(db: &DatabaseConnection, slot: &str) -> Result<(), DbErr> {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT pg_create_logical_replication_slot($1::text::name, 'pgoutput')",
        [slot.into()],
    ))
    .await?;
    Ok(())
}

async fn logical_slot_database(
    db: &DatabaseConnection,
    slot: &str,
) -> Result<Option<String>, DbErr> {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT database::text AS database_name FROM pg_catalog.pg_replication_slots
         WHERE slot_name::text = $1",
        [slot.into()],
    ))
    .await?
    .map(|row| row.try_get("", "database_name"))
    .transpose()
}

async fn database_exists(db: &DatabaseConnection, name: &str) -> Result<bool, DbErr> {
    db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_database WHERE datname = $1) AS present",
        [name.into()],
    ))
    .await?
    .ok_or_else(|| DbErr::Custom("database existence query returned no row".into()))?
    .try_get("", "present")
}

async fn assert_slot_removed(admin_url: &str, name: &str, slot: &str) -> TestResult<()> {
    let observer = connect_postgres(admin_url).await?;
    let observation = async {
        Ok::<_, DbErr>((
            database_exists(&observer, name).await?,
            logical_slot_database(&observer, slot).await?,
        ))
    }
    .await;
    let close = observer.close().await;
    let (database_present, slot_location) = observation?;
    close?;
    assert!(!database_present, "owned database remained after cleanup");
    assert!(
        slot_location.is_none(),
        "owned logical slot remained after cleanup"
    );
    Ok(())
}

async fn assert_slot_database(
    db: &DatabaseConnection,
    slot: &str,
    name: &str,
) -> Result<(), DbErr> {
    assert_eq!(
        logical_slot_database(db, slot).await?.as_deref(),
        Some(name)
    );
    Ok(())
}

fn is_duplicate_slot(error: &DbErr) -> bool {
    let driver = match error {
        DbErr::Exec(RuntimeErr::SqlxError(driver))
        | DbErr::Query(RuntimeErr::SqlxError(driver)) => driver,
        _ => return false,
    };
    driver
        .as_database_error()
        .and_then(|database| database.code())
        .as_deref()
        == Some("42710")
}

#[tokio::test]
#[ignore = "requires explicit disposable PostgreSQL admin access and logical WAL"]
async fn flex_logical_slot_collision_and_cancellation_preserve_the_other_database() -> TestResult<()>
{
    let admin_url = std::env::var(ADMIN_URL_ENV)?;
    assert_postgres_url(&admin_url);
    let sentinel_name = unique_postgres_database_name("rustok_flex_slot_sentinel");
    let sentinel_slot = format!("flex_events_{}", Uuid::new_v4().simple());
    let nested_admin = admin_url.clone();
    let witness_name = sentinel_name.clone();
    let witness_slot = sentinel_slot.clone();
    with_postgres_database(&admin_url, &sentinel_name, move |sentinel| async move {
        let witness = sentinel.connection();
        create_logical_slot(&witness, &witness_slot).await?;
        assert_slot_database(&witness, &witness_slot, &witness_name).await?;
        verify_slot_collision(&nested_admin, &witness, &witness_slot).await?;
        assert_slot_database(&witness, &witness_slot, &witness_name).await?;
        verify_slot_cancellation(&nested_admin, &witness).await?;
        assert_slot_database(&witness, &witness_slot, &witness_name).await?;
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    })
    .await?;
    assert_slot_removed(&admin_url, &sentinel_name, &sentinel_slot).await
}

async fn verify_slot_collision(
    admin_url: &str,
    witness: &DatabaseConnection,
    slot: &str,
) -> TestResult<()> {
    // A slot is cluster-global by name, but owned by a specific database.
    // Failure to create it in another owned database must not delete it.
    let collision_name = unique_postgres_database_name("rustok_flex_slot_collision");
    let duplicate_slot = slot.to_owned();
    let duplicate = with_postgres_database(admin_url, &collision_name, move |fixture| async move {
        create_logical_slot(&fixture.connection(), &duplicate_slot).await
    })
    .await
    .expect_err("a duplicate slot must fail exclusive creation");
    assert!(
        matches!(&duplicate.primary, Some(FixtureFailure::Work(error)) if is_duplicate_slot(error))
    );
    assert!(duplicate.cleanup.is_empty());
    assert!(!database_exists(witness, &collision_name).await?);
    Ok(())
}

async fn verify_slot_cancellation(admin_url: &str, witness: &DatabaseConnection) -> TestResult<()> {
    // Register the primary pool and wait for an actual slot to exist.
    // Dropping this caller cancels its worker; the supervisor still owns
    // the database and its inactive slot. The caller future is not spawned.
    let cancelled_name = unique_postgres_database_name("rustok_flex_slot_cancel");
    let cancelled_slot = format!("flex_events_{}", Uuid::new_v4().simple());
    let created_slot = cancelled_slot.clone();
    let (started, ready) = tokio::sync::oneshot::channel();
    let mut caller = Box::pin(with_postgres_database(
        admin_url,
        &cancelled_name,
        move |fixture| async move {
            create_logical_slot(&fixture.connection(), &created_slot).await?;
            started
                .send(())
                .map_err(|_| DbErr::Custom("slot readiness receiver closed".into()))?;
            std::future::pending::<Result<(), DbErr>>().await
        },
    ));
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::select! {
            result = &mut caller => {
                result?;
                return Err(test_error("slot fixture returned before cancellation").into());
            }
            signal = ready => signal?,
        }
        Ok::<_, Box<dyn Error + Send + Sync>>(())
    })
    .await??;
    assert_slot_database(witness, &cancelled_slot, &cancelled_name).await?;
    drop(caller);

    tokio::time::timeout(Duration::from_secs(30), async {
        while database_exists(witness, &cancelled_name).await?
            || logical_slot_database(witness, &cancelled_slot)
                .await?
                .is_some()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok::<_, DbErr>(())
    })
    .await??;
    Ok(())
}

async fn check_selected_journal(db: DatabaseConnection, slot: &str) -> TestResult<()> {
    use rustok_core::events::{EventTransport, MemoryTransport};
    use rustok_iggy::{
        migrations::journal_migrations,
        postgres_journal::{PostgresEventJournal, PostgresJournalTransport},
    };
    use rustok_server::common::settings::EventDeliveryProfile;
    use rustok_server::services::{
        event_bus::transactional_event_bus_from_context, event_transport_factory::EventRuntime,
    };

    let manager = SchemaManager::new(&db);
    let required = [
        "m20250101_000001_create_tenants",
        "m20260317_000001_create_flex_standalone_tables",
        "m20260405_000002_split_flex_schema_localized_fields",
        "m20260909_000002_add_schema_translation_change_journal",
        "m20261219_000002_order_flex_schema_translation_change_commits",
    ];
    let mut applied = 0;
    for migration in Migrator::migrations() {
        if required.contains(&migration.name()) {
            migration.up(&manager).await?;
            applied += 1;
        }
    }
    assert_eq!(applied, required.len());
    let migration_tx = db.begin().await?;
    let journal_schema = SchemaManager::new(&migration_tx);
    for migration in journal_migrations() {
        migration.up(&journal_schema).await?;
    }
    migration_tx.commit().await?;
    let tenant = Uuid::new_v4();
    seed_tenant(&db, tenant).await?;
    let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
    let _: rustok_core::events::TransactionalEventBus = transactional_event_bus_from_context(&ctx);
    let transport = Arc::new(PostgresJournalTransport::new(
        db.clone(),
        PostgresEventJournal::new(slot)?,
    )?);
    let selected_transport: Arc<dyn EventTransport> = transport.clone();
    ctx.shared_insert(Arc::new(EventRuntime {
        delivery_profile: EventDeliveryProfile::OutboxIggy,
        iggy_mode: None,
        iggy_consumer_runtime: None,
        transport: selected_transport,
        listener_bus: MemoryTransport::new().event_bus(),
        relay_config: None,
        outbox_retention: None,
        owner_receipt_retention: None,
        channel_capacity: 16,
        relay_fallback_active: false,
    }));
    let service = FlexStandaloneSeaOrmService::new(
        db.clone(),
        Arc::new(transactional_event_bus_from_context(&ctx)),
    );
    let input = || CreateFlexSchemaCommand {
        slug: "selected_journal".into(),
        name: "Selected journal".into(),
        description: None,
        fields_config: vec![localized_definition(true)],
        settings: None,
        is_active: Some(true),
    };
    assert!(
        service
            .create_schema(
                tenant,
                &rustok_api::RuntimeLocale::new("en").unwrap(),
                None,
                input()
            )
            .await
            .is_err()
    );
    assert!(
        service
            .list_schemas(tenant, &rustok_api::RuntimeLocale::new("en").unwrap())
            .await?
            .is_empty()
    );
    create_logical_slot(&db, slot).await?;
    db.execute_unprepared(&format!("CREATE PUBLICATION {slot}"))
        .await?;
    transport.initialize_checkpoint(slot).await?;
    // The local checkpoint alone is not writer admission. This fixture tests
    // the selected PostgreSQL writer, not a live broker's route enrollment.
    assert!(
        service
            .create_schema(
                tenant,
                &rustok_api::RuntimeLocale::new("en").unwrap(),
                None,
                input()
            )
            .await
            .is_err()
    );
    assert!(
        service
            .list_schemas(tenant, &rustok_api::RuntimeLocale::new("en").unwrap())
            .await?
            .is_empty()
    );
    let bound = db
        .execute_unprepared(
            "UPDATE iggy_journal_checkpoint SET broker_route = repeat('a', 64)
             WHERE singleton AND broker_route IS NULL",
        )
        .await?;
    assert_eq!(bound.rows_affected(), 1);
    let schema = service
        .create_schema(
            tenant,
            &rustok_api::RuntimeLocale::new("en").unwrap(),
            None,
            input(),
        )
        .await?;
    assert_eq!(
        service
            .list_schemas(tenant, &rustok_api::RuntimeLocale::new("en").unwrap())
            .await?
            .len(),
        1
    );
    assert!(
        db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM flex_schema_translation_change_journal AS change
         JOIN iggy_event_publications AS event ON event.event_id = change.root_event_id
         WHERE change.schema_id = $1",
            [schema.id.into()],
        ))
        .await?
        .is_some()
    );
    assert!(!manager.has_table("sys_events").await?);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires explicit RUSTOK_MIGRATION_SMOKE_ADMIN_URL and disposable PostgreSQL admin access"]
async fn flex_standalone_registered_translation_provider_multi_replica_evidence_postgres()
-> TestResult<()> {
    let admin_url = std::env::var(ADMIN_URL_ENV).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("set {ADMIN_URL_ENV} explicitly to a disposable PostgreSQL admin URL"),
        )
    })?;
    assert_postgres_url(&admin_url);

    let database_name =
        unique_postgres_database_name("rustok_flex_standalone_translation_evidence");
    with_postgres_database(&admin_url, &database_name, run_contract).await?;
    Ok(())
}

async fn run_contract(database: PostgresDatabase) -> TestResult<()> {
    let seed_connection = database.connection();
    Migrator::up(&seed_connection, None).await?;

    let tenant_id = Uuid::new_v4();
    seed_tenant(&seed_connection, tenant_id).await?;
    let standalone = FlexStandaloneSeaOrmService::new(
        seed_connection.clone(),
        std::sync::Arc::new(rustok_outbox::OutboxTransport::new(seed_connection.clone())),
    );
    let schema = standalone
        .create_schema(
            tenant_id,
            &rustok_api::RuntimeLocale::new("en").unwrap(),
            Some(Uuid::new_v4()),
            CreateFlexSchemaCommand {
                slug: "translation_evidence".to_string(),
                name: "Translation Evidence".to_string(),
                description: None,
                fields_config: vec![localized_definition(true)],
                settings: None,
                is_active: Some(true),
            },
        )
        .await?;
    let entry = standalone
        .create_entry(
            tenant_id,
            &rustok_api::RuntimeLocale::new("en").unwrap(),
            Some(Uuid::new_v4()),
            CreateFlexEntryCommand {
                schema_id: schema.id,
                entity_type: None,
                entity_id: None,
                data: json!({"tagline": "Launch entry"}),
                status: Some("published".to_string()),
            },
        )
        .await?;

    let auth_config = support::test_auth_config();
    let seed_provider = registered_provider(seed_connection.clone(), auth_config.clone())?;
    let commit_order_tenant = Uuid::new_v4();
    seed_tenant(&seed_connection, commit_order_tenant).await?;
    let journal_fixture_schema = standalone
        .create_schema(
            commit_order_tenant,
            &rustok_api::RuntimeLocale::new("en").unwrap(),
            None,
            CreateFlexSchemaCommand {
                slug: "commit_order_evidence".into(),
                name: "Commit order evidence".into(),
                description: None,
                fields_config: vec![localized_definition(true)],
                settings: None,
                is_active: Some(true),
            },
        )
        .await?;
    flex_journal_order::assert_flex_value_journal_commit_order(
        &seed_connection,
        seed_provider.as_ref(),
        read_context(commit_order_tenant, "commit-order-poll"),
        |id| {
            Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT rustok_flex_bump_standalone_translation_resource($1, $2, $3, 'active')",
                [
                    commit_order_tenant.into(),
                    id.into(),
                    journal_fixture_schema.id.into(),
                ],
            )
        },
    )
    .await?;

    let listed = seed_provider
        .list_resources(
            read_context(tenant_id, "seed-list"),
            ListTranslationResourcesRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
                cursor: None,
                limit: 10,
            },
        )
        .await?;
    if listed.resources.len() != 1 || listed.next_cursor.is_some() {
        return Err(test_error(format!(
            "registered Flex standalone provider returned unexpected inventory page: {listed:?}"
        ))
        .into());
    }
    let identity = listed.resources[0].identity.clone();
    let schema_id = schema.id.to_string();
    let entry_id = entry.id.to_string();
    if identity.owner_slug.as_str() != OWNER_SLUG
        || identity.resource_kind.as_str() != RESOURCE_KIND
        || identity.resource_id.as_str() != entry_id.as_str()
        || identity.subresource_id.as_ref().map(|value| value.as_str()) != Some(schema_id.as_str())
    {
        return Err(test_error(format!(
            "registered Flex standalone provider returned unexpected identity: {identity:?}"
        ))
        .into());
    }

    let source_changes = seed_provider
        .read_changes(
            read_context(tenant_id, "source-cursor"),
            TranslationTargetChangesRequest {
                after: None,
                limit: 10,
            },
        )
        .await?;
    if source_changes.changes.len() != 1
        || source_changes.changes[0].identity != identity
        || source_changes.changes[0].lifecycle != TranslationResourceLifecycle::Active
    {
        return Err(test_error(format!(
            "initial standalone source write did not retain one active Translation change: {source_changes:?}"
        ))
        .into());
    }
    let source_cursor = source_changes
        .next_cursor
        .ok_or_else(|| test_error("source Flex standalone change cursor is missing"))?;
    drop(seed_provider);

    let first_connection = database.connect().await?;
    let second_connection = database.connect().await?;
    let first_provider = registered_provider(first_connection.clone(), auth_config.clone())?;
    let second_provider = registered_provider(second_connection.clone(), auth_config.clone())?;
    let read_request = ReadTranslationResourceRequest {
        identity: identity.clone(),
        source_locale: TenantLocale::new("en")?,
        target_locale: TenantLocale::new("fr")?,
    };
    let first_snapshot = first_provider
        .read_resource(
            read_context(tenant_id, "replica-one-read"),
            read_request.clone(),
        )
        .await?;
    let second_snapshot = second_provider
        .read_resource(
            read_context(tenant_id, "replica-two-read"),
            read_request.clone(),
        )
        .await?;
    if first_snapshot != second_snapshot
        || first_snapshot.fields.len() != 1
        || first_snapshot.fields[0].source_value != "Launch entry"
        || first_snapshot.fields[0].exact_target_value.is_some()
        || first_snapshot.target_revision.is_some()
        || !first_snapshot.fields[0].descriptor.required
    {
        return Err(test_error(format!(
            "independent registered standalone providers did not read the same untranslated snapshot: first={first_snapshot:?}, second={second_snapshot:?}"
        ))
        .into());
    }

    let left_patch = patch_from_snapshot(&first_snapshot, "Entree de lancement A", "a");
    let right_patch = patch_from_snapshot(&second_snapshot, "Entree de lancement B", "b");
    let validation = first_provider
        .validate_patch(
            read_context(tenant_id, "replica-one-validate"),
            left_patch.clone(),
        )
        .await?;
    if !validation.accepted || !validation.issues.is_empty() {
        return Err(test_error(format!(
            "registered Flex standalone provider rejected a valid exact patch: {validation:?}"
        ))
        .into());
    }

    let left_key = "flex-standalone-postgres-apply-a";
    let right_key = "flex-standalone-postgres-apply-b";
    let left = first_provider.apply_patch(
        apply_context(tenant_id, "replica-one-apply", left_key),
        left_patch.clone(),
    );
    let right = second_provider.apply_patch(
        apply_context(tenant_id, "replica-two-apply", right_key),
        right_patch.clone(),
    );
    let (left, right) = tokio::join!(left, right);

    let (winner_patch, winner_key, receipt, loser) = match (left, right) {
        (Ok(receipt), Err(loser)) => (left_patch, left_key, receipt, loser),
        (Err(loser), Ok(receipt)) => (right_patch, right_key, receipt, loser),
        other => {
            return Err(test_error(format!(
                "exactly one concurrent Flex standalone translation apply must win: {other:?}"
            ))
            .into());
        }
    };
    if loser.kind != PortErrorKind::Conflict {
        return Err(test_error(format!(
            "concurrent Flex standalone loser returned unexpected error: {loser:?}"
        ))
        .into());
    }

    drop(first_provider);
    drop(second_provider);
    first_connection.close().await?;
    second_connection.close().await?;

    let observer_connection = database.connect().await?;
    let observer_provider = registered_provider(observer_connection.clone(), auth_config.clone())?;
    let applied = observer_provider
        .read_resource(
            read_context(tenant_id, "observer-read"),
            read_request.clone(),
        )
        .await?;
    let expected_value = winner_patch
        .fields
        .first()
        .ok_or_else(|| test_error("winning Flex standalone patch has no field"))?
        .value
        .as_str()
        .to_string();
    if applied.fields.len() != 1
        || applied.fields[0].exact_target_value.as_deref() != Some(expected_value.as_str())
        || applied.summary.resource_revision != receipt.resource_revision
        || applied.target_revision.as_ref() != Some(&receipt.target_revision)
    {
        return Err(test_error(format!(
            "fresh registered standalone provider did not recover the winning exact target: {applied:?}"
        ))
        .into());
    }

    let target_changes = observer_provider
        .read_changes(
            read_context(tenant_id, "observer-cursor"),
            TranslationTargetChangesRequest {
                after: Some(source_cursor),
                limit: 10,
            },
        )
        .await?;
    if target_changes.changes.len() != 1
        || target_changes.changes[0].identity != identity
        || target_changes.changes[0].resource_revision != receipt.resource_revision
        || target_changes.changes[0].lifecycle != TranslationResourceLifecycle::Active
    {
        return Err(test_error(format!(
            "unexpected bounded Flex standalone target change page: {target_changes:?}"
        ))
        .into());
    }
    let target_cursor = target_changes
        .next_cursor
        .ok_or_else(|| test_error("target Flex standalone change cursor is missing"))?;
    drop(observer_provider);
    observer_connection.close().await?;

    let recovery_connection = database.connect().await?;
    let recovery_provider = registered_provider(recovery_connection.clone(), auth_config.clone())?;
    let replay = recovery_provider
        .apply_patch(
            apply_context(tenant_id, "recovery-replay", winner_key),
            winner_patch,
        )
        .await?;
    if replay != receipt {
        return Err(test_error(
            "fresh registered standalone provider did not replay the exact owner receipt",
        )
        .into());
    }

    let resumed = recovery_provider
        .read_changes(
            read_context(tenant_id, "recovery-cursor"),
            TranslationTargetChangesRequest {
                after: Some(target_cursor.clone()),
                limit: 10,
            },
        )
        .await?;
    if !resumed.changes.is_empty() {
        return Err(test_error(format!(
            "Flex standalone ChangeCursor recovery redelivered committed work: {resumed:?}"
        ))
        .into());
    }

    let progress = recovery_provider
        .read_progress(
            read_context(tenant_id, "recovery-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    if progress.resources != 1
        || progress.complete_resources != 1
        || progress.required_units != 1
        || progress.exact_required_units != 1
        || progress.optional_units != 0
        || progress.exact_optional_units != 0
        || progress.owner_change_cursor.as_ref() != Some(&target_cursor)
    {
        return Err(test_error(format!(
            "recovered Flex standalone aggregate progress is inconsistent: {progress:?}"
        ))
        .into());
    }

    standalone
        .update_schema(
            tenant_id,
            &rustok_api::RuntimeLocale::new("en").unwrap(),
            Some(Uuid::new_v4()),
            schema.id,
            UpdateFlexSchemaCommand {
                fields_config: Some(vec![localized_definition(false)]),
                ..Default::default()
            },
        )
        .await?;

    let schema_changes = recovery_provider
        .read_changes(
            read_context(tenant_id, "schema-fanout-cursor"),
            TranslationTargetChangesRequest {
                after: Some(target_cursor),
                limit: 10,
            },
        )
        .await?;
    if schema_changes.changes.len() != 1
        || schema_changes.changes[0].identity != identity
        || schema_changes.changes[0].lifecycle != TranslationResourceLifecycle::Active
        || schema_changes.changes[0].resource_revision == receipt.resource_revision
    {
        return Err(test_error(format!(
            "translation-relevant standalone schema update did not fan out one active resource change: {schema_changes:?}"
        ))
        .into());
    }
    let schema_revision = schema_changes.changes[0].resource_revision.clone();
    let schema_cursor = schema_changes
        .next_cursor
        .ok_or_else(|| test_error("schema fan-out Flex standalone change cursor is missing"))?;

    let schema_snapshot = recovery_provider
        .read_resource(
            read_context(tenant_id, "schema-fanout-read"),
            read_request.clone(),
        )
        .await?;
    if schema_snapshot.summary.resource_revision != schema_revision
        || schema_snapshot.fields.len() != 1
        || schema_snapshot.fields[0].descriptor.required
        || schema_snapshot.fields[0].exact_target_value.as_deref() != Some(expected_value.as_str())
    {
        return Err(test_error(format!(
            "schema fan-out did not preserve exact values under the new standalone aggregate revision: {schema_snapshot:?}"
        ))
        .into());
    }

    let schema_progress = recovery_provider
        .read_progress(
            read_context(tenant_id, "schema-fanout-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    if schema_progress.resources != 1
        || schema_progress.complete_resources != 1
        || schema_progress.required_units != 0
        || schema_progress.exact_required_units != 0
        || schema_progress.optional_units != 1
        || schema_progress.exact_optional_units != 1
        || schema_progress.owner_change_cursor.as_ref() != Some(&schema_cursor)
    {
        return Err(test_error(format!(
            "schema fan-out did not recompute Flex standalone progress from the live definition: {schema_progress:?}"
        ))
        .into());
    }

    seed_connection
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE flex_entry_localized_values SET data = $1 WHERE tenant_id = $2 AND entry_id = $3 AND locale = $4",
            vec![
                json!({"tagline": "Launch entry revised"}).into(),
                tenant_id.into(),
                entry.id.into(),
                "en".into(),
            ],
        ))
        .await?;

    let direct_changes = recovery_provider
        .read_changes(
            read_context(tenant_id, "direct-owner-cursor"),
            TranslationTargetChangesRequest {
                after: Some(schema_cursor),
                limit: 10,
            },
        )
        .await?;
    if direct_changes.changes.len() != 1
        || direct_changes.changes[0].identity != identity
        || direct_changes.changes[0].lifecycle != TranslationResourceLifecycle::Active
        || direct_changes.changes[0].resource_revision == schema_revision
    {
        return Err(test_error(format!(
            "direct standalone localized owner write bypassed durable Translation change evidence: {direct_changes:?}"
        ))
        .into());
    }
    let direct_revision = direct_changes.changes[0].resource_revision.clone();
    let direct_cursor = direct_changes
        .next_cursor
        .ok_or_else(|| test_error("direct-write Flex standalone change cursor is missing"))?;

    let direct_snapshot = recovery_provider
        .read_resource(
            read_context(tenant_id, "direct-owner-read"),
            read_request.clone(),
        )
        .await?;
    if direct_snapshot.summary.resource_revision != direct_revision
        || direct_snapshot.fields.len() != 1
        || direct_snapshot.fields[0].source_value != "Launch entry revised"
        || direct_snapshot.fields[0].exact_target_value.as_deref() != Some(expected_value.as_str())
    {
        return Err(test_error(format!(
            "direct standalone owner write was not visible through the registered provider: {direct_snapshot:?}"
        ))
        .into());
    }

    standalone
        .delete_entry(tenant_id, Some(Uuid::new_v4()), schema.id, entry.id)
        .await?;

    drop(recovery_provider);
    recovery_connection.close().await?;

    let deletion_connection = database.connect().await?;
    let deletion_provider = registered_provider(deletion_connection.clone(), auth_config.clone())?;
    let deletion_changes = deletion_provider
        .read_changes(
            read_context(tenant_id, "deletion-cursor"),
            TranslationTargetChangesRequest {
                after: Some(direct_cursor),
                limit: 10,
            },
        )
        .await?;
    let expected_deleted_revision = format!("deleted:{}:{}", schema.id, entry.id);
    if deletion_changes.changes.len() != 1
        || deletion_changes.changes[0].identity != identity
        || deletion_changes.changes[0].lifecycle != TranslationResourceLifecycle::Deleted
        || deletion_changes.changes[0].resource_revision.as_str()
            != expected_deleted_revision.as_str()
    {
        return Err(test_error(format!(
            "standalone hard delete did not retain the final tombstone: {deletion_changes:?}"
        ))
        .into());
    }
    let deletion_cursor = deletion_changes
        .next_cursor
        .ok_or_else(|| test_error("deleted Flex standalone change cursor is missing"))?;

    let deleted_read = deletion_provider
        .read_resource(
            read_context(tenant_id, "deletion-read"),
            read_request.clone(),
        )
        .await
        .expect_err("hard-deleted standalone entry must not remain readable through Translation");
    if deleted_read.kind != PortErrorKind::NotFound {
        return Err(test_error(format!(
            "hard-deleted Flex standalone resource returned unexpected read error: {deleted_read:?}"
        ))
        .into());
    }

    let deleted_list = deletion_provider
        .list_resources(
            read_context(tenant_id, "deletion-list"),
            ListTranslationResourcesRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
                cursor: None,
                limit: 10,
            },
        )
        .await?;
    if !deleted_list.resources.is_empty() {
        return Err(test_error(format!(
            "hard-deleted standalone entry remained in Translation inventory: {deleted_list:?}"
        ))
        .into());
    }

    let deleted_progress = deletion_provider
        .read_progress(
            read_context(tenant_id, "deletion-progress"),
            TranslationTargetProgressRequest {
                source_locale: TenantLocale::new("en")?,
                target_locale: TenantLocale::new("fr")?,
            },
        )
        .await?;
    if deleted_progress.resources != 0
        || deleted_progress.complete_resources != 0
        || deleted_progress.required_units != 0
        || deleted_progress.exact_required_units != 0
        || deleted_progress.optional_units != 0
        || deleted_progress.exact_optional_units != 0
        || deleted_progress.owner_change_cursor.as_ref() != Some(&deletion_cursor)
    {
        return Err(test_error(format!(
            "hard-deleted Flex standalone resource remained in aggregate progress: {deleted_progress:?}"
        ))
        .into());
    }

    let replay_context = read_context(tenant_id, "cursor-replay");
    assert_change_cursor_replay(deletion_provider.as_ref(), replay_context).await?;
    verify_progress_uses_one_snapshot(&seed_connection).await?;

    drop(deletion_provider);
    Ok(())
}

async fn verify_progress_uses_one_snapshot(database: &DatabaseConnection) -> TestResult<()> {
    let tenant_id = Uuid::new_v4();
    seed_tenant(database, tenant_id).await?;
    let ctx = support::outbox_test_context(database.clone(), RustokSettings::default());
    let events = rustok_server::services::event_bus::transactional_event_bus_from_context(&ctx);
    let standalone = FlexStandaloneSeaOrmService::new(database.clone(), Arc::new(events.clone()));
    let schema = standalone
        .create_schema(
            tenant_id,
            &rustok_api::RuntimeLocale::new("en").unwrap(),
            None,
            CreateFlexSchemaCommand {
                slug: "progress_snapshot".into(),
                name: "Progress snapshot".into(),
                description: None,
                fields_config: vec![localized_definition(true)],
                settings: None,
                is_active: Some(true),
            },
        )
        .await?;
    let mut last_entry = Uuid::nil();
    for _ in 0..201 {
        let entry = standalone
            .create_entry(
                tenant_id,
                &rustok_api::RuntimeLocale::new("en").unwrap(),
                None,
                CreateFlexEntryCommand {
                    schema_id: schema.id,
                    entity_type: None,
                    entity_id: None,
                    data: json!({"tagline": "Source"}),
                    status: Some("published".into()),
                },
            )
            .await?;
        last_entry = last_entry.max(entry.id);
    }

    let writer = database.begin().await?;
    // The progress reader queries the entry inventory before the localized
    // values. Hold its first page there while changing the second page.
    writer
        .execute_unprepared("LOCK TABLE flex_entry_localized_values IN ACCESS EXCLUSIVE MODE")
        .await?;
    let owner = ServerFlexStandaloneTranslationOwner::new(database.clone(), events);
    let mut readers = tokio::task::JoinSet::new();
    readers.spawn(async move { owner.read_exact_progress(tenant_id, "en", "fr").await });
    let wait_query = Statement::from_string(
        DbBackend::Postgres,
        "SELECT EXISTS (
            SELECT 1 FROM pg_locks
            WHERE relation = 'flex_entry_localized_values'::regclass
              AND mode = 'AccessShareLock' AND NOT granted
        ) AS waiting",
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let waiting = writer
                .query_one_raw(wait_query.clone())
                .await?
                .ok_or_else(|| sea_orm::DbErr::Custom("lock probe returned no row".into()))?;
            if waiting.try_get::<bool>("", "waiting")? {
                return Ok::<(), sea_orm::DbErr>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;

    writer
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO flex_entry_localized_values (tenant_id, entry_id, locale, data)
             VALUES ($1, $2, 'fr', $3)",
            [
                tenant_id.into(),
                last_entry.into(),
                json!({"tagline": "Cible"}).into(),
            ],
        ))
        .await?;
    writer.commit().await?;
    let result = tokio::time::timeout(Duration::from_secs(20), readers.join_next())
        .await?
        .ok_or_else(|| test_error("overlapping Flex progress reader did not run"))?;
    let overlapping = result??;
    let owner = ServerFlexStandaloneTranslationOwner::new(
        database.clone(),
        rustok_server::services::event_bus::transactional_event_bus_from_context(&ctx),
    );
    let settled = owner.read_exact_progress(tenant_id, "en", "fr").await?;
    if overlapping.resources != 201
        || overlapping.exact_required_units != 0
        || settled.resources != 201
        || settled.exact_required_units != 1
    {
        return Err(test_error(format!(
            "Flex progress mixed inventory pages from different snapshots: overlapping={overlapping:?}, settled={settled:?}"
        )).into());
    }
    Ok(())
}

fn registered_provider(
    db: DatabaseConnection,
    auth_config: AuthConfig,
) -> TestResult<Arc<dyn TranslationTargetProvider>> {
    let registry = ModuleRegistry::new().register(FlexModule);
    let settings = RustokSettings::default();
    let runtime_ctx = support::outbox_test_context(db, settings.clone());
    let extensions = build_shared_runtime_extensions_with_host_providers(
        &registry,
        &settings,
        runtime_ctx,
        auth_config,
    )?;
    let targets = translation_target_registry(&extensions)
        .ok_or_else(|| test_error("host composition did not publish TranslationTargetRegistry"))?;
    let owner_slug = OwnerSlug::new(OWNER_SLUG)?;
    let resource_kind = ResourceKind::new(RESOURCE_KIND)?;
    targets.get(&owner_slug, &resource_kind).ok_or_else(|| {
        test_error("host composition did not register flex/standalone_localized_value").into()
    })
}

async fn seed_tenant(database: &DatabaseConnection, tenant_id: Uuid) -> TestResult<()> {
    database
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO tenants (id, name, slug) VALUES ($1, $2, $3)",
            vec![
                tenant_id.into(),
                "Flex standalone translation evidence".into(),
                format!("flex-standalone-translation-{}", tenant_id.simple()).into(),
            ],
        ))
        .await?;
    database.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision)
         SELECT $1, id, default_locale, default_locale, default_locale, true, true, 0 FROM tenants WHERE id = $2",
        [Uuid::new_v4().into(), tenant_id.into()],
    )).await?;
    Ok(())
}

fn localized_definition(required: bool) -> FieldDefinition {
    FieldDefinition {
        field_key: "tagline".to_string(),
        field_type: FieldType::Text,
        label: HashMap::from([("en".to_string(), "Tagline".to_string())]),
        description: None,
        is_localized: true,
        is_required: required,
        default_value: None,
        validation: None,
        position: 0,
        is_active: true,
    }
}

fn patch_from_snapshot(
    snapshot: &rustok_translation_targets::TranslationResourceSnapshot,
    value: &str,
    suffix: &str,
) -> TranslationPatchRequest {
    TranslationPatchRequest {
        identity: snapshot.summary.identity.clone(),
        source_locale: snapshot.source_locale.clone(),
        target_locale: snapshot.target_locale.clone(),
        expected_resource_revision: snapshot.summary.resource_revision.clone(),
        expected_source_revision: snapshot.source_revision.clone(),
        expected_target_revision: snapshot.target_revision.clone(),
        fields: snapshot
            .fields
            .iter()
            .map(|field| TranslationFieldPatch {
                key: field.descriptor.key.clone(),
                value: value.to_string(),
                expected_source_hash: field.source_hash.clone(),
            })
            .collect(),
        proposal_id: format!("flex-standalone-postgres-proposal-{suffix}"),
        approval_receipt_id: format!("flex-standalone-postgres-approval-{suffix}"),
    }
}

fn read_context(tenant_id: Uuid, suffix: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::system(),
        "en",
        format!("flex-standalone-postgres-{suffix}"),
    )
    .with_deadline(Duration::from_secs(30))
}

fn apply_context(tenant_id: Uuid, suffix: &str, idempotency_key: &str) -> PortContext {
    read_context(tenant_id, suffix).with_idempotency_key(idempotency_key)
}

fn test_error(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}

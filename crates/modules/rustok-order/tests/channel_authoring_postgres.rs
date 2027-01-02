use std::{sync::Arc, time::Duration};

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext, RuntimeLocale};
use rustok_channel::locale_policy::{
    in_process_channel_locale_policy_port, in_process_channel_locale_policy_transaction_port,
};
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_KEY, CHANNEL_LOCALE_POLICY_WRITE_CLAIM, ChannelLocaleConfiguration,
    ChannelLocalePolicy, ReplaceChannelLocalePolicy,
};
use rustok_core::events::TransactionalEventBus;
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_order::{
    OrderLineFulfillmentRequirement, OrderService, OrderServiceRuntime,
    dto::{CreateOrderInput, CreateOrderLineItemInput},
    entities::{order, order_line_item, order_line_item_translation},
    error::OrderError,
};
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration};
use rustok_test_utils::{
    db::unique_postgres_database_name,
    postgres_fixture::{PostgresDatabase, with_postgres_database},
};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DbBackend, DbErr, EntityTrait, PaginatorTrait, Statement,
    TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use serde_json::json;
use uuid::Uuid;

mod support;

const BARRIER_KEY: i64 = 483_722_017;

fn order_input(locale: &str, title: &str) -> CreateOrderInput {
    CreateOrderInput {
        customer_id: None,
        currency_code: "USD".into(),
        shipping_total: Decimal::ZERO,
        line_items: vec![CreateOrderLineItemInput {
            product_id: None,
            variant_id: None,
            fulfillment_requirement: OrderLineFulfillmentRequirement::Digital,
            shipping_profile_slug: None,
            seller_id: None,
            sku: None,
            title: title.into(),
            quantity: 1,
            unit_price: Decimal::new(1999, 2),
            metadata: json!({}),
        }],
        adjustments: vec![],
        tax_lines: vec![],
        metadata: json!({"locale": locale}),
    }
}

fn service(db: DatabaseConnection) -> OrderService {
    OrderServiceRuntime::new(
        None,
        Some(in_process_channel_locale_policy_transaction_port()),
    )
    .service(
        db.clone(),
        TransactionalEventBus::new_strict(Arc::new(OutboxTransport::new(db))),
    )
}

async fn install_schema(db: &DatabaseConnection) {
    rustok_test_host::create_project_schema(db).await.unwrap();
    let manager = SchemaManager::new(db);
    // The actual Order migrations and minimal Channel row migrations; the
    // fixture does not claim the complete deployed Channel cutover.
    for migration in rustok_order::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .unwrap_or_else(|err| panic!("Order migration {}: {err}", migration.name()));
    }
    support::ensure_order_schema(db).await;
    for name in [
        "m20260325_000001_create_channels",
        "m20260327_000006_add_channels_is_default",
    ] {
        let migration = rustok_channel::migrations::migrations()
            .into_iter()
            .find(|migration| migration.name() == name)
            .unwrap();
        migration.up(&manager).await.unwrap();
    }
    SysEventsMigration.up(&manager).await.unwrap();
}

async fn channel(
    db: &DatabaseConnection,
    tenant: Uuid,
    slug: &str,
    policy: ChannelLocalePolicy,
) -> Uuid {
    let id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO channels (id,tenant_id,slug,name,is_active,is_default,settings)
         VALUES ($1,$2,$3,$3,true,false,$4)",
        [
            id.into(),
            tenant.into(),
            slug.into(),
            json!({(CHANNEL_LOCALE_POLICY_KEY): ChannelLocaleConfiguration { revision: 1, policy }}).into(),
        ],
    ))
    .await
    .unwrap();
    id
}

async fn replace_policy(
    db: DatabaseConnection,
    tenant: Uuid,
    channel: Uuid,
    revision: i64,
    locale: &'static str,
) -> Result<rustok_channel_ports::ChannelLocaleProjection, rustok_api::PortError> {
    in_process_channel_locale_policy_port(db, None)
        .replace_publication_locale_policy(
            PortContext::new(
                tenant.to_string(),
                PortActor::user(Uuid::new_v4().to_string()),
                "en",
                "order-channel-authoring",
            )
            .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
            .with_deadline(Duration::from_secs(15)),
            channel,
            ReplaceChannelLocalePolicy {
                expected_revision: revision,
                policy: ChannelLocalePolicy::single(RuntimeLocale::new(locale).unwrap()),
            },
        )
        .await
}

// The observed PostgreSQL lock witness is independent of the service and
// policy port; a delay alone is not evidence of transactional admission.
async fn blocked_by(db: &DatabaseConnection, blocker: i32) -> Option<i32> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT pid FROM pg_stat_activity
                     WHERE datname = current_database() AND $1 = ANY(pg_blocking_pids(pid))
                     ORDER BY pid LIMIT 1",
                    [blocker.into()],
                ))
                .await
                .unwrap();
            if let Some(row) = row {
                return row.try_get("", "pid").unwrap();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .ok()
}

async fn counts(db: &DatabaseConnection) -> (u64, u64, u64, u64) {
    (
        order::Entity::find().count(db).await.unwrap(),
        order_line_item::Entity::find().count(db).await.unwrap(),
        order_line_item_translation::Entity::find()
            .count(db)
            .await
            .unwrap(),
        SysEvents::find().count(db).await.unwrap(),
    )
}

#[tokio::test]
#[ignore = "requires explicitly disposable PostgreSQL with CREATE DATABASE via RUSTOK_ORDER_TEST_POSTGRES_URL"]
async fn postgres_order_channel_authoring_pins_policy_until_commit_and_rolls_back() {
    let url = std::env::var("RUSTOK_ORDER_TEST_POSTGRES_URL").unwrap();
    let name = unique_postgres_database_name("order_channel_authoring");
    with_postgres_database(&url, &name, |fixture| async move {
        contract(fixture).await;
        Ok::<_, DbErr>(())
    })
    .await
    .unwrap();
}

async fn contract(fixture: PostgresDatabase) {
    let db = fixture.connection();
    install_schema(&db).await;
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    support::seed_project(&db, tenant).await;
    let sr = RuntimeLocale::new("sr-Latn-RS").unwrap();
    let en = RuntimeLocale::new("en").unwrap();
    let primary = channel(
        &db,
        tenant,
        "primary",
        ChannelLocalePolicy {
            default_locale: sr.clone(),
            locales: vec![sr.clone(), en],
            fallbacks: Default::default(),
        },
    )
    .await;
    let alternate = channel(&db, tenant, "alternate", ChannelLocalePolicy::single(sr)).await;

    // Pause the real Order write *after* it has inserted its order and line,
    // at the localized row insertion. Test-only advisory lock, no fake port.
    db.execute_unprepared(&format!(
        "CREATE FUNCTION fixture_order_authoring_barrier() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.title = 'Held order' THEN PERFORM pg_advisory_xact_lock({BARRIER_KEY}); END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER fixture_order_authoring_barrier
         BEFORE INSERT ON order_line_item_translations FOR EACH ROW
         EXECUTE FUNCTION fixture_order_authoring_barrier();"
    ))
    .await
    .unwrap();

    let holder = fixture.connect_single_session().await.unwrap();
    let tx = holder.begin().await.unwrap();
    let holder_pid: i32 = tx
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap();
    tx.execute_unprepared(&format!("SELECT pg_advisory_xact_lock({BARRIER_KEY})"))
        .await
        .unwrap();

    let order_db = fixture.connect_single_session().await.unwrap();
    let order_worker = tokio::spawn(async move {
        service(order_db)
            .create_order_with_channel(
                tenant,
                actor,
                order_input("sr-Latn-RS", "Held order"),
                Some(primary),
                Some("primary".into()),
            )
            .await
    });
    let order_pid = blocked_by(&db, holder_pid).await;
    // Release the blocking fixture before unwinding on an unexpected error.
    let Some(order_pid) = order_pid else {
        tx.rollback().await.unwrap();
        let result = order_worker.await.unwrap();
        panic!("Order never reached localized-row transaction barrier: {result:?}");
    };
    assert_eq!(
        counts(&db).await,
        (0, 0, 0, 0),
        "no uncommitted owner effects"
    );

    // Different Channel, same active project: its real policy CAS is not
    // blocked by the localized Order transaction.
    let other = replace_policy(db.clone(), tenant, alternate, 1, "fr")
        .await
        .unwrap();
    assert_eq!(other.configuration.revision, 2);
    assert_eq!(other.configuration.policy.default_locale.as_str(), "fr");

    let writer_db = fixture.connect_single_session().await.unwrap();
    let policy_worker = tokio::spawn(replace_policy(writer_db, tenant, primary, 1, "en"));
    let policy_blocked = blocked_by(&db, order_pid).await;
    tx.commit().await.unwrap();
    let held = order_worker.await.unwrap().unwrap();
    let changed = policy_worker.await.unwrap().unwrap();
    assert!(
        policy_blocked.is_some(),
        "actual Channel locale CAS must wait for the Order authoring transaction"
    );
    assert_eq!(held.metadata["locale"], "sr-Latn-RS");
    assert_eq!(changed.configuration.revision, 2);
    assert_eq!(changed.configuration.policy.default_locale.as_str(), "en");
    assert_eq!(counts(&db).await, (1, 1, 1, 1));
    let historical = service(db.clone())
        .get_order(tenant, held.id)
        .await
        .unwrap();
    assert_eq!(historical.metadata["locale"], "sr-Latn-RS");
    assert_eq!(historical.line_items[0].title, "Held order");
    let translations = order_line_item_translation::Entity::find()
        .all(&db)
        .await
        .unwrap();
    assert_eq!(translations[0].locale, "sr-Latn-RS");
    let event = SysEvents::find().one(&db).await.unwrap().unwrap();
    let envelope: EventEnvelope = serde_json::from_value(event.payload).unwrap();
    assert_eq!(envelope.tenant_id, tenant);
    assert_eq!(envelope.actor_id, Some(actor));
    assert!(
        matches!(envelope.event, DomainEvent::OrderPlaced { order_id, .. } if order_id == held.id)
    );

    let selected = service(db.clone());
    for (locale, slug) in [
        ("sr-Latn-RS", "primary"),
        ("und", "primary"),
        ("en", "alternate"),
    ] {
        let err = selected
            .create_order_with_channel(
                tenant,
                actor,
                order_input(locale, "Denied order"),
                Some(primary),
                Some(slug.into()),
            )
            .await
            .unwrap_err();
        match (locale, slug, err) {
            ("sr-Latn-RS", "primary", OrderError::Validation(message)) => {
                assert_eq!(message, "Locale is not enabled for this Channel");
            }
            ("und", "primary", OrderError::Validation(_)) => {}
            // A supposedly trusted scope with a mismatched exact slug is
            // an invariant violation, not a user locale syntax error.
            ("en", "alternate", OrderError::Database(DbErr::Custom(code))) => {
                assert_eq!(code, "channel.locale_scope_mismatch");
            }
            (_, _, error) => panic!("unexpected authoring refusal: {error}"),
        }
        assert_eq!(counts(&db).await, (1, 1, 1, 1));
    }

    // A late real transactional Outbox failure must roll back the previously
    // inserted Order and localized line and must release the Channel fence.
    db.execute_unprepared(
        "CREATE FUNCTION fixture_refuse_order_event() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
           IF NEW.event_type = 'order.placed' THEN RAISE EXCEPTION 'fixture order outbox refusal'; END IF;
           RETURN NEW;
         END $$;
         CREATE TRIGGER fixture_refuse_order_event BEFORE INSERT ON sys_events
         FOR EACH ROW EXECUTE FUNCTION fixture_refuse_order_event();"
    ).await.unwrap();
    let err = selected
        .create_order_with_channel(
            tenant,
            actor,
            order_input("en", "Rolled back order"),
            Some(primary),
            Some("primary".into()),
        )
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("fixture order outbox refusal"),
        "{err}"
    );
    assert_eq!(counts(&db).await, (1, 1, 1, 1));
    db.execute_unprepared("DROP TRIGGER fixture_refuse_order_event ON sys_events")
        .await
        .unwrap();
    // The actual Channel writer can now take the previously held fence.
    let restored = replace_policy(db.clone(), tenant, primary, 2, "sr-Latn-RS")
        .await
        .unwrap();
    assert_eq!(restored.configuration.revision, 3);

    let next = selected
        .create_order_with_channel(
            tenant,
            actor,
            order_input("fr", "Alternate order"),
            Some(alternate),
            Some("alternate".into()),
        )
        .await
        .unwrap();
    assert_eq!(next.metadata["locale"], "fr");
    assert_eq!(counts(&db).await, (2, 2, 2, 2));

    // The historical Order remains exact, independent of the later policies.
    let current = selected.get_order(tenant, held.id).await.unwrap();
    assert_eq!(current.metadata["locale"], "sr-Latn-RS");
    assert_eq!(current.line_items[0].title, "Held order");
}

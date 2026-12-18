use std::time::Duration;

use rust_decimal::Decimal;
use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_payment::{
    CheckoutPaymentCompensationRequest, PaymentProviderOperationJournal, PaymentService,
    dto::CreatePaymentCollectionInput, in_process_checkout_payment_compensation_port, migrations,
};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend};
use sea_orm_migration::SchemaManager;
use serde_json::json;
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires disposable PostgreSQL via RUSTOK_PAYMENT_TEST_POSTGRES_URL"]
async fn postgres_compensation_requires_one_exact_collection_without_a_journal_pointer() {
    let url = std::env::var("RUSTOK_PAYMENT_TEST_POSTGRES_URL").expect("PostgreSQL test URL");
    let admin = Database::connect(url.clone()).await.unwrap();
    assert_eq!(admin.get_database_backend(), DbBackend::Postgres);
    let schema = format!("payment_compensation_{}", Uuid::new_v4().simple());
    admin
        .execute_unprepared(&format!("CREATE SCHEMA {schema}"))
        .await
        .unwrap();

    // Keep schema cleanup outside the spawned test body so an assertion failure
    // does not leave test objects behind in the disposable database.
    let mut options = ConnectOptions::new(url);
    options.max_connections(2).set_schema_search_path(&schema);
    let result = tokio::spawn(async move {
        let db = Database::connect(options).await.unwrap();
        let manager = SchemaManager::new(&db);
        for migration in migrations::migrations() {
            migration
                .up(&manager)
                .await
                .unwrap_or_else(|error| panic!("{}: {error}", migration.name()));
        }
        assert_compensation_discovery(&db).await;
    })
    .await;
    admin
        .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
        .await
        .unwrap();
    result.unwrap();
}

async fn assert_compensation_discovery(db: &DatabaseConnection) {
    let tenant = Uuid::new_v4();
    let checkout = Uuid::new_v4();
    let cart = Uuid::new_v4();
    let payment = PaymentService::new(db.clone());
    let port = in_process_checkout_payment_compensation_port(db.clone());
    let create = |tenant_id, cart_id, operation_id| {
        payment.create_collection(
            tenant_id,
            CreatePaymentCollectionInput {
                cart_id: Some(cart_id),
                order_id: None,
                customer_id: None,
                currency_code: "USD".into(),
                amount: Decimal::ONE,
                metadata: json!({"checkout": {"operation_id": operation_id}}),
            },
        )
    };
    let context = |checkout: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::service("payment-compensation-postgres-test"),
            "en",
            "postgres-checkout-compensation",
        )
        .with_causation_id(checkout.to_string())
        .with_idempotency_key(format!("checkout:{checkout}:compensate:payment"))
        .with_deadline(Duration::from_secs(5))
    };
    let request = CheckoutPaymentCompensationRequest {
        cart_id: cart,
        checkout_operation_id: checkout,
        collection_id: None,
        reason: Some("checkout_compensation".into()),
        metadata: json!({}),
    };
    assert_eq!(
        port.compensate_checkout_payment(context(checkout), request.clone())
            .await
            .unwrap(),
        None
    );

    let original = create(tenant, cart, checkout).await.unwrap();
    let foreign = Uuid::new_v4();
    let other_tenant = create(foreign, cart, checkout).await.unwrap();
    let other_cart = create(tenant, Uuid::new_v4(), checkout).await.unwrap();
    let cancelled = port
        .compensate_checkout_payment(context(checkout), request.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled.collection_id, original.id);
    assert_eq!(cancelled.status, "cancelled");

    let different_checkout = Uuid::new_v4();
    let unrelated = create(tenant, cart, different_checkout).await.unwrap();
    assert_eq!(
        port.compensate_checkout_payment(context(checkout), request.clone())
            .await
            .unwrap(),
        Some(cancelled.clone())
    );
    port.compensate_checkout_payment(
        context(different_checkout),
        CheckoutPaymentCompensationRequest {
            checkout_operation_id: different_checkout,
            collection_id: Some(unrelated.id),
            ..request.clone()
        },
    )
    .await
    .unwrap();
    let duplicate = create(tenant, cart, checkout).await.unwrap();

    let error = port
        .compensate_checkout_payment(context(checkout), request.clone())
        .await
        .unwrap_err();
    assert_eq!(error.kind, PortErrorKind::Conflict);
    assert_eq!(
        error.code,
        "payment.checkout_compensation_manual_reconciliation"
    );
    assert!(!error.retryable);
    assert_eq!(
        port.compensate_checkout_payment(
            context(checkout),
            CheckoutPaymentCompensationRequest {
                collection_id: Some(original.id),
                ..request
            },
        )
        .await
        .unwrap(),
        Some(cancelled)
    );

    for before in [duplicate, other_tenant, other_cart] {
        let after = payment
            .get_collection(before.tenant_id, before.id)
            .await
            .unwrap();
        assert_eq!(after.status, "pending");
        assert_eq!(after.updated_at, before.updated_at);
        assert_eq!(after.metadata, before.metadata);
        assert!(
            PaymentProviderOperationJournal::new(db.clone())
                .list_by_collection(before.tenant_id, before.id)
                .await
                .unwrap()
                .is_empty()
        );
    }
}

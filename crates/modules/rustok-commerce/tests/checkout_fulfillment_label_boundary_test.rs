mod support;

#[test]
fn checkout_does_not_execute_fulfillment_labels_before_payment() {
    let checkout = include_str!("../src/services/checkout.rs");

    assert!(
        !checkout.contains(".execute_create_label("),
        "checkout must persist fulfillments without invoking carrier label side effects"
    );
    assert!(
        !checkout.contains("fulfillment_provider_registry: FulfillmentProviderRegistry"),
        "checkout must not retain a fulfillment provider registry"
    );
}

#[test]
fn paid_order_recovery_owns_fulfillment_label_execution() {
    let handler = include_str!("../src/services/paid_order_create_label.rs");
    let recovery = include_str!("../src/services/fulfillment_create_label_recovery.rs");
    let sweep = include_str!("../src/services/paid_order_create_label_sweep.rs");

    assert!(handler.contains("DomainEvent::OrderStatusChanged"));
    assert!(handler.contains("new_status == \"paid\""));
    let owner = include_str!("../../rustok-fulfillment/src/admin_create_command.rs");
    let adapter = include_str!("../../rustok-fulfillment/src/paid_label_recovery.rs");
    assert!(recovery.contains(".retry_pending_label("));
    assert!(adapter.contains(".retry_create_label("));
    for source in [handler, recovery, sweep] {
        assert!(!source.contains("FulfillmentProviderOperationJournal"));
        assert!(!source.contains("fulfillment_provider_registry:"));
    }
    assert!(!recovery.contains(".execute_create_label("));
    assert!(owner.contains(".claim_execution("));
    assert!(owner.contains(".mark_provider_succeeded("));
    assert!(owner.contains(".commit_create_label_provider_result("));
    assert!(sweep.contains("PaidOrderCreateLabelSweepService"));
    assert!(!handler.contains("entities::"));
    assert!(!recovery.contains("entities::"));
    assert!(!sweep.contains("entities::"));
}

#[tokio::test]
async fn paid_order_sweep_does_not_starve_earlier_ready_ops_before_later_orphans() {
    use chrono::Duration;
    use rust_decimal::Decimal;
    use rustok_commerce::services::{
        PaidOrderCreateLabelSweepReport, PaidOrderCreateLabelSweepService,
    };
    use rustok_fulfillment::PROVIDER_OPERATION_PENDING;
    use rustok_fulfillment::entities::{fulfillment, provider_operation};
    use rustok_fulfillment::providers::{
        FulfillmentProviderOperationRequest, FulfillmentProviderRegistry,
    };
    use rustok_order::entities::order;
    use sea_orm::{ActiveModelTrait, Database, Set};
    use uuid::Uuid;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    support::ensure_commerce_schema(&db).await;

    let tenant_id = Uuid::new_v4();
    let order_id = Uuid::new_v4();
    let fulfillment_id = Uuid::new_v4();
    let t0 = chrono::Utc::now().fixed_offset();
    let t1 = t0 + Duration::seconds(10);
    let t2 = t0 + Duration::seconds(20);

    order::ActiveModel {
        id: Set(order_id),
        tenant_id: Set(tenant_id),
        channel_id: Set(None),
        channel_slug: Set(None),
        customer_id: Set(None),
        status: Set("paid".to_string()),
        currency_code: Set("USD".to_string()),
        shipping_total: Set(Decimal::ZERO),
        total_amount: Set(Decimal::new(1000, 2)),
        tax_total: Set(Decimal::ZERO),
        tax_included: Set(false),
        metadata: Set(serde_json::json!({})),
        payment_id: Set(None),
        payment_method: Set(None),
        tracking_number: Set(None),
        carrier: Set(None),
        cancellation_reason: Set(None),
        delivered_signature: Set(None),
        created_at: Set(t0),
        updated_at: Set(t0),
        confirmed_at: Set(Some(t0)),
        paid_at: Set(Some(t0)),
        shipped_at: Set(None),
        delivered_at: Set(None),
        cancelled_at: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();

    fulfillment::ActiveModel {
        id: Set(fulfillment_id),
        tenant_id: Set(tenant_id),
        order_id: Set(order_id),
        shipping_option_id: Set(None),
        customer_id: Set(None),
        checkout_operation_id: Set(None),
        checkout_fulfillment_index: Set(None),
        checkout_plan_hash: Set(None),
        status: Set("pending".to_string()),
        carrier: Set(None),
        tracking_number: Set(None),
        delivered_note: Set(None),
        cancellation_reason: Set(None),
        metadata: Set(serde_json::json!({})),
        created_at: Set(t0),
        updated_at: Set(t0),
        shipped_at: Set(None),
        delivered_at: Set(None),
        cancelled_at: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();

    let req = FulfillmentProviderOperationRequest {
        tenant_id,
        fulfillment_id,
        idempotency_key: Some("ready-k1".to_string()),
        metadata: serde_json::json!({}),
    };
    let ready_operation_id = Uuid::new_v4();
    provider_operation::ActiveModel {
        id: Set(ready_operation_id),
        tenant_id: Set(tenant_id),
        fulfillment_id: Set(fulfillment_id),
        operation: Set("create_label".to_string()),
        provider_id: Set("manual".to_string()),
        idempotency_key: Set("ready-k1".to_string()),
        status: Set(PROVIDER_OPERATION_PENDING.to_string()),
        request_payload: Set(serde_json::to_value(&req).unwrap()),
        provider_reference: Set(None),
        provider_result: Set(None),
        error_message: Set(None),
        created_at: Set(t0),
        updated_at: Set(t0),
        provider_completed_at: Set(None),
        committed_at: Set(None),
    }
    .insert(&db)
    .await
    .unwrap();

    for (key, ts) in [("orphan-k1", t1), ("orphan-k2", t2)] {
        provider_operation::ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            fulfillment_id: Set(Uuid::new_v4()),
            operation: Set("create_label".to_string()),
            provider_id: Set("manual".to_string()),
            idempotency_key: Set(key.to_string()),
            status: Set(PROVIDER_OPERATION_PENDING.to_string()),
            request_payload: Set(serde_json::json!({})),
            provider_reference: Set(None),
            provider_result: Set(None),
            error_message: Set(None),
            created_at: Set(ts),
            updated_at: Set(ts),
            provider_completed_at: Set(None),
            committed_at: Set(None),
        }
        .insert(&db)
        .await
        .unwrap();
    }

    let port = rustok_fulfillment::in_process_paid_order_label_recovery_port(
        db.clone(),
        FulfillmentProviderRegistry::with_manual_provider(),
    );
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::service(rustok_fulfillment_ports::PAID_LABEL_RECOVERY_ACTOR),
        "und",
        "label-test",
    )
    .with_deadline(std::time::Duration::from_secs(30));
    let mut wrong_actor = context.clone();
    wrong_actor.actor = rustok_api::PortActor::user(Uuid::new_v4().to_string());
    assert!(
        port.list_pending_for_order(wrong_actor, order_id)
            .await
            .is_err()
    );
    let rows = port
        .list_pending_for_order(context.clone(), order_id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    let mut changed = rows[0].clone();
    changed.order_id = Uuid::new_v4();
    assert!(
        port.retry_pending_label(context.clone(), changed)
            .await
            .is_err()
    );
    let mut changed = rows[0].clone();
    changed.provider_id = "substituted-carrier".into();
    assert!(
        port.retry_pending_label(context.clone(), changed)
            .await
            .is_err()
    );
    let retained = rustok_fulfillment::FulfillmentProviderOperationJournal::new(db.clone())
        .get_snapshot(tenant_id, ready_operation_id)
        .await
        .unwrap();
    assert_eq!(retained.status, PROVIDER_OPERATION_PENDING);
    assert_eq!(retained.idempotency_key, "ready-k1");
    use rustok_order_ports::{
        PaidOrderAdmissionReadPort, PaidOrderAdmissionSnapshot, ReadPaidOrderAdmissionRequest,
    };
    let admission = rustok_order::in_process_paid_order_admission_read_port(db.clone());
    let read_context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::service(rustok_order_ports::PAID_ORDER_ADMISSION_ACTOR),
        "und",
        "paid-order-admission-test",
    )
    .with_deadline(std::time::Duration::from_secs(3));
    let absent = Uuid::new_v4();
    let admission_request = ReadPaidOrderAdmissionRequest {
        order_ids: vec![order_id, absent],
    };
    let proof = admission
        .read_paid_order_admission(read_context.clone(), admission_request.clone())
        .await
        .unwrap();
    assert_eq!(proof.paid_order_ids, vec![order_id]);
    let mut wrong_actor = read_context.clone();
    wrong_actor.actor = rustok_api::PortActor::user(Uuid::new_v4().to_string());
    assert_eq!(
        admission
            .read_paid_order_admission(wrong_actor, admission_request.clone())
            .await
            .unwrap_err()
            .kind,
        rustok_api::PortErrorKind::Forbidden
    );
    let mut foreign = read_context;
    foreign.tenant_id = Uuid::new_v4().to_string();
    assert!(
        admission
            .read_paid_order_admission(foreign, admission_request)
            .await
            .unwrap()
            .paid_order_ids
            .is_empty()
    );

    struct SubstitutedAdmission;
    #[async_trait::async_trait]
    impl PaidOrderAdmissionReadPort for SubstitutedAdmission {
        async fn read_paid_order_admission(
            &self,
            context: rustok_api::PortContext,
            _: ReadPaidOrderAdmissionRequest,
        ) -> Result<PaidOrderAdmissionSnapshot, rustok_api::PortError> {
            Ok(PaidOrderAdmissionSnapshot {
                tenant_id: Uuid::parse_str(&context.tenant_id).unwrap(),
                paid_order_ids: vec![Uuid::new_v4()],
            })
        }
    }
    let rejected = PaidOrderCreateLabelSweepService::new(
        std::sync::Arc::new(SubstitutedAdmission),
        port.clone(),
    );
    assert_eq!(
        rejected.process_pending_once(1).await.unwrap_err().code,
        "order.paid_label_admission_response_invalid"
    );
    let still_pending = rustok_fulfillment::FulfillmentProviderOperationJournal::new(db.clone())
        .get_snapshot(tenant_id, ready_operation_id)
        .await
        .unwrap();
    assert_eq!(still_pending.status, PROVIDER_OPERATION_PENDING);

    let sweep = PaidOrderCreateLabelSweepService::new(admission.clone(), port);

    let first_report = sweep.process_pending_once(1).await.unwrap();
    assert_eq!(
        first_report,
        PaidOrderCreateLabelSweepReport {
            examined: 1,
            dispatched: 1,
            skipped_unpaid: 0,
            failed: 0,
        }
    );

    let saved = rustok_fulfillment::FulfillmentProviderOperationJournal::new(db.clone())
        .get_snapshot(tenant_id, ready_operation_id)
        .await
        .unwrap();
    assert_eq!(saved.idempotency_key, "ready-k1");
    assert_eq!(
        saved.status,
        rustok_fulfillment::PROVIDER_OPERATION_COMMITTED
    );
    assert!(saved.provider_result.is_some());

    let second_report = sweep.process_pending_once(1).await.unwrap();
    assert_eq!(
        second_report,
        PaidOrderCreateLabelSweepReport {
            examined: 1,
            dispatched: 0,
            skipped_unpaid: 0,
            failed: 1,
        }
    );
    use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
    order::Entity::update_many()
        .col_expr(
            order::Column::Status,
            sea_orm::sea_query::Expr::value("shipped"),
        )
        .filter(order::Column::Id.eq(order_id))
        .exec(&db)
        .await
        .unwrap();
    let after_shipment = admission
        .read_paid_order_admission(
            rustok_api::PortContext::new(
                tenant_id.to_string(),
                rustok_api::PortActor::service(rustok_order_ports::PAID_ORDER_ADMISSION_ACTOR),
                "und",
                "paid-after-shipment",
            )
            .with_deadline(std::time::Duration::from_secs(3)),
            ReadPaidOrderAdmissionRequest {
                order_ids: vec![order_id],
            },
        )
        .await
        .unwrap();
    assert!(
        after_shipment.paid_order_ids.is_empty(),
        "only current paid status admits label recovery"
    );
}

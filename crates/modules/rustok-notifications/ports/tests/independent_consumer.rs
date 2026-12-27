use rustok_notifications_ports::*;
use serde_json::json;
use uuid::Uuid;

#[test]
fn exact_source_identity_round_trips_and_rejects_invalid_wire_revision() {
    let tenant = Uuid::from_u128(1);
    let event = NotificationSourceEventRef::new(
        tenant,
        Uuid::from_u128(2),
        NotificationSourceSlug::new("partner_reports").unwrap(),
        NotificationTypeKey::new("partner_reports.report.ready").unwrap(),
        42,
    )
    .unwrap();
    let mut wire = serde_json::to_value(&event).unwrap();
    assert_eq!(
        serde_json::from_value::<NotificationSourceEventRef>(wire.clone()).unwrap(),
        event
    );
    for revision in [0, i64::MAX as u64 + 1] {
        wire["source_revision"] = json!(revision);
        assert!(serde_json::from_value::<NotificationSourceEventRef>(wire.clone()).is_err());
    }
    wire["source_revision"] = json!(42);
    wire["tenant_id"] = json!(Uuid::nil());
    assert!(serde_json::from_value::<NotificationSourceEventRef>(wire).is_err());
}

#[test]
fn exact_audience_page_rejects_duplicates_and_overflow_during_decode() {
    let recipient = NotificationAudienceCandidate::new(Uuid::from_u128(1)).unwrap();
    let page = NotificationAudiencePage::try_new(vec![recipient.clone()], None).unwrap();
    let wire = serde_json::to_value(&page).unwrap();
    assert_eq!(
        serde_json::from_value::<NotificationAudiencePage>(wire).unwrap(),
        page
    );
    assert!(NotificationAudiencePage::try_new(vec![recipient.clone(), recipient], None).is_err());
    let recipients: Vec<_> = (1..=MAX_NOTIFICATION_AUDIENCE_PAGE_SIZE + 1)
        .map(|n| json!({"recipient_id": Uuid::from_u128(n as u128)}))
        .collect();
    assert!(
        serde_json::from_value::<NotificationAudiencePage>(json!({
            "recipients": recipients, "next_cursor": null
        }))
        .is_err()
    );
}

#[test]
fn reconciliation_and_open_requests_reject_invalid_identity() {
    let request = NotificationInboxReconciliationInspectRequest {
        recipient_id: Uuid::from_u128(1),
        cursor: Some("bad\n".into()),
        limit: 20,
    };
    assert!(request.validate().is_err());
    let request = AuthorizeNotificationTargetRequest {
        tenant_id: Uuid::nil(),
        recipient_id: Uuid::from_u128(1),
        target: NotificationTargetRef::new(
            NotificationSourceSlug::new("partner_reports").unwrap(),
            NotificationTargetKind::new("partner_reports.report").unwrap(),
            Uuid::from_u128(2),
        )
        .unwrap(),
    };
    assert_eq!(
        request.validate(),
        Err(NotificationContractError::NilTenantId)
    );
}

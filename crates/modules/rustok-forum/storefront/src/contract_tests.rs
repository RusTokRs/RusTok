#[test]
fn topic_selection_is_available_through_the_public_crate_api() {
    let selection = crate::ForumTopicSelection {
        search: Some("owner-side search".into()),
        order: crate::ForumTopicFeedOrder::Top,
        solved_only: true,
        unread_only: false,
    };
    assert_eq!(selection.order, crate::ForumTopicFeedOrder::Top);
}

#[test]
fn historical_quote_content_contract_is_public_and_exact() {
    let target_kind = crate::StorefrontForumQuoteTargetKind::Reply;
    assert_eq!(
        serde_json::to_value(target_kind).unwrap(),
        serde_json::json!("REPLY")
    );
    let quote = crate::StorefrontForumQuoteContent {
        target_kind: "reply".into(),
        target_id: "00000000-0000-0000-0000-000000000001".into(),
        revision_id: i64::MAX.to_string(),
        snapshot_id: "11".into(),
        locale: "en".into(),
        title: None,
        content: "{}".into(),
        content_html: "<p>quoted</p>".into(),
        content_plain_text: "quoted".into(),
    };
    let encoded = serde_json::to_value(quote).unwrap();
    assert_eq!(
        encoded["revisionId"],
        serde_json::json!("9223372036854775807")
    );
    assert_eq!(encoded["snapshotId"], serde_json::json!("11"));
    assert_eq!(encoded["locale"], serde_json::json!("en"));
}

#[test]
fn test_crate_api_compliance() {
    let api_doc = include_str!("../CRATE_API.md");
    assert!(api_doc.contains("## Platform Capability Bindings"));
    assert!(api_doc.contains("## Domain Collaborations"));
    assert!(api_doc.contains("## Minimum Contract Set"));
    assert!(api_doc.contains("### Input DTOs/Commands"));
    assert!(api_doc.contains("### Domain Invariants"));
    assert!(api_doc.contains("### Events / Outbox Side Effects"));
    assert!(api_doc.contains("### Errors / Failure Codes"));
}

#[test]
fn topic_selection_is_available_through_the_public_crate_api() {
    let selection = crate::ForumTopicSelection {
        search: Some("owner-side search".into()),
        order: crate::ForumTopicFeedOrder::Top,
        solved_only: true,
        tag_id: None,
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

#[test]
fn mounted_forum_reads_and_writes_are_auth_scoped() {
    let ui = include_str!("ui/leptos.rs");
    let composer = include_str!("ui/composer.rs");
    let scope = include_str!("transport/auth_scope.rs");
    let graphql = include_str!("transport/graphql_adapter.rs");
    let native = include_str!("transport/native_server_adapter.rs");
    let paging = include_str!("transport/native_server_adapter_pages.rs");
    assert!(ui.contains("ScopedForumView auth=auth.clone() scope=scope"));
    assert!(scope.contains("auth.client_scope_untracked() == self.scope"));
    assert!(scope.contains("Self::Guest => auth.is_none()"));
    assert!(graphql.contains("execute_without_redirects_metadata"));
    assert!(native.contains("audience.admits(auth.as_ref(), &tenant)"));
    assert!(paging.contains("audience.admits(auth.as_ref(), &tenant)"));
    assert!(composer.contains("create_storefront_forum_topic(scope, draft)"));
    assert!(composer.contains("create_storefront_forum_reply(scope, draft)"));
    assert!(ui.contains("mark_storefront_topic_read_scoped(scope, topic_id, locale)"));
}

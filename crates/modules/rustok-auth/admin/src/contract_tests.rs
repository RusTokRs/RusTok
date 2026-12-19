#[test]
fn crate_api_defines_minimal_contract_sections() {
    let api = include_str!("../CRATE_API.md");
    for marker in [
        "## Platform Capability Bindings",
        "## Domain Collaborations",
        "## Minimum Contract Set",
        "### Input DTOs/Commands",
        "### Domain Invariants",
        "### Events / Outbox Side Effects",
        "### Errors / Failure Codes",
    ] {
        assert!(
            api.contains(marker),
            "CRATE_API.md must contain section: {marker}"
        );
    }
}

#[test]
fn user_detail_scope_is_bound_to_the_observed_transport_tenant_and_session() {
    use crate::model::UserAdminScope;
    use uuid::Uuid;

    let tenant = Uuid::from_u128(1);
    let session = Uuid::from_u128(2);
    let other = Uuid::from_u128(3);
    let native = UserAdminScope::Native {
        tenant_id: tenant,
        session_id: session,
    };
    let graphql = UserAdminScope::Graphql {
        tenant_slug: Some("store".into()),
        session_id: session,
    };

    assert!(native.matches_native(tenant, session));
    assert!(!native.matches_native(tenant, other));
    assert!(!native.matches_native(other, session));
    assert!(!native.matches_graphql(Some("store"), Some(session)));
    assert!(graphql.matches_graphql(Some("store"), Some(session)));
    assert!(!graphql.matches_graphql(Some("other"), Some(session)));
    assert!(!graphql.matches_graphql(Some("store"), None));
    assert!(!graphql.matches_native(tenant, session));
}

#[test]
fn user_update_requires_a_receipt_for_the_target_user_role_and_status() {
    use crate::model::{GraphqlUser, UserRoleTarget, confirm_user_update};
    use uuid::Uuid;

    let user_id = Uuid::from_u128(1).to_string();
    let receipt = GraphqlUser {
        id: user_id.clone(),
        email: "member@example.test".into(),
        name: None,
        role: "support".into(),
        status: "ACTIVE".into(),
        created_at: String::new(),
        tenant_name: None,
    };
    let role = UserRoleTarget {
        id: Uuid::from_u128(2),
        slug: "support".into(),
    };
    assert!(
        confirm_user_update(
            &user_id,
            Some(&role),
            Some("active"),
            Some(""),
            Some(receipt.clone())
        )
        .is_some()
    );
    assert!(confirm_user_update(&user_id, Some(&role), None, None, None).is_none());
    assert!(
        confirm_user_update(
            &Uuid::from_u128(3).to_string(),
            Some(&role),
            None,
            None,
            Some(receipt.clone()),
        )
        .is_none()
    );
    let other_role = UserRoleTarget {
        slug: "editor".into(),
        ..role
    };
    assert!(
        confirm_user_update(
            &user_id,
            None,
            Some("INACTIVE"),
            None,
            Some(receipt.clone())
        )
        .is_none()
    );
    assert!(confirm_user_update(&user_id, None, None, None, Some(receipt.clone())).is_some());
    assert!(
        confirm_user_update(&user_id, None, None, Some("Alice"), Some(receipt.clone())).is_none()
    );
    let named = GraphqlUser {
        name: Some("Alice".into()),
        ..receipt.clone()
    };
    assert!(
        confirm_user_update(&user_id, None, None, Some(" Alice "), Some(named.clone())).is_some()
    );
    assert!(confirm_user_update(&user_id, None, None, Some(""), Some(named)).is_none());
    assert!(confirm_user_update(&user_id, Some(&other_role), None, None, Some(receipt)).is_none());
}

#[test]
fn creation_receipt_requires_a_real_user_and_the_expected_defaults_or_selection() {
    use crate::model::{GraphqlUser, UserRoleTarget, confirm_user_creation};

    let receipt = GraphqlUser {
        id: uuid::Uuid::from_u128(1).to_string(),
        email: "member@example.test".into(),
        name: None,
        role: "customer".into(),
        status: "active".into(),
        created_at: String::new(),
        tenant_name: None,
    };
    assert!(
        confirm_user_creation(" Member@EXAMPLE.test ", None, None, Some(receipt.clone())).is_some()
    );
    assert!(
        confirm_user_creation("other@example.test", None, None, Some(receipt.clone())).is_none()
    );
    assert!(
        confirm_user_creation(
            "member@example.test",
            None,
            Some("INACTIVE"),
            Some(receipt.clone())
        )
        .is_none()
    );
    assert!(confirm_user_creation("member@example.test", None, None, None).is_none());
    let selected = UserRoleTarget {
        id: uuid::Uuid::from_u128(2),
        slug: "warehouse-editor".into(),
    };
    assert!(
        confirm_user_creation(
            "member@example.test",
            Some(&selected),
            None,
            Some(receipt.clone())
        )
        .is_none()
    );
    let custom = GraphqlUser {
        role: selected.slug.clone(),
        ..receipt
    };
    assert!(
        confirm_user_creation("member@example.test", Some(&selected), None, Some(custom)).is_some()
    );
}

#[test]
fn auth_admin_operator_fields_use_shared_controls() {
    for source in [
        include_str!("ui/users.rs"),
        include_str!("ui/user_details.rs"),
        include_str!("ui/invites.rs"),
        include_str!("ui/oauth_apps.rs"),
    ] {
        assert!(source.contains("<FormInput"));
        assert!(!source.contains("<Input "));
        assert!(!source.contains("<Input\n"));
    }
    assert!(!include_str!("ui/components.rs").contains("pub fn Input("));
}

#[test]
fn creation_retry_requires_explicit_recognized_owner_rejection() {
    use crate::model::UserCreationFailure::{InvalidInput, Rejected, Unconfirmed};
    use crate::transport::classify_user_creation_graphql_failure;
    use rustok_graphql::{GraphqlErrorExtensions, GraphqlHttpError, GraphqlOperationError};

    for (code, outcome, expected) in [
        ("BAD_USER_INPUT", Some("rejected"), InvalidInput),
        (
            "CUSTOM_FIELD_VALIDATION_FAILED",
            Some("rejected"),
            InvalidInput,
        ),
        ("CONFLICT", Some("rejected"), InvalidInput),
        ("PERMISSION_DENIED", Some("rejected"), Rejected),
        ("NOT_FOUND", Some("rejected"), Rejected),
        ("UNAUTHENTICATED", Some("rejected"), Rejected),
        ("BAD_USER_INPUT", None, Unconfirmed),
        ("BAD_USER_INPUT", Some("unknown"), Unconfirmed),
        ("INTERNAL_ERROR", Some("rejected"), Unconfirmed),
        ("UNKNOWN_CODE", Some("rejected"), Unconfirmed),
    ] {
        let error = GraphqlOperationError {
            error: GraphqlHttpError::Graphql("owner response".into()),
            extensions: Some(GraphqlErrorExtensions {
                code: Some(code.into()),
                retryable: None,
                outcome: outcome.map(str::to_owned),
            }),
        };
        assert_eq!(classify_user_creation_graphql_failure(&error), expected);
    }
    let network = GraphqlOperationError::from(GraphqlHttpError::Network);
    assert_eq!(
        classify_user_creation_graphql_failure(&network),
        Unconfirmed
    );
    let absent = GraphqlOperationError::from(GraphqlHttpError::Graphql("BAD_USER_INPUT".into()));
    assert_eq!(classify_user_creation_graphql_failure(&absent), Unconfirmed);
}

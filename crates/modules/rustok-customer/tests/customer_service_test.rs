use std::time::Duration;

use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_customer::dto::{
    CreateCustomerInput, ListCustomersInput, ProfileEnrichment, UpdateCustomerInput,
};
use rustok_customer::error::CustomerError;
use rustok_customer::services::CustomerService;
use rustok_customer_ports::{
    CustomerListProjectionRequest, CustomerProjectionRequest, CustomerReadPort,
};
use rustok_outbox::SysEventsMigration;
use rustok_profiles::ProfilePresentationService;
use rustok_profiles::dto::{ProfileVisibility, UpsertProfileInput};
use rustok_profiles_ports::ProfileSummaryAudience;
use rustok_test_utils::db::setup_test_db;
use sea_orm_migration::{MigrationTrait, SchemaManager};
use uuid::Uuid;

mod support;

async fn setup() -> CustomerService {
    let db = setup_test_db().await;
    support::ensure_customer_schema(&db).await;
    CustomerService::new(db)
}

fn customer_port_context(tenant_id: Uuid) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce-checkout"),
        "en",
        "customer-read-port-test",
    )
    .with_deadline(Duration::from_secs(3))
}

fn create_input() -> CreateCustomerInput {
    CreateCustomerInput {
        user_id: Some(Uuid::new_v4()),
        email: "customer@example.com".to_string(),
        first_name: Some("Jane".to_string()),
        last_name: Some("Doe".to_string()),
        phone: Some("+123456789".to_string()),
        locale: Some("en".to_string()),
        metadata: serde_json::json!({ "source": "customer-test" }),
    }
}

#[tokio::test]
async fn create_and_get_customer() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    let created = service
        .create_customer(tenant_id, create_input())
        .await
        .unwrap();
    assert_eq!(created.email, "customer@example.com");

    let fetched = service.get_customer(tenant_id, created.id).await.unwrap();
    assert_eq!(fetched.id, created.id);
    assert_eq!(fetched.first_name.as_deref(), Some("Jane"));
}

#[tokio::test]
async fn update_customer_profile() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    let created = service
        .create_customer(tenant_id, create_input())
        .await
        .unwrap();
    let updated = service
        .update_customer(
            tenant_id,
            created.id,
            UpdateCustomerInput {
                email: Some("updated@example.com".to_string()),
                first_name: Some("Janet".to_string()),
                last_name: None,
                phone: Some("+987654321".to_string()),
                locale: Some("ru".to_string()),
                metadata: Some(serde_json::json!({ "source": "updated" })),
            },
        )
        .await
        .unwrap();

    assert_eq!(updated.email, "updated@example.com");
    assert_eq!(updated.first_name.as_deref(), Some("Janet"));
    assert_eq!(updated.phone.as_deref(), Some("+987654321"));
    assert_eq!(updated.locale.as_deref(), Some("ru"));
}

#[tokio::test]
async fn duplicate_email_is_rejected() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    service
        .create_customer(tenant_id, create_input())
        .await
        .unwrap();
    let error = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::new_v4()),
                ..create_input()
            },
        )
        .await
        .unwrap_err();

    match error {
        CustomerError::DuplicateEmail(email) => assert_eq!(email, "customer@example.com"),
        other => panic!("expected duplicate email error, got {other:?}"),
    }
}

#[tokio::test]
async fn duplicate_email_check_uses_normalized_customer_email() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                email: " normalized@example.com ".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let error = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::new_v4()),
                email: "normalized@example.com".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap_err();

    match error {
        CustomerError::DuplicateEmail(email) => assert_eq!(email, "normalized@example.com"),
        other => panic!("expected normalized duplicate email error, got {other:?}"),
    }
}

#[tokio::test]
async fn update_customer_duplicate_email_check_uses_normalized_email() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                email: "existing@example.com".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap();
    let second = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::new_v4()),
                email: "second@example.com".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let error = service
        .update_customer(
            tenant_id,
            second.id,
            UpdateCustomerInput {
                email: Some(" existing@example.com ".to_string()),
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: None,
            },
        )
        .await
        .unwrap_err();

    match error {
        CustomerError::DuplicateEmail(email) => assert_eq!(email, "existing@example.com"),
        other => panic!("expected normalized duplicate email update error, got {other:?}"),
    }
}

#[tokio::test]
async fn duplicate_user_link_is_tenant_scoped_and_rejected_inside_tenant() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "linked@example.com".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap();
    service
        .create_customer(
            other_tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "linked-other-tenant@example.com".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let error = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "linked-duplicate@example.com".to_string(),
                ..create_input()
            },
        )
        .await
        .unwrap_err();

    match error {
        CustomerError::DuplicateUserLink(duplicate_user_id) => {
            assert_eq!(duplicate_user_id, user_id)
        }
        other => panic!("expected duplicate user link error, got {other:?}"),
    }
}

#[tokio::test]
async fn list_customers_filters_by_search_and_paginates() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                email: "alpha@example.com".to_string(),
                first_name: Some("Alpha".to_string()),
                ..create_input()
            },
        )
        .await
        .unwrap();
    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::new_v4()),
                email: "beta@example.com".to_string(),
                first_name: Some("Beta".to_string()),
                last_name: Some("Customer".to_string()),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let (items, total) = service
        .list_customers(
            tenant_id,
            ListCustomersInput {
                search: Some("beta".to_string()),
                page: 1,
                per_page: 10,
            },
        )
        .await
        .unwrap();

    assert_eq!(total, 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].email, "beta@example.com");
}

#[tokio::test]
async fn upsert_customer_for_user_updates_existing_profile() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    let created = service
        .upsert_customer_for_user(
            tenant_id,
            user_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                ..create_input()
            },
        )
        .await
        .unwrap();
    let updated = service
        .upsert_customer_for_user(
            tenant_id,
            user_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "customer-updated@example.com".to_string(),
                first_name: Some("Updated".to_string()),
                last_name: Some("User".to_string()),
                phone: None,
                locale: Some("de".to_string()),
                metadata: serde_json::json!({ "step": 2 }),
            },
        )
        .await
        .unwrap();

    assert_eq!(created.id, updated.id);
    assert_eq!(updated.email, "customer-updated@example.com");
    assert_eq!(updated.locale.as_deref(), Some("de"));
}

#[tokio::test]
async fn customer_bridge_reads_private_profile_only_for_its_owner() {
    let db = setup_test_db().await;
    support::ensure_customer_schema(&db).await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("outbox schema should be available for profile mutation");
    let customer_service = CustomerService::new(db.clone());
    let profile_service = ProfilePresentationService::new(db.clone());
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    let customer = customer_service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                ..create_input()
            },
        )
        .await
        .unwrap();
    let event_bus = rustok_core::events::TransactionalEventBus::new(std::sync::Arc::new(
        rustok_outbox::OutboxTransport::new(db.clone()),
    ));
    let profile_mutations = rustok_profiles::ProfileMutationService::new(&db, &event_bus);
    profile_mutations
        .upsert_profile_with_event(
            rustok_profiles::ProfileMutationContext {
                scope: rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                actor_id: user_id,
                user_id,
                default_locale: Some("en"),
            },
            UpsertProfileInput {
                handle: "customer-user".to_string(),
                display_name: "Customer User".to_string(),
                bio: None,
                tags: Vec::new(),
                avatar_media_id: None,
                banner_media_id: None,
                preferred_locale: Some("en".to_string()),
                visibility: ProfileVisibility::Private,
            },
        )
        .await
        .unwrap();

    let bridged = customer_service
        .get_customer_with_profile(
            Some(ProfileEnrichment {
                reader: &profile_service,
                audience: ProfileSummaryAudience::Authenticated { actor_id: user_id },
            }),
            tenant_id,
            customer.id,
            Some("en"),
            Some("en"),
        )
        .await
        .unwrap();

    assert_eq!(bridged.customer.id, customer.id);
    assert_eq!(
        bridged
            .profile
            .as_ref()
            .map(|profile| profile.handle.as_str()),
        Some("customer-user")
    );
    let anonymous = customer_service
        .get_customer_with_profile(
            Some(ProfileEnrichment {
                reader: &profile_service,
                audience: ProfileSummaryAudience::Anonymous,
            }),
            tenant_id,
            customer.id,
            Some("en"),
            Some("en"),
        )
        .await
        .unwrap();
    assert_eq!(anonymous.customer.id, customer.id);
    assert!(anonymous.profile.is_none());
}

#[tokio::test]
async fn customer_bridge_returns_none_when_profile_is_missing() {
    let db = setup_test_db().await;
    support::ensure_customer_schema(&db).await;
    let service = CustomerService::new(db.clone());
    let profile_service = ProfilePresentationService::new(db);
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    let customer = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let bridged = service
        .get_customer_with_profile(
            Some(ProfileEnrichment {
                reader: &profile_service,
                audience: ProfileSummaryAudience::Anonymous,
            }),
            tenant_id,
            customer.id,
            Some("en"),
            Some("en"),
        )
        .await
        .unwrap();

    assert_eq!(bridged.customer.id, customer.id);
    assert!(bridged.profile.is_none());
}

#[tokio::test]
async fn customer_detail_without_profiles_provider_preserves_customer() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let customer = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let by_customer = service
        .get_customer_with_profile(None, tenant_id, customer.id, Some("en"), Some("en"))
        .await
        .unwrap();
    let by_user = service
        .get_customer_by_user_with_profile(None, tenant_id, user_id, Some("en"), Some("en"))
        .await
        .unwrap();
    for detail in [by_customer, by_user] {
        assert_eq!(detail.customer.id, customer.id);
        assert!(detail.profile.is_none());
    }
}

#[tokio::test]
async fn customer_read_port_requires_deadline_semantics() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let customer = service
        .create_customer(tenant_id, create_input())
        .await
        .unwrap();

    let error = service
        .read_customer_projection(
            PortContext::new(
                tenant_id.to_string(),
                PortActor::service("commerce-checkout"),
                "en",
                "customer-read-port-missing-deadline",
            ),
            CustomerProjectionRequest {
                customer_id: customer.id,
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, PortErrorKind::Timeout);
    assert_eq!(error.code, "port.deadline_required");
    assert!(error.retryable);
}

#[tokio::test]
async fn customer_read_port_maps_invalid_tenant_to_validation_error() {
    let service = setup().await;

    let error = service
        .list_customer_projections(
            PortContext::new(
                "not-a-uuid",
                PortActor::service("order"),
                "en",
                "customer-read-port-invalid-tenant",
            )
            .with_deadline(Duration::from_secs(3)),
            CustomerListProjectionRequest {
                search: None,
                page: 1,
                per_page: 10,
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, PortErrorKind::Validation);
    assert_eq!(error.code, "customer.tenant_id_invalid");
    assert!(!error.retryable);
}

#[tokio::test]
async fn customer_read_port_maps_missing_customer_to_typed_not_found() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let missing_customer_id = Uuid::new_v4();

    let error = service
        .read_customer_projection(
            customer_port_context(tenant_id),
            CustomerProjectionRequest {
                customer_id: missing_customer_id,
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, PortErrorKind::NotFound);
    assert_eq!(error.code, "customer.customer_not_found");
    assert_eq!(error.message, "customer was not found");
    assert!(!error.retryable);
}

#[tokio::test]
async fn customer_read_port_lists_tenant_scoped_projections_for_checkout_fallback() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();

    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                email: "fallback-alpha@example.com".to_string(),
                first_name: Some("Fallback".to_string()),
                ..create_input()
            },
        )
        .await
        .unwrap();
    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::new_v4()),
                email: "fallback-beta@example.com".to_string(),
                first_name: Some("Fallback".to_string()),
                last_name: Some("Checkout".to_string()),
                ..create_input()
            },
        )
        .await
        .unwrap();
    service
        .create_customer(
            other_tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::new_v4()),
                email: "fallback-other@example.com".to_string(),
                first_name: Some("Fallback".to_string()),
                ..create_input()
            },
        )
        .await
        .unwrap();

    let response = service
        .list_customer_projections(
            customer_port_context(tenant_id),
            CustomerListProjectionRequest {
                search: Some("fallback".to_string()),
                page: 1,
                per_page: 10,
            },
        )
        .await
        .unwrap();

    assert_eq!(response.total, 2);
    assert_eq!(response.items.len(), 2);
    assert!(
        response
            .items
            .iter()
            .all(|customer| customer.email.ends_with("@example.com"))
    );
    assert!(
        !response
            .items
            .iter()
            .any(|customer| customer.email == "fallback-other@example.com")
    );
}

#[tokio::test]
async fn nil_tenant_and_ids_are_rejected() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    // Nil tenant_id in create_customer
    let err = service
        .create_customer(Uuid::nil(), create_input())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil user_id in create_customer
    let err = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(Uuid::nil()),
                ..create_input()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil tenant_id in get_customer
    let err = service
        .get_customer(Uuid::nil(), Uuid::new_v4())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil customer_id in get_customer
    let err = service
        .get_customer(tenant_id, Uuid::nil())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::CustomerNotFound(id) if id.is_nil()));

    // Nil tenant_id in get_customer_by_user
    let err = service
        .get_customer_by_user(Uuid::nil(), Uuid::new_v4())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil user_id in get_customer_by_user
    let err = service
        .get_customer_by_user(tenant_id, Uuid::nil())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::CustomerByUserNotFound(id) if id.is_nil()));

    // Nil tenant_id in update_customer
    let err = service
        .update_customer(
            Uuid::nil(),
            Uuid::new_v4(),
            UpdateCustomerInput {
                email: None,
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil customer_id in update_customer
    let err = service
        .update_customer(
            tenant_id,
            Uuid::nil(),
            UpdateCustomerInput {
                email: None,
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::CustomerNotFound(id) if id.is_nil()));

    // Nil tenant_id in list_customers
    let err = service
        .list_customers(
            Uuid::nil(),
            ListCustomersInput {
                search: None,
                page: 1,
                per_page: 10,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil tenant_id in upsert_customer_for_user
    let err = service
        .upsert_customer_for_user(Uuid::nil(), Uuid::new_v4(), create_input())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));

    // Nil user_id in upsert_customer_for_user
    let err = service
        .upsert_customer_for_user(tenant_id, Uuid::nil(), create_input())
        .await
        .unwrap_err();
    assert!(matches!(err, CustomerError::Validation(_)));
}

#[tokio::test]
async fn customer_read_port_maps_nil_tenant_to_validation_error() {
    let service = setup().await;

    let error = service
        .read_customer_projection(
            PortContext::new(
                Uuid::nil().to_string(),
                PortActor::service("commerce-checkout"),
                "en",
                "customer-read-port-nil-tenant",
            )
            .with_deadline(Duration::from_secs(3)),
            CustomerProjectionRequest {
                customer_id: Uuid::new_v4(),
            },
        )
        .await
        .unwrap_err();

    assert_eq!(error.kind, PortErrorKind::Validation);
    assert_eq!(error.code, "customer.tenant_id_invalid");
    assert!(!error.retryable);
}

#[tokio::test]
async fn profile_enrichment_bounds_and_guards() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    // Nil tenant returns empty list without error
    let res = service
        .list_profile_enrichment(Uuid::nil(), &[Uuid::new_v4()])
        .await
        .unwrap();
    assert!(res.is_empty());

    // Empty user_ids returns empty list
    let res = service
        .list_profile_enrichment(tenant_id, &[])
        .await
        .unwrap();
    assert!(res.is_empty());

    // Nil user_id is filtered out safely
    let res = service
        .list_profile_enrichment(tenant_id, &[Uuid::nil()])
        .await
        .unwrap();
    assert!(res.is_empty());
}

#[tokio::test]
async fn case_insensitive_duplicate_email_and_locale_bounds_are_enforced() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();

    let created = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: None,
                email: "Alice@Example.com".to_string(),
                first_name: Some("Alice".to_string()),
                last_name: None,
                phone: None,
                locale: Some("en_US".to_string()),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();
    assert_eq!(created.locale.as_deref(), Some("en-US"));

    let dup = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: None,
                email: "alice@example.com".to_string(),
                first_name: None,
                last_name: None,
                phone: None,
                locale: None,
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(dup, CustomerError::DuplicateEmail(_)));

    let invalid_locale = service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: None,
                email: "bob@example.com".to_string(),
                first_name: None,
                last_name: None,
                phone: None,
                locale: Some("bad locale!".to_string()),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(invalid_locale, CustomerError::Validation(_)));

    let long_valid_locale = service
        .update_customer(
            tenant_id,
            created.id,
            UpdateCustomerInput {
                email: None,
                first_name: None,
                last_name: None,
                phone: None,
                locale: Some("zh-Hans-CN-variant1".to_string()),
                metadata: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        long_valid_locale.locale.as_deref(),
        Some("zh-Hans-CN-variant1")
    );
}

#[tokio::test]
async fn list_customers_handles_multibyte_search_over_256_bytes_and_enrichment_deduplicates() {
    let service = setup().await;
    let tenant_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    service
        .create_customer(
            tenant_id,
            CreateCustomerInput {
                user_id: Some(user_id),
                email: "cyrillic@example.com".to_string(),
                first_name: Some("Имя".to_string()),
                last_name: None,
                phone: None,
                locale: Some("ru".to_string()),
                metadata: serde_json::json!({}),
            },
        )
        .await
        .unwrap();

    // 300 2-byte Cyrillic chars = 600 bytes; must truncate on char boundary without panicking.
    let long_cyrillic = "я".repeat(300);
    let (items, total) = service
        .list_customers(
            tenant_id,
            ListCustomersInput {
                search: Some(long_cyrillic),
                page: 1,
                per_page: 10,
            },
        )
        .await
        .unwrap();
    assert_eq!(total, 0);
    assert!(items.is_empty());

    let dup_ids = vec![user_id; 505];
    let enriched = service
        .list_profile_enrichment(tenant_id, &dup_ids)
        .await
        .unwrap();
    assert_eq!(enriched.len(), 1);
    assert_eq!(enriched[0].user_id, user_id);
}

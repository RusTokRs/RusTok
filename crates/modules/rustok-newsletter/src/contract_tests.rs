use rustok_api::{
    HostRuntimeContext, StorageScope,
    graphql::GraphqlRuntimeInputs,
    module_policy::{
        ModuleEffectivePolicyDecisionView, ModuleEffectivePolicyReader,
        ModuleEffectivePolicyReaderError, ModuleEffectivePolicySelectionSource,
        ModuleEffectivePolicyView, SharedModuleEffectivePolicyReader,
    },
};
use rustok_core::module::{ModuleKind, RusToKModule};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FixtureModulePolicy {
    blocked: Mutex<Option<uuid::Uuid>>,
}

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for FixtureModulePolicy {
    async fn resolve(
        &self,
        binding: uuid::Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        let blocked = self.blocked.lock().unwrap();
        Ok(ModuleEffectivePolicyView {
            policy_revision: "fixture".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "newsletter".into(),
                enabled: *blocked != Some(binding),
                selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                policy_revision: "fixture".into(),
                denial_reasons: vec![],
            }],
        })
    }
}

fn runtime_inputs(
    db: &sea_orm::DatabaseConnection,
    policy: Arc<FixtureModulePolicy>,
) -> GraphqlRuntimeInputs {
    GraphqlRuntimeInputs::new(
        HostRuntimeContext::new(db.clone())
            .with_shared_value(SharedModuleEffectivePolicyReader(policy)),
    )
}

#[test]
fn crate_api_defines_minimal_contract_sections() {
    let api = include_str!("../CRATE_API.md");
    for marker in [
        "## Public surface",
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
fn module_metadata_matches_contract() {
    let module = crate::NewsletterModule::new();

    assert_eq!(module.slug(), "newsletter");
    assert_eq!(module.name(), "Newsletter");
    assert_eq!(module.kind(), ModuleKind::Optional);
    assert_eq!(module.dependencies(), &["email"]);
}

#[tokio::test]
async fn newsletter_service_rejects_invalid_input_before_storage() {
    use crate::dto::{CreateCampaignInput, SubscribeInput};
    use crate::services::{CampaignService, SubscriberService};
    use sea_orm::Database;
    use uuid::Uuid;

    assert!(StorageScope::try_from(Uuid::nil()).is_err());
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let subscriber_service = SubscriberService::new(db.clone());
    let campaign_service = CampaignService::new(db);

    let err = subscriber_service
        .subscribe(
            storage,
            SubscribeInput {
                email: "invalid-email".to_string(),
                name: None,
                locale: None,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Invalid email address"));

    let err = subscriber_service
        .confirm(storage, Uuid::nil(), "not-a-token")
        .await
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("Subscription confirmation is invalid or expired")
    );

    let err = campaign_service
        .create(
            storage,
            CreateCampaignInput {
                title: "   ".to_string(),
                subject: "Subject".to_string(),
                preheader: None,
                content_sources: vec![],
                segment_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Title cannot be empty"));

    let err = subscriber_service
        .update(
            storage,
            Uuid::new_v4(),
            crate::dto::UpdateSubscriberInput {
                name: None,
                locale: Some("x".repeat(17)),
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Locale exceeds 16 characters"));

    let err = campaign_service
        .create(
            storage,
            CreateCampaignInput {
                title: "Title".into(),
                subject: "Subject".into(),
                preheader: Some("é".repeat(256)),
                content_sources: vec![],
                segment_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Preheader exceeds 255 characters"));
}

#[tokio::test]
async fn editor_campaign_mutations_enforce_the_owner_source_list_rules() {
    use crate::graphql::{NewsletterGraphqlRuntimeData, NewsletterMutation, NewsletterQuery};
    use crate::services::CampaignService;
    use async_graphql::{EmptySubscription, Request, Schema, Variables};
    use rustok_api::{AuthContext, Permission, TenantContext};
    use sea_orm::Database;
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use serde_json::json;
    use uuid::Uuid;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::CreateNewsletterTables
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant_id = Uuid::new_v4();
    let storage = StorageScope::try_from(tenant_id).unwrap();
    let schema = Schema::build(NewsletterQuery, NewsletterMutation, EmptySubscription)
        .data(Arc::new(NewsletterGraphqlRuntimeData::new(db.clone())))
        .data(runtime_inputs(
            &db,
            Arc::new(FixtureModulePolicy::default()),
        ))
        .data(TenantContext {
            id: tenant_id,
            name: "Test".into(),
            slug: "test".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        })
        .data(AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: vec![Permission::NEWSLETTER_CREATE, Permission::NEWSLETTER_UPDATE],
            client_id: None,
            scopes: vec![],
            grant_type: "session".into(),
        })
        .finish();

    let create = r#"mutation Create($sources: [String!]!) {
        newsletterCreateCampaign(input: {title: "Original", subject: "Test", contentSources: $sources}) {
            id
        }
    }"#;
    let duplicate = schema
        .execute(
            Request::new(create)
                .variables(Variables::from_json(json!({"sources": ["blog", "blog"]}))),
        )
        .await;
    assert_eq!(duplicate.errors.len(), 1);
    assert!(
        duplicate.errors[0]
            .message
            .contains("listed more than once")
    );

    let created = schema
        .execute(Request::new(create).variables(Variables::from_json(
            json!({"sources": ["fixture-new", "blog"]}),
        )))
        .await;
    assert!(created.errors.is_empty(), "{:?}", created.errors);
    let data = created.data.into_json().unwrap();
    let id = Uuid::parse_str(data["newsletterCreateCampaign"]["id"].as_str().unwrap()).unwrap();

    let update = r#"mutation Update($id: UUID!, $sources: [String!]!) {
        newsletterUpdateCampaign(id: $id, input: {title: "Changed", contentSources: $sources}) {
            id
        }
    }"#;
    for (sources, message) in [
        (vec!["blog", "blog"], "listed more than once"),
        (vec!["/bad"], "Invalid content source slug"),
    ] {
        let response = schema
            .execute(
                Request::new(update)
                    .variables(Variables::from_json(json!({"id": id, "sources": sources}))),
            )
            .await;
        assert_eq!(response.errors.len(), 1);
        assert!(
            response.errors[0].message.contains(message),
            "{:?}",
            response.errors
        );
    }

    let service = CampaignService::new(db.clone());
    let saved = service.get(storage, id).await.unwrap();
    assert_eq!(saved.title, "Original");
    assert_eq!(saved.content_sources, ["fixture-new", "blog"]);

    use sea_orm::{ActiveModelTrait, EntityTrait, Set, TransactionTrait};
    let saved_row = crate::entities::campaign::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut invalid_row: crate::entities::campaign::ActiveModel = saved_row.into();
    invalid_row.content_sources = Set(json!(["blog", "blog"]));
    invalid_row.update(&db).await.unwrap();
    let schedule = r#"mutation Schedule($id: UUID!, $at: String!) {
        newsletterScheduleCampaign(id: $id, input: {scheduledAt: $at}) { id }
    }"#;
    let schedule_once = || {
        Request::new(schedule).variables(Variables::from_json(json!({
            "id": id,
            "at": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
        })))
    };
    let rejected = schema.execute(schedule_once()).await;
    assert_eq!(rejected.errors.len(), 1);
    assert!(rejected.errors[0].message.contains("listed more than once"));
    assert_eq!(
        service.get(storage, id).await.unwrap().status,
        crate::CampaignStatus::Draft
    );

    let cleared = schema
        .execute(
            Request::new(update).variables(Variables::from_json(json!({"id": id, "sources": []}))),
        )
        .await;
    assert!(cleared.errors.is_empty(), "{:?}", cleared.errors);
    assert!(
        service
            .get(storage, id)
            .await
            .unwrap()
            .content_sources
            .is_empty()
    );
    let scheduled = schema.execute(schedule_once()).await;
    assert!(scheduled.errors.is_empty(), "{:?}", scheduled.errors);
    assert_eq!(
        service.get(storage, id).await.unwrap().status,
        crate::CampaignStatus::Scheduled
    );
}

#[tokio::test]
async fn subscriber_graphql_uses_only_the_host_resolved_tenant() {
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    verify_subscriber_graphql_tenant_boundary(db).await;
}

#[tokio::test]
#[ignore = "requires a fresh disposable PostgreSQL database"]
async fn subscriber_graphql_tenant_boundary_on_postgres() {
    let url = std::env::var("NEWSLETTER_TEST_DATABASE_URL")
        .expect("set NEWSLETTER_TEST_DATABASE_URL to a fresh disposable database");
    let db = sea_orm::Database::connect(url).await.unwrap();
    verify_subscriber_graphql_tenant_boundary(db).await;
}

async fn verify_subscriber_graphql_tenant_boundary(db: sea_orm::DatabaseConnection) {
    use crate::{
        dto::SubscribeInput,
        graphql::{NewsletterGraphqlRuntimeData, NewsletterMutation, NewsletterQuery},
        model::SubscriberStatus,
        services::SubscriberService,
    };
    use async_graphql::{EmptySubscription, Request, Schema, Variables};
    use rustok_api::{AuthContext, Permission, TenantContext};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use serde_json::json;
    use uuid::Uuid;

    crate::migrations::CreateNewsletterTables
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let service = SubscriberService::new(db.clone());
    let current = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let local_storage = StorageScope::try_from(current).unwrap();
    let foreign_storage = StorageScope::try_from(foreign).unwrap();
    let tenant = |id, is_active| TenantContext {
        id,
        name: "Fixture".into(),
        slug: "fixture".into(),
        domain: None,
        settings: json!({}),
        default_locale: "en".into(),
        is_active,
    };
    let owner_email = "local@example.test";
    let foreign_email = "unrelated@example.test";
    let (own, own_token) = service
        .start_subscription(
            local_storage,
            SubscribeInput {
                email: owner_email.into(),
                name: None,
                locale: None,
            },
        )
        .await
        .unwrap();
    let (other, foreign_token) = service
        .start_subscription(
            foreign_storage,
            SubscribeInput {
                email: foreign_email.into(),
                name: None,
                locale: None,
            },
        )
        .await
        .unwrap();

    let policy = Arc::new(FixtureModulePolicy::default());
    let schema = Schema::build(NewsletterQuery, NewsletterMutation, EmptySubscription)
        .data(Arc::new(NewsletterGraphqlRuntimeData::new(db.clone())))
        .data(runtime_inputs(&db, policy.clone()))
        .finish();

    let confirm = r#"mutation Confirm($id: UUID!, $token: String!, $tenant: UUID) {
        newsletterConfirmSubscription(id: $id, token: $token, tenantId: $tenant)
    }"#;
    let unauthorized = |requested| {
        Request::new(confirm).variables(Variables::from_json(
            json!({"id": other.id, "token": foreign_token, "tenant": requested}),
        ))
    };
    for request in [
        unauthorized(Some(foreign)),
        unauthorized(Some(foreign)).data(tenant(current, true)),
        unauthorized(Some(foreign)).data(tenant(foreign, false)),
        unauthorized(None).data(tenant(current, true)),
    ] {
        let result = schema.execute(request).await;
        assert_eq!(result.errors.len(), 1, "{result:?}");
    }
    let unsubscribe = |id| {
        Request::new(
            r#"mutation Unsubscribe($id: UUID!) {
                newsletterUnsubscribe(id: $id)
            }"#,
        )
        .variables(Variables::from_json(json!({"id": id})))
        .data(tenant(current, true))
    };
    assert_eq!(schema.execute(unsubscribe(own.id)).await.errors.len(), 1);

    let auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: current,
        permissions: vec![Permission::NEWSLETTER_READ, Permission::NEWSLETTER_LIST],
        client_id: None,
        scopes: vec![],
        grant_type: "session".into(),
    };
    let mut operator = auth.clone();
    operator.permissions.push(Permission::NEWSLETTER_UPDATE);
    assert_eq!(
        schema
            .execute(unsubscribe(other.id).data(operator.clone()))
            .await
            .errors
            .len(),
        1
    );
    assert_eq!(
        service.get(foreign_storage, other.id).await.unwrap().status,
        SubscriberStatus::Pending
    );
    let read = |id, requested| {
        Request::new(
            r#"query Read($id: UUID!, $tenant: UUID) {
        newsletterSubscriber(id: $id, tenantId: $tenant) { email }
    }"#,
        )
        .variables(Variables::from_json(json!({"id": id, "tenant": requested})))
        .data(tenant(current, true))
        .data(auth.clone())
    };
    let response = schema.execute(read(own.id, None)).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["newsletterSubscriber"]["email"],
        owner_email
    );
    for request in [read(other.id, None), read(other.id, Some(foreign))] {
        let response = schema.execute(request).await;
        assert_eq!(response.errors.len(), 1);
        assert!(!response.errors[0].message.contains(foreign_email));
    }

    let listing = schema
        .execute(
            Request::new("{ newsletterSubscribers { total items { email } } }")
                .data(tenant(current, true))
                .data(auth.clone()),
        )
        .await;
    assert!(listing.errors.is_empty(), "{:?}", listing.errors);
    let data = listing.data.into_json().unwrap();
    assert_eq!(data["newsletterSubscribers"]["total"], 1);
    assert_eq!(
        data["newsletterSubscribers"]["items"][0]["email"],
        owner_email
    );

    use crate::entities::subscriber;
    use sea_orm::{ActiveModelTrait, EntityTrait, Set};
    let own_row = subscriber::Entity::find_by_id(own.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let digest = own_row.confirm_token.as_deref().unwrap();
    assert_eq!(digest.len(), 64);
    assert_ne!(digest, own_token);

    // A token issued by another subscription in this tenant still cannot
    // confirm the requested ID, and an expired token never changes state.
    let (expired, expired_token) = service
        .start_subscription(
            local_storage,
            SubscribeInput {
                email: "expired@example.test".into(),
                name: None,
                locale: None,
            },
        )
        .await
        .unwrap();
    let expired_row = subscriber::Entity::find_by_id(expired.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut expired_row: subscriber::ActiveModel = expired_row.into();
    expired_row.subscribed_at =
        Set((chrono::Utc::now() - chrono::Duration::hours(25)).fixed_offset());
    expired_row.update(&db).await.unwrap();
    let request = |id, token: &str| {
        Request::new(confirm)
            .variables(Variables::from_json(json!({"id": id, "token": token})))
            .data(tenant(current, true))
    };
    for (id, token) in [
        (expired.id, expired_token.as_str()),
        (own.id, expired_token.as_str()),
        (own.id, "malformed"),
    ] {
        let denied = schema.execute(request(id, token)).await;
        assert_eq!(denied.errors.len(), 1);
        assert_eq!(
            denied.errors[0].message,
            "Subscription confirmation is invalid or expired"
        );
    }

    let (first, second) = tokio::join!(
        schema.execute(request(own.id, &own_token)),
        schema.execute(request(own.id, &own_token)),
    );
    assert_eq!(
        first.errors.is_empty() as u8 + second.errors.is_empty() as u8,
        1
    );
    let used = subscriber::Entity::find_by_id(own.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert!(used.confirm_token.is_none());
    assert_eq!(
        service.get(local_storage, own.id).await.unwrap().status,
        SubscriberStatus::Active
    );
    assert_eq!(
        service.get(local_storage, expired.id).await.unwrap().status,
        SubscriberStatus::Pending
    );

    let local_duplicate = service
        .subscribe(
            local_storage,
            SubscribeInput {
                email: owner_email.to_ascii_uppercase(),
                name: None,
                locale: None,
            },
        )
        .await;
    assert!(matches!(
        local_duplicate,
        Err(crate::NewsletterError::DuplicateSubscriber(_))
    ));

    let mut foreign_auth = auth.clone();
    foreign_auth.tenant_id = foreign;
    foreign_auth.user_id = Uuid::new_v4();
    let foreign_listing = || {
        Request::new("{ newsletterSubscribers { total items { email } } }")
            .data(tenant(foreign, true))
            .data(foreign_auth.clone())
    };
    let before = schema.execute(foreign_listing()).await;
    assert!(before.errors.is_empty());

    *policy.blocked.lock().unwrap() = Some(current);
    let denied = schema.execute(read(own.id, None)).await;
    assert_eq!(denied.errors.len(), 1);
    assert!(
        denied.errors[0]
            .message
            .contains("Module 'newsletter' is not enabled")
    );
    assert_eq!(
        schema
            .execute(unsubscribe(own.id).data(operator.clone()))
            .await
            .errors
            .len(),
        1
    );
    let after = schema.execute(foreign_listing()).await;
    assert!(after.errors.is_empty(), "{:?}", after.errors);
    assert_eq!(before.data, after.data);

    *policy.blocked.lock().unwrap() = None;
    let unsubscribed = schema.execute(unsubscribe(own.id).data(operator)).await;
    assert!(unsubscribed.errors.is_empty(), "{:?}", unsubscribed.errors);
    assert_eq!(
        service.get(local_storage, own.id).await.unwrap().status,
        SubscriberStatus::Unsubscribed
    );
    assert_eq!(
        service.get(foreign_storage, other.id).await.unwrap().status,
        SubscriberStatus::Pending
    );

    use crate::dto::SubscriberListQuery;
    let search = service
        .list(
            local_storage,
            SubscriberListQuery {
                search: Some(format!("{}🦀", "a".repeat(254))),
                status: None,
                page: Some(1),
                per_page: Some(25),
            },
        )
        .await
        .unwrap();
    assert!(search.items.is_empty());
    let overflow = service
        .list(
            local_storage,
            SubscriberListQuery {
                search: None,
                status: None,
                page: Some(u64::MAX),
                per_page: Some(100),
            },
        )
        .await;
    assert!(matches!(
        overflow,
        Err(crate::NewsletterError::Validation(_))
    ));

    use crate::entities::subscription;
    let tx = db.begin().await.unwrap();
    let segment = Uuid::new_v4();
    for (storage, subscriber_id) in [(local_storage, own.id), (foreign_storage, other.id)] {
        storage
            .insert_on::<subscription::Entity>(
                &tx,
                [subscription::Model {
                    id: Uuid::now_v7(),
                    subscriber_id,
                    segment_id: segment,
                    subscribed_at: chrono::Utc::now().into(),
                    unsubscribed_at: None,
                }],
            )
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    assert!(matches!(
        service.delete(local_storage, other.id).await,
        Err(crate::NewsletterError::NotFound(_))
    ));
    service.delete(local_storage, own.id).await.unwrap();
    assert!(
        local_storage
            .rows::<subscription::Entity>()
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    let surviving_link = foreign_storage
        .rows::<subscription::Entity>()
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(surviving_link.subscriber_id, other.id);
    assert_eq!(
        service.get(foreign_storage, other.id).await.unwrap().status,
        SubscriberStatus::Pending
    );
}

use rustok_core::module::{ModuleKind, RusToKModule};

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
async fn newsletter_service_nil_uuid_guards() {
    use crate::dto::{CreateCampaignInput, SubscribeInput};
    use crate::services::{CampaignService, SubscriberService};
    use sea_orm::Database;
    use uuid::Uuid;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    let subscriber_service = SubscriberService::new(db.clone());
    let campaign_service = CampaignService::new(db);

    let err = subscriber_service
        .subscribe(
            Uuid::nil(),
            SubscribeInput {
                email: "test@example.com".to_string(),
                name: None,
                locale: None,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Tenant ID must not be nil"));

    let err = subscriber_service
        .subscribe(
            Uuid::new_v4(),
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
        .confirm(Uuid::nil(), Uuid::new_v4())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Tenant ID must not be nil"));

    let err = subscriber_service
        .confirm(Uuid::new_v4(), Uuid::nil())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Subscriber ID must not be nil"));

    let err = campaign_service
        .create(
            Uuid::nil(),
            CreateCampaignInput {
                title: "Title".to_string(),
                subject: "Subject".to_string(),
                preheader: None,
                content_sources: vec![],
                segment_id: None,
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Tenant ID must not be nil"));

    let err = campaign_service
        .create(
            Uuid::new_v4(),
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

    let err = campaign_service
        .schedule(
            Uuid::nil(),
            Uuid::new_v4(),
            crate::dto::ScheduleCampaignInput {
                scheduled_at: chrono::Utc::now(),
            },
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Tenant ID must not be nil"));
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
    use std::sync::Arc;
    use uuid::Uuid;

    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::migrations::CreateNewsletterTables
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant_id = Uuid::new_v4();
    let schema = Schema::build(NewsletterQuery, NewsletterMutation, EmptySubscription)
        .data(Arc::new(NewsletterGraphqlRuntimeData::new(db.clone())))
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
    let saved = service.get(tenant_id, id).await.unwrap();
    assert_eq!(saved.title, "Original");
    assert_eq!(saved.content_sources, ["fixture-new", "blog"]);

    use sea_orm::{ActiveModelTrait, EntityTrait, Set};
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
        service.get(tenant_id, id).await.unwrap().status,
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
            .get(tenant_id, id)
            .await
            .unwrap()
            .content_sources
            .is_empty()
    );
    let scheduled = schema.execute(schedule_once()).await;
    assert!(scheduled.errors.is_empty(), "{:?}", scheduled.errors);
    assert_eq!(
        service.get(tenant_id, id).await.unwrap().status,
        crate::CampaignStatus::Scheduled
    );
}

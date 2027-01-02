#![recursion_limit = "512"]

#[path = "support/forum_public_settings.rs"]
mod forum_public_settings;
#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use rustok_api::{PortActor, PortContext, PortError};
use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateReplyInput, CreateTopicInput,
    ForumAudienceConstraints, ForumAudienceFacts, ForumAudienceFactsPort,
    ForumAudienceFactsRequest, ForumCategoryAudiencePolicyService, ForumError, ForumModule,
    ForumReadModelService, ForumReplyAudienceReadService, ForumSettingsProviders,
    ForumStorefrontReadStateService, ForumTopicAudienceListService,
    ForumTopicAudiencePolicyService, ForumTopicAudienceReadService, ForumTopicMergeService,
    ListRepliesFilter, ListTopicsFilter, MergeForumTopicInput, ModerationService, ReplyCursorQuery,
    ReplyService, SetForumCategoryAudiencePolicyInput, SetForumTopicAudiencePolicyInput,
    TopicService, TopicUnreadCursorQuery, UpdateReplyInput, UpdateTopicInput,
};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, Statement};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

fn default_public_settings() -> ForumSettingsProviders {
    ForumSettingsProviders::default()
        .with_static_reader(forum_public_settings::default_settings_reader())
}

#[derive(Clone)]
struct RecordingFactsPort {
    low_trust_user_id: Uuid,
    requests: Arc<Mutex<Vec<ForumAudienceFactsRequest>>>,
}

#[async_trait]
impl ForumAudienceFactsPort for RecordingFactsPort {
    async fn resolve_forum_audience_facts(
        &self,
        _context: PortContext,
        request: ForumAudienceFactsRequest,
    ) -> Result<ForumAudienceFacts, PortError> {
        self.requests
            .lock()
            .expect("facts request record should lock")
            .push(request.clone());
        Ok(ForumAudienceFacts {
            tenant_id: request.tenant_id,
            user_id: request.user_id,
            trust_level: request.include_trust_level.then_some(
                if request.user_id == self.low_trust_user_id {
                    1
                } else {
                    8
                },
            ),
            channel_memberships: Vec::new(),
            group_memberships: Vec::new(),
        })
    }
}

async fn setup() -> (DatabaseConnection, TransactionalEventBus) {
    let database_url = format!(
        "sqlite:file:forum_topic_audience_exact_read_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("exact topic audience read SQLite database should connect");

    db.execute_unprepared(
        r#"
        CREATE TABLE users (
            id TEXT NOT NULL PRIMARY KEY,
            tenant_id TEXT NOT NULL
        )
        "#,
    )
    .await
    .expect("SQLite platform user fixture should be created");

    let schema = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("outbox migration should apply");
    }
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("taxonomy migration should apply");
    }
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS users (
            id TEXT NOT NULL PRIMARY KEY,
            tenant_id TEXT NOT NULL
        );",
    )
    .await
    .expect("users table fixture should apply");
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .expect("Flex generation prerequisite");
    for migration in ForumModule.migrations() {
        migration
            .up(&schema)
            .await
            .expect("forum migration should apply");
    }

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus)
}

async fn insert_user(db: &DatabaseConnection, tenant_id: Uuid, user_id: Uuid) {
    db.execute_raw(Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Sqlite,
        "INSERT INTO users (id, tenant_id) VALUES (?1, ?2)",
        vec![user_id.into(), tenant_id.into()],
    ))
    .await
    .expect("platform user fixture should insert");
}

async fn create_category(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    security: SecurityContext,
    slug: &str,
    parent_id: Option<Uuid>,
) -> Uuid {
    CategoryService::new(db.clone())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            security,
            CreateCategoryInput {
                locale: "en".into(),
                name: slug.replace('-', " "),
                slug: slug.into(),
                description: None,
                icon: None,
                color: None,
                parent_id,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created")
        .id
}

fn read_context(
    tenant_id: Uuid,
    user_id: Uuid,
    channel: Option<&str>,
    correlation: &str,
) -> PortContext {
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user(user_id.to_string()),
        "en",
        correlation,
    )
    .with_deadline(Duration::from_secs(1));
    if let Some(channel) = channel {
        context = context.with_channel(channel.to_string());
    }
    context
}

#[tokio::test]
async fn exact_topic_read_enforces_inherited_and_topic_audience_before_hydration() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let foreign_tenant_id = Uuid::new_v4();
    let admin_user_id = Uuid::new_v4();
    let allowed_user_id = Uuid::new_v4();
    let low_trust_user_id = Uuid::new_v4();
    let explicitly_denied_user_id = Uuid::new_v4();

    for user_id in [
        admin_user_id,
        allowed_user_id,
        low_trust_user_id,
        explicitly_denied_user_id,
    ] {
        insert_user(&db, tenant_id, user_id).await;
    }

    let admin = SecurityContext::new(UserRole::Admin, Some(admin_user_id));
    let root = create_category(&db, tenant_id, admin.clone(), "members", None).await;
    let child = create_category(&db, tenant_id, admin.clone(), "trusted", Some(root)).await;
    let topic_id = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: child,
                title: "Exact audience read".into(),
                slug: Some("exact-audience-read".into()),
                body: rustok_api::RichTextDocument::single_paragraph(
                    "Exact audience owner fixture",
                ),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: Some(vec!["web".into()]),
            },
        )
        .await
        .expect("topic should be created")
        .id;

    let category_policy = ForumCategoryAudiencePolicyService::new(db.clone());
    category_policy
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            root,
            admin.clone(),
            SetForumCategoryAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    roles_any: vec![UserRole::Customer],
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("root role layer should persist");
    category_policy
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            child,
            admin.clone(),
            SetForumCategoryAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(5),
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("child trust layer should persist");
    ForumTopicAudiencePolicyService::new(db.clone())
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic_id,
            admin,
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    deny_user_ids: vec![explicitly_denied_user_id],
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("topic deny layer should persist");

    let requests = Arc::new(Mutex::new(Vec::new()));
    let service = ForumTopicAudienceReadService::with_audience_facts(
        db.clone(),
        event_bus.clone(),
        Arc::new(RecordingFactsPort {
            low_trust_user_id,
            requests: requests.clone(),
        }),
    )
    .with_settings_providers(default_public_settings());

    assert!(
        service
            .get_public_storefront_visible_with_locale_fallback(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic_id,
                "en",
                Some("en"),
                Some("web"),
            )
            .await
            .expect("public denied topic should resolve as absent")
            .is_none()
    );
    assert!(
        requests
            .lock()
            .expect("facts request record should lock")
            .is_empty(),
        "public rejection must not call optional owner facts"
    );

    let allowed_security = SecurityContext::new(UserRole::Customer, Some(allowed_user_id));
    let allowed = service
        .get_authenticated_storefront_visible_with_audience_context(
            storage,
            allowed_security.clone(),
            read_context(tenant_id, allowed_user_id, Some("web"), "allowed-read"),
            topic_id,
            Some("en"),
        )
        .await
        .expect("trusted exact read should resolve")
        .expect("trusted exact read should hydrate the topic");
    assert_eq!(allowed.id, topic_id);
    assert_eq!(allowed.effective_locale, "en");
    assert_eq!(
        requests
            .lock()
            .expect("facts request record should lock")
            .as_slice(),
        &[ForumAudienceFactsRequest {
            tenant_id,
            user_id: allowed_user_id,
            include_trust_level: true,
            channel_slugs: Vec::new(),
            group_ids: Vec::new(),
        }]
    );

    assert!(
        service
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                SecurityContext::new(UserRole::Customer, Some(low_trust_user_id)),
                read_context(tenant_id, low_trust_user_id, Some("web"), "low-trust-read"),
                topic_id,
                Some("en"),
            )
            .await
            .expect("low-trust exact read should resolve as absent")
            .is_none()
    );
    assert!(
        service
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                SecurityContext::new(UserRole::Customer, Some(explicitly_denied_user_id)),
                read_context(
                    tenant_id,
                    explicitly_denied_user_id,
                    Some("web"),
                    "explicit-deny-read",
                ),
                topic_id,
                Some("en"),
            )
            .await
            .expect("explicitly denied exact read should resolve as absent")
            .is_none()
    );

    let calls_before_base_rejection = requests
        .lock()
        .expect("facts request record should lock")
        .len();
    assert!(
        service
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                allowed_security.clone(),
                read_context(tenant_id, allowed_user_id, None, "route-channel-miss"),
                topic_id,
                Some("en"),
            )
            .await
            .expect("route-channel miss should resolve as absent")
            .is_none()
    );
    assert_eq!(
        requests
            .lock()
            .expect("facts request record should lock")
            .len(),
        calls_before_base_rejection,
        "base route visibility must reject before richer owner facts"
    );

    assert!(matches!(
        ForumTopicAudienceReadService::new(db.clone(), event_bus)
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                allowed_security.clone(),
                read_context(tenant_id, allowed_user_id, Some("web"), "missing-provider"),
                topic_id,
                Some("en"),
            )
            .await,
        Err(ForumError::CapabilityUnavailable { .. })
    ));

    let calls_before_context_rejection = requests
        .lock()
        .expect("facts request record should lock")
        .len();
    assert!(matches!(
        service
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                allowed_security.clone(),
                read_context(
                    foreign_tenant_id,
                    allowed_user_id,
                    Some("web"),
                    "foreign-tenant-context",
                ),
                topic_id,
                Some("en"),
            )
            .await,
        Err(ForumError::Validation(message)) if message.contains("tenant does not match")
    ));
    assert!(matches!(
        service
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                allowed_security,
                read_context(
                    tenant_id,
                    Uuid::new_v4(),
                    Some("web"),
                    "foreign-actor-context",
                ),
                topic_id,
                Some("en"),
            )
            .await,
        Err(ForumError::Validation(message)) if message.contains("actor does not match")
    ));
    assert_eq!(
        requests
            .lock()
            .expect("facts request record should lock")
            .len(),
        calls_before_context_rejection,
        "invalid exact context must fail before optional facts access"
    );

    assert!(
        service
            .get_authenticated_storefront_visible_with_audience_context(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                SecurityContext::new(UserRole::Customer, Some(allowed_user_id)),
                read_context(tenant_id, allowed_user_id, Some("web"), "missing-topic"),
                Uuid::new_v4(),
                Some("en"),
            )
            .await
            .expect("missing topic should resolve as absent")
            .is_none()
    );
}

struct ClosedGraphqlForumSettings;

#[async_trait]
impl rustok_api::StaticModuleSettingsReader for ClosedGraphqlForumSettings {
    async fn settings(
        &self,
        _tenant: Uuid,
        slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, PortError> {
        assert_eq!(slug, "forum");
        Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
            enabled: Some(true),
            settings: serde_json::json!({"allow_anonymous_reading": false}),
        }))
    }
}

#[tokio::test]
async fn graphql_storefront_list_uses_guest_gate_but_keeps_authorized_viewer_readable() {
    use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
    use rustok_api::{
        AuthContext, HostRuntimeContext, Permission, SharedStaticModuleSettingsReader,
        TenantContext, graphql::GraphqlRuntimeInputs,
    };
    use rustok_forum::{ForumQuery, graphql::attach_schema_data};

    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    insert_user(&db, tenant_id, admin_id).await;
    insert_user(&db, tenant_id, reader_id).await;
    // The actual selected Taxonomy owner must persist the route and hierarchy,
    // not the standalone no-op adapter used by unrelated read-only fixtures.
    let category_id = CategoryService::new(db.clone())
        .with_taxonomy_port(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            SecurityContext::new(UserRole::Admin, Some(admin_id)),
            CreateCategoryInput {
                locale: "en".into(),
                name: "open".into(),
                slug: "open".into(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("selected owner category")
        .id;
    let topic_id = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            SecurityContext::new(UserRole::Admin, Some(admin_id)),
            CreateTopicInput {
                locale: "en".into(),
                category_id,
                title: "Reading still works".into(),
                slug: Some("reading-still-works".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Safe for signed-in readers"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await
        .expect("fixture topic")
        .id;
    db.execute_unprepared(&format!(
        "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT NOT NULL, module_slug TEXT NOT NULL, enabled INTEGER NOT NULL); \
         INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES ('{tenant_id}', 'forum', 1);"
    )).await.expect("module enablement fixture");

    let settings_reader = Arc::new(ClosedGraphqlForumSettings);
    let host = HostRuntimeContext::new(db.clone())
        .with_shared_value(rustok_distribution::in_process_forum_taxonomy_port(
            db.clone(),
        ))
        .with_shared_value(SharedStaticModuleSettingsReader(settings_reader));
    let runtime = attach_schema_data(&GraphqlRuntimeInputs::new(host)).expect("GraphQL runtime");
    let schema = Schema::build(ForumQuery::default(), EmptyMutation, EmptySubscription)
        .data(db)
        .data(event_bus)
        .data(TenantContext {
            id: tenant_id,
            name: "Forum test".into(),
            slug: "forum-test".into(),
            domain: None,
            settings: serde_json::json!({}),
            default_locale: "en".into(),
            is_active: true,
        })
        .data(runtime)
        .finish();
    let query = "{ forumStorefrontAudienceTopics(locale: \"en\", perPage: 10) { items { id title } nextCursor } }";
    let guest = schema.execute(query).await;
    assert!(guest.errors.is_empty(), "guest errors: {:?}", guest.errors);
    assert_eq!(
        guest.data.into_json().unwrap()["forumStorefrontAudienceTopics"]["items"],
        serde_json::json!([])
    );

    let user = AuthContext {
        user_id: reader_id,
        session_id: Uuid::new_v4(),
        tenant_id,
        permissions: vec![
            Permission::FORUM_TOPICS_LIST,
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_CATEGORIES_LIST,
            Permission::FORUM_CATEGORIES_READ,
        ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "user".into(),
    };
    let authorized = schema.execute(Request::new(query).data(user.clone())).await;
    assert!(
        authorized.errors.is_empty(),
        "authorized errors: {:?}",
        authorized.errors
    );
    let data = authorized.data.into_json().unwrap();
    assert_eq!(
        data["forumStorefrontAudienceTopics"]["items"][0]["id"],
        topic_id.to_string()
    );
    assert_eq!(
        data["forumStorefrontAudienceTopics"]["items"][0]["title"],
        "Reading still works"
    );

    // The category route also hides itself from guests before route lookup, but
    // authenticated users keep their own RBAC/audience check.
    let category_route = "{ forumStorefrontCategoryRoute(locale: \"en\", slug: \"open\") { canonical { categoryId } } }";
    let guest_route = schema.execute(category_route).await;
    assert!(
        guest_route.errors.is_empty(),
        "guest route errors: {:?}",
        guest_route.errors
    );
    assert_eq!(
        guest_route.data.into_json().unwrap()["forumStorefrontCategoryRoute"],
        serde_json::Value::Null
    );
    let authorized_route = schema
        .execute(Request::new(category_route).data(user.clone()))
        .await;
    assert!(
        authorized_route.errors.is_empty(),
        "authorized route errors: {:?}",
        authorized_route.errors
    );
    assert_eq!(
        authorized_route.data.into_json().unwrap()["forumStorefrontCategoryRoute"]["canonical"]["categoryId"],
        category_id.to_string()
    );

    let short_id = rustok_forum::ForumTopicRouteService::short_identity(topic_id);
    let topic_route = format!(
        "{{ forumStorefrontTopicRoute(locale: \"en\", shortId: \"{short_id}\", slug: \"reading-still-works\") {{ canonical {{ topicId }} }} }}"
    );
    let guest_route = schema.execute(topic_route.as_str()).await;
    assert!(
        guest_route.errors.is_empty(),
        "guest topic route errors: {:?}",
        guest_route.errors
    );
    assert_eq!(
        guest_route.data.into_json().unwrap()["forumStorefrontTopicRoute"],
        serde_json::Value::Null
    );
    let authorized_route = schema
        .execute(Request::new(topic_route).data(user.clone()))
        .await;
    assert!(
        authorized_route.errors.is_empty(),
        "authorized topic route errors: {:?}",
        authorized_route.errors
    );
    assert_eq!(
        authorized_route.data.into_json().unwrap()["forumStorefrontTopicRoute"]["canonical"]["topicId"],
        topic_id.to_string()
    );
}

// The owner facts capability is awaited after the persisted policy has been
// read. Mutate the owner in that exact gap instead of relying on sleeps.
enum ReadRace {
    Close,
    Revoke,
    MergeInto(Uuid),
}

struct RacingFactsPort {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    admin: SecurityContext,
    topic_id: Uuid,
    action: Mutex<Option<ReadRace>>,
}

#[async_trait]
impl ForumAudienceFactsPort for RacingFactsPort {
    async fn resolve_forum_audience_facts(
        &self,
        _context: PortContext,
        request: ForumAudienceFactsRequest,
    ) -> Result<ForumAudienceFacts, PortError> {
        let action = self.action.lock().expect("race action lock").take();
        match action {
            Some(ReadRace::Close) => {
                ModerationService::new(self.db.clone(), self.event_bus.clone())
                    .close_topic(
                        rustok_api::StorageScope::try_from(request.tenant_id)
                            .expect("fixture storage"),
                        self.topic_id,
                        self.admin.clone(),
                    )
                    .await
                    .expect("close during admission");
            }
            Some(ReadRace::Revoke) => {
                ForumTopicAudiencePolicyService::new(self.db.clone())
                    .set(
                        rustok_api::StorageScope::try_from(request.tenant_id)
                            .expect("fixture storage"),
                        self.topic_id,
                        self.admin.clone(),
                        SetForumTopicAudiencePolicyInput {
                            constraints: ForumAudienceConstraints {
                                deny_user_ids: vec![request.user_id],
                                ..ForumAudienceConstraints::default()
                            },
                        },
                    )
                    .await
                    .expect("revoke during admission");
            }
            Some(ReadRace::MergeInto(target)) => {
                ForumTopicMergeService::new(
                    self.db.clone(),
                    self.event_bus.clone(),
                    rustok_api::StorageScope::try_from(request.tenant_id).expect("fixture storage"),
                )
                .merge_topic(
                    target,
                    self.admin.clone(),
                    MergeForumTopicInput {
                        operation_id: Uuid::new_v4(),
                        source_topic_id: self.topic_id,
                        reason: "Concurrent merge during exact admission".into(),
                    },
                )
                .await
                .expect("merge during admission");
                ForumTopicAudiencePolicyService::new(self.db.clone())
                    .set(
                        rustok_api::StorageScope::try_from(request.tenant_id)
                            .expect("fixture storage"),
                        target,
                        self.admin.clone(),
                        SetForumTopicAudiencePolicyInput {
                            constraints: ForumAudienceConstraints {
                                deny_user_ids: vec![request.user_id],
                                ..ForumAudienceConstraints::default()
                            },
                        },
                    )
                    .await
                    .expect("narrow canonical topic after merge");
            }
            None => {}
        }
        Ok(ForumAudienceFacts {
            tenant_id: request.tenant_id,
            user_id: request.user_id,
            trust_level: request.include_trust_level.then_some(8),
            channel_memberships: Vec::new(),
            group_memberships: Vec::new(),
        })
    }
}

#[tokio::test]
async fn selected_topic_read_rejects_close_policy_revocation_and_canonical_change() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let admin_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    for user in [admin_id, reader_id] {
        insert_user(&db, tenant_id, user).await;
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let reader = SecurityContext::new(UserRole::Customer, Some(reader_id));
    let category = create_category(&db, tenant_id, admin.clone(), "race-category", None).await;
    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let mut ids = Vec::new();
    for slug in ["race-close", "race-revoke", "race-source", "race-target"] {
        ids.push(
            topics
                .create(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                    admin.clone(),
                    CreateTopicInput {
                        locale: "en".into(),
                        category_id: category,
                        title: slug.replace('-', " "),
                        slug: Some(slug.into()),
                        body: rustok_api::RichTextDocument::single_paragraph(
                            "Exact read race fixture",
                        ),
                        metadata: serde_json::json!({}),
                        tags: Vec::new(),
                        channel_slugs: None,
                    },
                )
                .await
                .expect("topic fixture")
                .id,
        );
    }
    ForumCategoryAudiencePolicyService::new(db.clone())
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            category,
            admin.clone(),
            SetForumCategoryAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(5),
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("trust policy fixture");

    for (topic_id, action, owner_read) in [
        (ids[0], ReadRace::Close, false),
        (ids[1], ReadRace::Revoke, false),
        (ids[2], ReadRace::MergeInto(ids[3]), true),
    ] {
        let port = Arc::new(RacingFactsPort {
            db: db.clone(),
            event_bus: event_bus.clone(),
            admin: admin.clone(),
            topic_id,
            action: Mutex::new(Some(action)),
        });
        let service = ForumTopicAudienceReadService::with_audience_facts(
            db.clone(),
            event_bus.clone(),
            port.clone(),
        )
        .with_settings_providers(default_public_settings());
        let context = read_context(tenant_id, reader_id, None, "exact-read-race")
            .with_deadline(Duration::from_secs(30));
        if owner_read {
            assert!(matches!(
                service.get_authenticated_owner_visible_with_audience_context(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), reader.clone(), context, topic_id, Some("en"),
                ).await,
                Err(ForumError::TopicNotFound(id)) if id == topic_id
            ));
        } else {
            assert!(
                service
                    .get_authenticated_storefront_visible_with_audience_context(
                        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                        reader.clone(),
                        context,
                        topic_id,
                        Some("en"),
                    )
                    .await
                    .expect("changed admission must be absent")
                    .is_none()
            );
        }
        assert!(
            port.action.lock().unwrap().is_none(),
            "race must actually execute"
        );
    }
}

// Exercise each authenticated reply transport shape against a deterministic
// parent revocation in the awaited facts provider. The reply row itself stays
// unchanged, so checking only the returned reply identity cannot catch this.
#[tokio::test]
async fn reply_reads_discard_parent_revocation_and_page_cursor() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let admin_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    for user in [admin_id, reader_id] {
        insert_user(&db, tenant_id, user).await;
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let reader = SecurityContext::new(UserRole::Customer, Some(reader_id));
    let category =
        create_category(&db, tenant_id, admin.clone(), "reply-race-category", None).await;
    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let replies = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    for operation in 0..5 {
        let slug = format!("reply-race-{operation}");
        let topic = topics
            .create(
                storage,
                admin.clone(),
                CreateTopicInput {
                    locale: "en".into(),
                    category_id: category,
                    title: slug.clone(),
                    slug: Some(slug),
                    body: rustok_api::RichTextDocument::single_paragraph("Parent race fixture"),
                    metadata: serde_json::json!({}),
                    tags: Vec::new(),
                    channel_slugs: None,
                },
            )
            .await
            .expect("topic fixture");
        let mut reply_ids = Vec::new();
        for index in 0..2 {
            reply_ids.push(
                replies
                    .create(
                        storage,
                        admin.clone(),
                        topic.id,
                        CreateReplyInput {
                            locale: "en".into(),
                            content: rustok_api::RichTextDocument::single_paragraph(format!(
                                "Reply fixture {index}"
                            )),
                            parent_reply_id: None,
                        },
                    )
                    .await
                    .expect("reply fixture")
                    .id,
            );
        }
        ForumTopicAudiencePolicyService::new(db.clone())
            .set(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic.id,
                admin.clone(),
                SetForumTopicAudiencePolicyInput {
                    constraints: ForumAudienceConstraints {
                        minimum_trust_level: Some(5),
                        ..ForumAudienceConstraints::default()
                    },
                },
            )
            .await
            .expect("trust policy fixture");

        let port = Arc::new(RacingFactsPort {
            db: db.clone(),
            event_bus: event_bus.clone(),
            admin: admin.clone(),
            topic_id: topic.id,
            action: Mutex::new(Some(ReadRace::Revoke)),
        });
        let service = ForumReplyAudienceReadService::with_audience_facts(
            db.clone(),
            event_bus.clone(),
            port.clone(),
        )
        .with_settings_providers(default_public_settings());
        let context = read_context(tenant_id, reader_id, None, "reply-read-race")
            .with_deadline(Duration::from_secs(30));
        let filter = ListRepliesFilter {
            per_page: 1,
            ..Default::default()
        };
        match operation {
            0 => assert!(matches!(
                service.get_authenticated_owner_visible_with_audience_context(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), reader.clone(), context, reply_ids[0], Some("en"),
                ).await,
                Err(ForumError::ReplyNotFound(id)) if id == reply_ids[0]
            )),
            1 => assert!(
                service
                    .get_authenticated_storefront_visible_with_audience_context(
                        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                        reader.clone(),
                        context,
                        reply_ids[0],
                        Some("en"),
                        None,
                    )
                    .await
                    .expect("revoked storefront reply must be absent")
                    .is_none()
            ),
            2 => assert!(matches!(
                service.list_authenticated_owner_visible_with_audience_context(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), reader.clone(), context, topic.id, filter, Some("en"),
                ).await,
                Err(ForumError::TopicNotFound(id)) if id == topic.id
            )),
            3 => assert!(matches!(
                service.list_response_authenticated_owner_visible_with_audience_context(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), reader.clone(), context, topic.id, filter, Some("en"), None,
                ).await,
                Err(ForumError::TopicNotFound(id)) if id == topic.id
            )),
            _ => {
                let page = service
                    .list_authenticated_storefront_visible_with_audience_context(
                        storage,
                        reader.clone(),
                        context,
                        topic.id,
                        filter,
                        Some("en"),
                        None,
                    )
                    .await
                    .expect("revoked storefront page must be absent");
                assert!(page.items.is_empty());
                assert!(page.next_cursor.is_none());
            }
        }
        assert!(
            port.action.lock().unwrap().is_none(),
            "race must actually execute"
        );
    }
}

// Both changed and empty author edits must respect the current audience;
// Update:All remains a distinct operator capability.
#[tokio::test]
async fn author_edits_require_current_parent_audience_even_without_new_content() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let admin_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    for user in [admin_id, author_id] {
        insert_user(&db, tenant_id, user).await;
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let author = SecurityContext::new(UserRole::Customer, Some(author_id));
    let category = create_category(&db, tenant_id, admin.clone(), "edit-audience", None).await;
    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let replies = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let topic = topics
        .create(
            storage,
            author.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category,
                title: "Author edit fixture".into(),
                slug: Some("author-edit-fixture".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Original topic body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await
        .expect("author topic");
    let reply = replies
        .create(
            storage,
            author.clone(),
            topic.id,
            CreateReplyInput {
                locale: "en".into(),
                content: rustok_api::RichTextDocument::single_paragraph("Original reply body"),
                parent_reply_id: None,
            },
        )
        .await
        .expect("author reply");
    let topic_edit = || UpdateTopicInput {
        locale: "en".into(),
        title: None,
        body: Some(rustok_api::RichTextDocument::single_paragraph(
            "Edited topic body",
        )),
        metadata: None,
        tags: None,
        channel_slugs: None,
    };
    let reply_edit = || UpdateReplyInput {
        locale: "en".into(),
        content: Some(rustok_api::RichTextDocument::single_paragraph(
            "Edited reply body",
        )),
    };
    let empty_reply_edit = || UpdateReplyInput {
        locale: "en".into(),
        content: None,
    };
    assert_eq!(
        replies
            .update(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                reply.id,
                author.clone(),
                empty_reply_edit()
            )
            .await
            .expect("admitted empty update")
            .content_plain_text,
        "Original reply body",
    );

    let policies = ForumTopicAudiencePolicyService::new(db.clone());
    policies
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    deny_user_ids: vec![author_id],
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("revoke author audience");
    assert!(matches!(
        topics.update(rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), topic.id, author.clone(), topic_edit()).await,
        Err(ForumError::TopicNotFound(id)) if id == topic.id
    ));
    assert!(matches!(
        replies.update(rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), reply.id, author.clone(), reply_edit()).await,
        Err(ForumError::ReplyNotFound(id)) if id == reply.id
    ));
    assert!(matches!(
        replies.update(rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), reply.id, author.clone(), empty_reply_edit()).await,
        Err(ForumError::ReplyNotFound(id)) if id == reply.id
    ));
    let unchanged = replies
        .get(storage, admin.clone(), reply.id, "en")
        .await
        .expect("operator read");
    assert_eq!(unchanged.content_plain_text, "Original reply body");

    // Clear the deny rule and require an external fact. Contextless edits
    // must not invent it, but a real, matching request may satisfy it.
    policies
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(5),
                    ..ForumAudienceConstraints::default()
                },
            },
        )
        .await
        .expect("trust policy");
    assert!(matches!(
        topics.update(rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"), topic.id, author.clone(), topic_edit()).await,
        Err(ForumError::TopicNotFound(id)) if id == topic.id
    ));
    let facts = Arc::new(RecordingFactsPort {
        low_trust_user_id: Uuid::new_v4(),
        requests: Arc::new(Mutex::new(Vec::new())),
    });
    let matching = read_context(tenant_id, author_id, None, "author-edit");
    let mismatched = read_context(tenant_id, admin_id, None, "wrong-edit-actor");
    let trusted_topics =
        TopicService::with_audience_facts(db.clone(), event_bus.clone(), facts.clone())
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    assert!(matches!(
        trusted_topics
            .with_quote_audience_context(mismatched)
            .update(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic.id,
                author.clone(),
                topic_edit()
            )
            .await,
        Err(ForumError::Validation(_))
    ));
    TopicService::with_audience_facts(db.clone(), event_bus.clone(), facts.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .with_quote_audience_context(matching.clone())
        .update(storage, topic.id, author.clone(), topic_edit())
        .await
        .expect("admitted author topic edit");
    ReplyService::with_audience_facts(db.clone(), event_bus.clone(), facts)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .with_quote_audience_context(matching)
        .update(storage, reply.id, author, reply_edit())
        .await
        .expect("admitted author reply edit");
    replies
        .update(storage, reply.id, admin, reply_edit())
        .await
        .expect("operator Update:All remains available");
}

#[tokio::test]
async fn reply_position_read_model_applies_parent_and_moderation_admission_before_paging() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let admin_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    for user in [admin_id, reader_id] {
        insert_user(&db, tenant_id, user).await;
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let reader = SecurityContext::new(UserRole::Customer, Some(reader_id));
    let category = create_category(&db, tenant_id, admin.clone(), "reply-projection", None).await;
    let topic = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers())
        .create(
            storage,
            admin.clone(),
            CreateTopicInput {
                locale: "en".into(),
                category_id: category,
                title: "Reply projection fixture".into(),
                slug: Some("reply-projection-fixture".into()),
                body: rustok_api::RichTextDocument::single_paragraph("Parent body"),
                metadata: serde_json::json!({}),
                tags: Vec::new(),
                channel_slugs: None,
            },
        )
        .await
        .expect("topic fixture");
    let replies = ReplyService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let mut reply_ids = Vec::new();
    for index in 0..3 {
        reply_ids.push(
            replies
                .create(
                    storage,
                    admin.clone(),
                    topic.id,
                    CreateReplyInput {
                        locale: "en".into(),
                        content: rustok_api::RichTextDocument::single_paragraph(format!(
                            "Reply {index}"
                        )),
                        parent_reply_id: None,
                    },
                )
                .await
                .expect("reply fixture")
                .id,
        );
    }
    ModerationService::new(db.clone(), event_bus.clone())
        .hide_reply(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            reply_ids[1],
            topic.id,
            admin.clone(),
        )
        .await
        .expect("hide middle reply");

    let service =
        ForumReadModelService::new(db.clone()).with_settings_providers(default_public_settings());
    let query = ReplyCursorQuery {
        limit: Some(1),
        ..Default::default()
    };
    let first = service
        .list_replies(tenant_id, reader.clone(), topic.id, query.clone())
        .await
        .expect("first visible page");
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].id, reply_ids[0]);
    assert_eq!(first.items[0].content_preview, "Reply 0");
    assert!(first.has_more);
    let next_query = ReplyCursorQuery {
        cursor: first.next_cursor.clone(),
        ..query.clone()
    };
    let second = service
        .list_replies(tenant_id, reader.clone(), topic.id, next_query.clone())
        .await
        .expect("second visible page");
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].id, reply_ids[2]);
    assert!(!second.has_more);
    assert!(second.next_cursor.is_none());

    let public = service
        .list_replies(
            tenant_id,
            SecurityContext::public_read(),
            topic.id,
            ReplyCursorQuery::default(),
        )
        .await
        .expect("public page");
    assert_eq!(
        public.items.iter().map(|item| item.id).collect::<Vec<_>>(),
        vec![reply_ids[0], reply_ids[2]]
    );
    let staff = service
        .list_replies(
            tenant_id,
            admin.clone(),
            topic.id,
            ReplyCursorQuery::default(),
        )
        .await
        .expect("moderator page");
    assert_eq!(staff.items.len(), 3);
    assert_eq!(staff.items[1].id, reply_ids[1]);
    assert_eq!(staff.items[1].status, "hidden");

    let policies = ForumTopicAudiencePolicyService::new(db.clone());
    policies
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    deny_user_ids: vec![reader_id],
                    ..Default::default()
                },
            },
        )
        .await
        .expect("revoke reader");
    assert!(matches!(
        service.list_replies(tenant_id, reader.clone(), topic.id, next_query).await,
        Err(ForumError::TopicNotFound(id)) if id == topic.id
    ));
    policies
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin,
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(5),
                    ..Default::default()
                },
            },
        )
        .await
        .expect("require external facts");
    assert!(matches!(
        service.list_replies(tenant_id, reader, topic.id, query.clone()).await,
        Err(ForumError::TopicNotFound(id)) if id == topic.id
    ));
    let denied = service
        .list_replies(tenant_id, SecurityContext::public_read(), topic.id, query)
        .await
        .expect("public denial is an empty page");
    assert!(denied.items.is_empty());
    assert!(!denied.has_more);
    assert!(denied.next_cursor.is_none());
}

#[tokio::test]
async fn topic_audience_lists_reject_revocation_during_external_fact_resolution() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let admin_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    for user in [admin_id, reader_id] {
        insert_user(&db, tenant_id, user).await;
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let reader = SecurityContext::new(UserRole::Customer, Some(reader_id));
    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    for operation in 0..4 {
        let slug = format!("list-race-{operation}");
        let category = create_category(&db, tenant_id, admin.clone(), &slug, None).await;
        let topic = topics
            .create(
                storage,
                admin.clone(),
                CreateTopicInput {
                    locale: "en".into(),
                    category_id: category,
                    title: slug.clone(),
                    slug: Some(slug),
                    body: rustok_api::RichTextDocument::single_paragraph("Audience list race"),
                    metadata: serde_json::json!({}),
                    tags: Vec::new(),
                    channel_slugs: None,
                },
            )
            .await
            .expect("topic fixture");
        ForumTopicAudiencePolicyService::new(db.clone())
            .set(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                topic.id,
                admin.clone(),
                SetForumTopicAudiencePolicyInput {
                    constraints: ForumAudienceConstraints {
                        minimum_trust_level: Some(5),
                        ..Default::default()
                    },
                },
            )
            .await
            .expect("trust policy fixture");
        let port = Arc::new(RacingFactsPort {
            db: db.clone(),
            event_bus: event_bus.clone(),
            admin: admin.clone(),
            topic_id: topic.id,
            action: Mutex::new(Some(ReadRace::Revoke)),
        });
        let service = ForumTopicAudienceListService::with_audience_facts(
            db.clone(),
            event_bus.clone(),
            port.clone(),
        )
        .with_settings_providers(default_public_settings());
        let context = read_context(tenant_id, reader_id, None, "topic-list-race")
            .with_deadline(Duration::from_secs(30));
        let filter = ListTopicsFilter {
            category_id: Some(category),
            per_page: 1,
            ..Default::default()
        };
        let error = match operation {
            0 => service
                .list_authenticated_owner_visible_with_audience_context(
                    storage,
                    reader.clone(),
                    context,
                    filter,
                    Some("en"),
                )
                .await
                .expect_err("revoked owner list must fail closed"),
            1 => service
                .list_authenticated_storefront_visible_with_audience_context(
                    storage,
                    reader.clone(),
                    context,
                    filter,
                    Some("en"),
                )
                .await
                .expect_err("revoked storefront list must fail closed"),
            _ => service
                .list_authenticated_owner_visible_with_unread_audience_context(
                    rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                    reader.clone(),
                    context,
                    TopicUnreadCursorQuery {
                        category_id: Some(category),
                        limit: Some(1),
                        unread_only: operation == 3,
                        ..Default::default()
                    },
                    Some("en"),
                )
                .await
                .expect_err("revoked unread list must fail closed"),
        };
        assert!(
            matches!(error, ForumError::Validation(message) if message.contains("changed during list read"))
        );
        assert!(
            port.action.lock().unwrap().is_none(),
            "race must actually execute"
        );
    }
}

// The third visible topic is the first batch's lookahead. Revoke the first
// selected topic when that lookahead is evaluated again in the second batch.
struct SecondCallRevokes {
    calls: std::sync::atomic::AtomicUsize,
    race: RacingFactsPort,
}

#[async_trait]
impl ForumAudienceFactsPort for SecondCallRevokes {
    async fn resolve_forum_audience_facts(
        &self,
        context: PortContext,
        request: ForumAudienceFactsRequest,
    ) -> Result<ForumAudienceFacts, PortError> {
        if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
            return Ok(ForumAudienceFacts {
                tenant_id: request.tenant_id,
                user_id: request.user_id,
                trust_level: request.include_trust_level.then_some(8),
                channel_memberships: Vec::new(),
                group_memberships: Vec::new(),
            });
        }
        self.race
            .resolve_forum_audience_facts(context, request)
            .await
    }
}

#[tokio::test]
async fn storefront_unread_scan_rechecks_topics_selected_in_earlier_batches() {
    let (db, event_bus) = setup().await;
    let tenant_id = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage");
    let admin_id = Uuid::new_v4();
    let reader_id = Uuid::new_v4();
    for user in [admin_id, reader_id] {
        insert_user(&db, tenant_id, user).await;
    }
    let admin = SecurityContext::new(UserRole::Admin, Some(admin_id));
    let reader = SecurityContext::new(UserRole::Customer, Some(reader_id));
    let category = create_category(&db, tenant_id, admin.clone(), "unread-scan-race", None).await;
    let topics = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    for slug in ["scan-one", "scan-two", "scan-three"] {
        topics
            .create(
                storage,
                admin.clone(),
                CreateTopicInput {
                    locale: "en".into(),
                    category_id: category,
                    title: slug.replace('-', " "),
                    slug: Some(slug.into()),
                    body: rustok_api::RichTextDocument::single_paragraph("Unread race fixture"),
                    metadata: serde_json::json!({}),
                    tags: Vec::new(),
                    channel_slugs: None,
                },
            )
            .await
            .expect("topic fixture");
    }
    let filter = ListTopicsFilter {
        category_id: Some(category),
        locale: Some("en".into()),
        per_page: 1,
        ..Default::default()
    };
    let ordered = topics
        .list(
            storage,
            admin.clone(),
            ListTopicsFilter {
                per_page: 10,
                ..filter.clone()
            },
        )
        .await
        .expect("ordered fixture")
        .items;
    assert_eq!(ordered.len(), 3);
    ForumStorefrontReadStateService::new(db.clone(), event_bus.clone())
        .mark_topic_read_current_visible(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            ordered[1].id,
            reader.clone(),
            "en",
            Some("en"),
            None,
        )
        .await
        .expect("middle topic is read");
    ForumTopicAudiencePolicyService::new(db.clone())
        .set(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            ordered[2].id,
            admin.clone(),
            SetForumTopicAudiencePolicyInput {
                constraints: ForumAudienceConstraints {
                    minimum_trust_level: Some(5),
                    ..Default::default()
                },
            },
        )
        .await
        .expect("lookahead requires external facts");
    let port = Arc::new(SecondCallRevokes {
        calls: std::sync::atomic::AtomicUsize::new(0),
        race: RacingFactsPort {
            db: db.clone(),
            event_bus: event_bus.clone(),
            admin,
            topic_id: ordered[0].id,
            action: Mutex::new(Some(ReadRace::Revoke)),
        },
    });
    let service = ForumStorefrontReadStateService::with_audience_facts(db, event_bus, port.clone())
        .with_settings_providers(default_public_settings());
    let result = service
        .list_topics_with_unread_audience_visible(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            reader,
            read_context(tenant_id, reader_id, None, "storefront-unread-scan-race")
                .with_deadline(Duration::from_secs(30)),
            filter,
            Some("en"),
            true,
        )
        .await;
    assert!(
        matches!(result, Err(ForumError::Validation(message)) if message.contains("changed during list read"))
    );
    assert_eq!(port.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(port.race.action.lock().unwrap().is_none());
}

#[path = "support/posting_cooldown.rs"]
mod posting_cooldown;
mod support;

use std::sync::Arc;

use flex::attached;
use rustok_core::events::TransactionalEventBus;
use rustok_core::field_schema::FieldType;
use rustok_core::{MemoryTransport, MigrationSource, SecurityContext, UserRole};
use rustok_forum::{
    CategoryService, CreateCategoryInput, CreateTopicInput, ForumError, ForumModule,
    ListTopicsFilter, TopicService, UpdateTopicInput, forum_topic,
};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection,
    DbBackend, EntityTrait, QueryFilter, Schema, Set, TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use tokio::sync::broadcast;
use uuid::Uuid;

mod topic_field_definitions_storage {
    rustok_core::define_field_definitions_entity!("topic_field_definitions");
}

async fn setup_forum_test_db() -> DatabaseConnection {
    let db_url = format!(
        "sqlite:file:forum_locale_contract_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut opts = ConnectOptions::new(db_url);
    opts.max_connections(5)
        .min_connections(1)
        .sqlx_logging(false);

    Database::connect(opts)
        .await
        .expect("failed to connect forum sqlite database")
}

async fn setup() -> (
    DatabaseConnection,
    TransactionalEventBus,
    broadcast::Receiver<rustok_events::EventEnvelope>,
    Uuid,
) {
    let db = setup_forum_test_db().await;
    db.execute_unprepared(
        "CREATE TABLE IF NOT EXISTS users (
            id TEXT NOT NULL PRIMARY KEY,
            tenant_id TEXT NOT NULL
        );",
    )
    .await
    .expect("users table fixture should apply");

    let schema = SchemaManager::new(&db);
    for migration in rustok_outbox::OutboxModule.migrations() {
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
    // Historical Forum trigger migrations depend on the shared Flex generation singleton.
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .expect("Flex migration prerequisite");
    let module = ForumModule;
    for migration in module.migrations() {
        migration
            .up(&schema)
            .await
            .expect("forum migration should apply");
    }
    ensure_topic_flex_schema(&db).await;

    let transport = MemoryTransport::new();
    let receiver = transport.subscribe();
    let event_bus =
        TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    (db, event_bus, receiver, Uuid::new_v4())
}

async fn ensure_topic_flex_schema(db: &DatabaseConnection) {
    let builder = db.get_database_backend();
    if builder == DbBackend::Sqlite {
        let schema_manager = SchemaManager::new(db);
        flex::cache_generation::create_field_definition_cache_generation_table(&schema_manager)
            .await
            .expect("cache generation table should be created");

        let schema = Schema::new(builder);
        create_entity_table(
            db,
            &builder,
            schema.create_table_from_entity(topic_field_definitions_storage::Entity),
        )
        .await;

        flex::cache_generation::create_field_definition_cache_generation_trigger(
            &schema_manager,
            "topic_field_definitions",
            "flex_topic_fd_cache_generation",
        )
        .await
        .expect("cache generation trigger should be created");
    }
    let attached_table = sea_orm::sea_query::Table::create()
        .table(sea_orm::sea_query::Alias::new(
            "flex_attached_localized_values",
        ))
        .if_not_exists()
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("id"))
                .uuid()
                .not_null()
                .primary_key(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("tenant_id"))
                .uuid()
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("entity_type"))
                .string_len(64)
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("entity_id"))
                .uuid()
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("field_key"))
                .string_len(128)
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("locale"))
                .string_len(32)
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("value"))
                .json_binary()
                .not_null(),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("created_at"))
                .timestamp_with_time_zone()
                .not_null()
                .default(sea_orm::sea_query::Expr::current_timestamp()),
        )
        .col(
            sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new("updated_at"))
                .timestamp_with_time_zone()
                .not_null()
                .default(sea_orm::sea_query::Expr::current_timestamp()),
        )
        .to_owned();
    db.execute_raw(builder.build(&attached_table))
        .await
        .expect("flex attached localized values table should be created");
    db.execute_unprepared("CREATE UNIQUE INDEX IF NOT EXISTS uq_test_topic_flex_scope ON flex_attached_localized_values(tenant_id, entity_type, entity_id, field_key, locale)")
        .await.expect("exact Flex value identity");
}

async fn create_entity_table(
    db: &DatabaseConnection,
    builder: &DbBackend,
    mut statement: sea_orm::sea_query::TableCreateStatement,
) {
    statement.if_not_exists();
    db.execute_raw(builder.build(&statement))
        .await
        .expect("test table should be created");
}

// The canonical category locale test lives in the distribution composition
// tests: this crate's detached Noop Taxonomy port cannot persist owner copy.
#[tokio::test]
async fn topic_list_exposes_requested_effective_and_available_locales() {
    let (db, event_bus, _events, tenant_id) = setup().await;
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db, event_bus)
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let category = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "General".to_string(),
                slug: "general".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created");

    let topic = topic_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "General thread".to_string(),
                slug: Some("general-thread".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("English body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");

    topic_service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            UpdateTopicInput {
                locale: "ru".to_string(),
                title: Some("Общая тема".to_string()),
                body: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Russian body",
                )),
                metadata: None,
                tags: None,
                channel_slugs: None,
            },
        )
        .await
        .expect("ru topic translation should be saved");

    let page = topic_service
        .list_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin,
            ListTopicsFilter {
                search: None,
                order: Default::default(),
                solved_only: false,
                tag_id: None,
                category_id: Some(category.id),
                status: None,
                locale: Some("fr-FR".to_string()),
                after: None,
                per_page: 20,
            },
            Some("ru"),
        )
        .await
        .expect("topic list should load");
    let items = page.items;

    assert_eq!(items.len(), 1);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].requested_locale, "fr-FR");
    assert_eq!(items[0].locale, "fr-FR");
    assert_eq!(items[0].effective_locale, "ru");
    assert_eq!(
        items[0].available_locales,
        vec!["en".to_string(), "ru".to_string()]
    );
    assert_eq!(items[0].title, "Общая тема");
    assert_eq!(items[0].slug, "general-thread");
}

// The selected provider performs real persistence, but lies about its scope.
// The owner must reject the proof and roll back the whole topic transaction.
struct CorruptAttachedProof {
    inner: flex_ports::SharedFlexAttachedValuesTransactionPort<sea_orm::DatabaseTransaction>,
    corrupt_write: bool,
}

#[async_trait::async_trait]
impl flex_ports::FlexAttachedValuesReadPort<sea_orm::DatabaseTransaction> for CorruptAttachedProof {
    async fn read_exact_locale_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        scope: &flex_ports::FlexAttachedValueScope,
        locale: &str,
    ) -> Result<flex_ports::FlexAttachedLocaleSnapshot, rustok_api::PortError> {
        self.inner.read_exact_locale_on(txn, scope, locale).await
    }
    async fn read_localized_batch_on(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        scope: &flex_ports::FlexAttachedBatchScope,
    ) -> Result<flex_ports::FlexAttachedBatchSnapshot, rustok_api::PortError> {
        let mut result = self.inner.read_localized_batch_on(txn, scope).await?;
        if !self.corrupt_write {
            result.scope.tenant_id = Uuid::new_v4();
        }
        Ok(result)
    }
}

#[async_trait::async_trait]
impl flex_ports::FlexAttachedValuesTransactionPort<sea_orm::DatabaseTransaction>
    for CorruptAttachedProof
{
    async fn replace_exact_locale_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        scope: &flex_ports::FlexAttachedValueScope,
        locale: &str,
        values: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<flex_ports::FlexAttachedWriteProof, rustok_api::PortError> {
        let mut result = self
            .inner
            .replace_exact_locale_in_tx(txn, scope, locale, values)
            .await?;
        if self.corrupt_write {
            result.scope.entity_id = Uuid::new_v4();
        }
        Ok(result)
    }
    async fn delete_all_locales_in_tx(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        scope: &flex_ports::FlexAttachedValueScope,
    ) -> Result<flex_ports::FlexAttachedWriteProof, rustok_api::PortError> {
        self.inner.delete_all_locales_in_tx(txn, scope).await
    }
}

#[tokio::test]
async fn topic_resolves_localized_flex_metadata_from_attached_values() {
    let (db, event_bus, _events, tenant_id) = setup().await;
    exercise_selected_topic_flex(db, event_bus, tenant_id, None).await;
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL via RUSTOK_FORUM_TEST_DATABASE_URL"]
async fn postgres_selected_topic_flex_rolls_back_forged_proofs() {
    let context = support::postgres::PostgresForumTestDb::setup("selected_flex")
        .await
        .unwrap()
        .expect("isolated PostgreSQL configured");
    let db = context.db.clone();
    ensure_topic_flex_schema(&db).await;
    let tenant_id = Uuid::new_v4();
    db.execute_raw(sea_orm::Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO tenants(id) VALUES ($1)",
        [tenant_id.into()],
    ))
    .await
    .unwrap();
    let event_bus =
        TransactionalEventBus::new(Arc::new(rustok_outbox::OutboxTransport::new(db.clone())));
    let peer = context.peer().await.unwrap();
    let observer = context.peer().await.unwrap();
    exercise_selected_topic_flex(db, event_bus, tenant_id, Some((peer, observer))).await;
    context.cleanup().await.unwrap();
}

async fn exercise_selected_topic_flex(
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
    tenant_id: Uuid,
    postgres_peers: Option<(DatabaseConnection, DatabaseConnection)>,
) {
    let category_service = CategoryService::new(db.clone()).with_event_bus(event_bus.clone());
    let topic_service = TopicService::new(db.clone(), event_bus.clone())
        .with_flex_runtime(Some(rustok_forum::ForumTopicFlexRuntime::new(
            flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")])
                    .expect("static fixture donor declarations"),
            ),
        )))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let actor_id = Uuid::new_v4();
    let admin = SecurityContext::new(UserRole::Admin, Some(actor_id));
    if db.get_database_backend() == DbBackend::Postgres {
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO users(id, tenant_id) VALUES ($1,$2)",
            [actor_id.into(), tenant_id.into()],
        ))
        .await
        .unwrap();
    }

    let string_field_type = serde_json::to_value(FieldType::Text)
        .expect("field type should serialize")
        .as_str()
        .expect("field type should be string")
        .to_string();

    topic_field_definitions_storage::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        field_key: Set("summary".to_string()),
        field_type: Set(string_field_type.clone()),
        label: Set(serde_json::json!({ "en": "Summary", "ru": "Сводка" })),
        description: Set(None),
        is_localized: Set(true),
        is_required: Set(false),
        default_value: Set(None),
        validation: Set(None),
        position: Set(0),
        is_active: Set(true),
        created_at: sea_orm::ActiveValue::NotSet,
        updated_at: sea_orm::ActiveValue::NotSet,
    }
    .insert(&db)
    .await
    .expect("localized field definition should be created");

    topic_field_definitions_storage::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        field_key: Set("audience".to_string()),
        field_type: Set(string_field_type),
        label: Set(serde_json::json!({ "en": "Audience", "ru": "Аудитория" })),
        description: Set(None),
        is_localized: Set(false),
        is_required: Set(false),
        default_value: Set(None),
        validation: Set(None),
        position: Set(1),
        is_active: Set(true),
        created_at: sea_orm::ActiveValue::NotSet,
        updated_at: sea_orm::ActiveValue::NotSet,
    }
    .insert(&db)
    .await
    .expect("shared field definition should be created");

    let category = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "General".to_string(),
                slug: "general".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created");

    let input = CreateTopicInput {
        locale: "en".to_string(),
        category_id: category.id,
        title: "Localized flex".to_string(),
        slug: Some("localized-flex".to_string()),
        body: rustok_api::RichTextDocument::single_paragraph("English body"),
        metadata: serde_json::json!({
            "summary": "English summary",
            "audience": "everyone"
        }),
        tags: vec![],
        channel_slugs: None,
    };
    let detached = TopicService::new(db.clone(), event_bus.clone())
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let error = detached
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            input.clone(),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, ForumError::CapabilityUnavailable { .. }));

    for corrupt_write in [true, false] {
        let broken = TopicService::new(db.clone(), event_bus.clone())
            .with_flex_runtime(Some(rustok_forum::ForumTopicFlexRuntime::new(Arc::new(
                CorruptAttachedProof {
                    inner: flex::in_process_attached_values_transaction_port(
                        flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")])
                            .expect("static fixture donor declarations"),
                    ),
                    corrupt_write,
                },
            ))))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        assert!(
            broken
                .create(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                    admin.clone(),
                    input.clone()
                )
                .await
                .is_err()
        );
        assert!(
            forum_topic::Entity::find()
                .filter(forum_topic::Column::TenantId.eq(tenant_id))
                .all(&db)
                .await
                .unwrap()
                .is_empty(),
            "forged proof must roll back owner row"
        );
        assert!(
            attached::Entity::find()
                .filter(attached::Column::TenantId.eq(tenant_id))
                .all(&db)
                .await
                .unwrap()
                .is_empty(),
            "forged proof must roll back localized rows"
        );
    }
    let topic = topic_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            input,
        )
        .await
        .expect("selected topic provider");
    assert!(
        detached
            .get(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                admin.clone(),
                topic.id,
                "en"
            )
            .await
            .is_err()
    );
    for corrupt_write in [true, false] {
        let broken = TopicService::new(db.clone(), event_bus.clone())
            .with_flex_runtime(Some(rustok_forum::ForumTopicFlexRuntime::new(Arc::new(
                CorruptAttachedProof {
                    inner: flex::in_process_attached_values_transaction_port(
                        flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")])
                            .expect("static fixture donor declarations"),
                    ),
                    corrupt_write,
                },
            ))))
            .with_settings_providers(posting_cooldown::zero_cooldown_providers());
        assert!(
            broken
                .update(
                    rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                    topic.id,
                    admin.clone(),
                    UpdateTopicInput {
                        locale: "en".into(),
                        title: None,
                        body: None,
                        metadata: Some(
                            serde_json::json!({"summary": "forged edit", "audience": "forged edit"})
                        ),
                        tags: None,
                        channel_slugs: None,
                    }
                )
                .await
                .is_err()
        );
        let intact = topic_service
            .get(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                admin.clone(),
                topic.id,
                "en",
            )
            .await
            .unwrap();
        assert_eq!(intact.metadata["summary"], "English summary");
        assert_eq!(intact.metadata["audience"], "everyone");
    }

    topic_service
        .update(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            admin.clone(),
            UpdateTopicInput {
                locale: "ru".to_string(),
                title: Some("Локализованный flex".to_string()),
                body: Some(rustok_api::RichTextDocument::single_paragraph(
                    "Russian body",
                )),
                metadata: Some(serde_json::json!({
                    "summary": "Русская сводка",
                    "audience": "everyone"
                })),
                tags: None,
                channel_slugs: None,
            },
        )
        .await
        .expect("ru translation should be saved");

    let en_topic = topic_service
        .get_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            topic.id,
            "en",
            Some("ru"),
        )
        .await
        .expect("en topic should load");
    assert_eq!(en_topic.metadata["summary"], "English summary");
    assert_eq!(en_topic.metadata["audience"], "everyone");

    let stored_topic = forum_topic::Entity::find_by_id(topic.id)
        .one(&db)
        .await
        .expect("topic query should succeed")
        .expect("stored topic should exist");
    assert_eq!(
        stored_topic.metadata,
        serde_json::json!({ "audience": "everyone" })
    );

    let localized_rows = attached::Entity::find()
        .filter(attached::Column::TenantId.eq(tenant_id))
        .filter(attached::Column::EntityType.eq("topic"))
        .filter(attached::Column::EntityId.eq(topic.id))
        .all(&db)
        .await
        .expect("localized rows query should succeed");
    assert_eq!(localized_rows.len(), 2);
    assert!(localized_rows.iter().any(|row| {
        row.field_key == "summary"
            && row.locale == "en"
            && row.value == serde_json::json!("English summary")
    }));
    assert!(localized_rows.iter().any(|row| {
        row.field_key == "summary"
            && row.locale == "ru"
            && row.value == serde_json::json!("Русская сводка")
    }));

    let fallback_topic = topic_service
        .get_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            topic.id,
            "fr-FR",
            Some("ru"),
        )
        .await
        .expect("fallback topic should load");
    assert_eq!(fallback_topic.metadata["summary"], "Русская сводка");
    assert_eq!(fallback_topic.metadata["audience"], "everyone");
    let filter = ListTopicsFilter {
        search: None,
        order: Default::default(),
        solved_only: false,
        tag_id: None,
        category_id: Some(category.id),
        status: None,
        locale: Some("fr-FR".to_string()),
        after: None,
        per_page: 20,
    };
    assert!(
        detached
            .list_with_locale_fallback(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                admin.clone(),
                filter.clone(),
                Some("ru")
            )
            .await
            .is_err()
    );
    let page = topic_service
        .list_with_locale_fallback(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin,
            filter,
            Some("ru"),
        )
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].metadata["summary"], "Русская сводка");

    let row = forum_topic::Entity::find_by_id(topic.id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let mut row: forum_topic::ActiveModel = row.into();
    row.metadata = Set(serde_json::json!({"audience":"everyone", "internal":"private"}));
    row.update(&db).await.unwrap();
    let tx = db.begin().await.unwrap();
    let port = flex::in_process_attached_values_transaction_port(
        flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")]).unwrap(),
    );
    let fields = TopicService::read_flex_attached_values_on(
        &tx,
        port.as_ref(),
        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
        topic.id,
        "gd",
        "fr-CA",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(fields, serde_json::json!({"audience":"everyone"}));
    let fields = TopicService::read_flex_attached_values_on(
        &tx,
        port.as_ref(),
        rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
        topic.id,
        "gd",
        "ru",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        fields,
        serde_json::json!({"audience":"everyone", "summary":"Русская сводка"})
    );
    tx.rollback().await.unwrap();
    if let Some((peer, observer)) = postgres_peers {
        use sea_orm::Statement;
        let schema_tx = db.begin().await.unwrap();
        let blocker: i32 = schema_tx
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        schema_tx
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE topic_field_definitions SET position = position + 1 WHERE tenant_id = $1",
                [tenant_id.into()],
            ))
            .await
            .unwrap();
        let id = topic.id;
        let pending = tokio::spawn(async move {
            let tx = peer.begin().await.unwrap();
            let port = flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")]).unwrap(),
            );
            let result = TopicService::update_flex_attached_values_in_tx(
                &tx,
                port.as_ref(),
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                id,
                "ru",
                Some(serde_json::json!({"audience":"must rollback", "summary":"must rollback"})),
            )
            .await;
            tx.rollback().await.unwrap();
            result
        });
        rustok_test_utils::db::wait_for_postgres_blocked_statement(
            &observer,
            blocker,
            "flex_field_definition_cache_generation WHERE id = 1 FOR SHARE",
        )
        .await;
        schema_tx.commit().await.unwrap();
        let error = pending.await.unwrap().unwrap_err();
        assert!(
            error
                .to_string()
                .contains("schema changed during owner write")
        );
        let txn = db.begin().await.unwrap();
        let proof = flex::in_process_attached_values_transaction_port(
            flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")]).unwrap(),
        );
        let result = TopicService::read_flex_attached_values_on(
            &txn,
            proof.as_ref(),
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            topic.id,
            "ru",
            "en",
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            result,
            serde_json::json!({"audience":"everyone", "summary":"Русская сводка"})
        );
        txn.rollback().await.unwrap();
    }
}

#[tokio::test]
async fn topic_create_applies_shared_defaults_and_persists_localized_attached_values() {
    let (db, event_bus, _events, tenant_id) = setup().await;
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus)
        .with_flex_runtime(Some(rustok_forum::ForumTopicFlexRuntime::new(
            flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")])
                    .expect("static fixture donor declarations"),
            ),
        )))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let string_field_type = serde_json::to_value(FieldType::Text)
        .expect("field type should serialize")
        .as_str()
        .expect("field type should be string")
        .to_string();

    topic_field_definitions_storage::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        field_key: Set("summary".to_string()),
        field_type: Set(string_field_type.clone()),
        label: Set(serde_json::json!({ "en": "Summary" })),
        description: Set(None),
        is_localized: Set(true),
        is_required: Set(false),
        default_value: Set(None),
        validation: Set(None),
        position: Set(0),
        is_active: Set(true),
        created_at: sea_orm::ActiveValue::NotSet,
        updated_at: sea_orm::ActiveValue::NotSet,
    }
    .insert(&db)
    .await
    .expect("localized field definition should be created");

    topic_field_definitions_storage::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        field_key: Set("audience".to_string()),
        field_type: Set(string_field_type),
        label: Set(serde_json::json!({ "en": "Audience" })),
        description: Set(None),
        is_localized: Set(false),
        is_required: Set(false),
        default_value: Set(Some(serde_json::json!("everyone"))),
        validation: Set(None),
        position: Set(1),
        is_active: Set(true),
        created_at: sea_orm::ActiveValue::NotSet,
        updated_at: sea_orm::ActiveValue::NotSet,
    }
    .insert(&db)
    .await
    .expect("shared field definition should be created");

    let category = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "General".to_string(),
                slug: "general".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created");

    let topic = topic_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin,
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Defaults".to_string(),
                slug: Some("defaults".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("English body"),
                metadata: serde_json::json!({
                    "summary": "English summary",
                    "unknown_custom": "keep-me"
                }),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect("topic should be created");

    assert_eq!(topic.metadata["summary"], "English summary");
    assert_eq!(topic.metadata["audience"], "everyone");
    assert_eq!(topic.metadata["unknown_custom"], "keep-me");

    let stored_topic = forum_topic::Entity::find_by_id(topic.id)
        .one(&db)
        .await
        .expect("topic query should succeed")
        .expect("stored topic should exist");
    assert_eq!(
        stored_topic.metadata,
        serde_json::json!({
            "unknown_custom": "keep-me",
            "audience": "everyone"
        })
    );

    let localized_rows = attached::Entity::find()
        .filter(attached::Column::TenantId.eq(tenant_id))
        .filter(attached::Column::EntityType.eq("topic"))
        .filter(attached::Column::EntityId.eq(topic.id))
        .all(&db)
        .await
        .expect("localized rows query should succeed");
    assert_eq!(localized_rows.len(), 1);
    assert_eq!(localized_rows[0].field_key, "summary");
    assert_eq!(localized_rows[0].locale, "en");
    assert_eq!(
        localized_rows[0].value,
        serde_json::json!("English summary")
    );
}

#[tokio::test]
async fn topic_create_rejects_missing_required_localized_custom_field() {
    let (db, event_bus, _events, tenant_id) = setup().await;
    let category_service = CategoryService::new(db.clone());
    let topic_service = TopicService::new(db.clone(), event_bus)
        .with_flex_runtime(Some(rustok_forum::ForumTopicFlexRuntime::new(
            flex::in_process_attached_values_transaction_port(
                flex_ports::FlexDonorRegistry::owner_values([("forum", "topic")])
                    .expect("static fixture donor declarations"),
            ),
        )))
        .with_settings_providers(posting_cooldown::zero_cooldown_providers());
    let admin = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));

    let string_field_type = serde_json::to_value(FieldType::Text)
        .expect("field type should serialize")
        .as_str()
        .expect("field type should be string")
        .to_string();

    topic_field_definitions_storage::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(tenant_id),
        field_key: Set("summary".to_string()),
        field_type: Set(string_field_type),
        label: Set(serde_json::json!({ "en": "Summary" })),
        description: Set(None),
        is_localized: Set(true),
        is_required: Set(true),
        default_value: Set(None),
        validation: Set(None),
        position: Set(0),
        is_active: Set(true),
        created_at: sea_orm::ActiveValue::NotSet,
        updated_at: sea_orm::ActiveValue::NotSet,
    }
    .insert(&db)
    .await
    .expect("required localized field definition should be created");

    let category = category_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin.clone(),
            CreateCategoryInput {
                locale: "en".to_string(),
                name: "General".to_string(),
                slug: "general".to_string(),
                description: None,
                icon: None,
                color: None,
                parent_id: None,
                position: Some(0),
                moderated: false,
            },
        )
        .await
        .expect("category should be created");

    let error = topic_service
        .create(
            rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
            admin,
            CreateTopicInput {
                locale: "en".to_string(),
                category_id: category.id,
                title: "Missing summary".to_string(),
                slug: Some("missing-summary".to_string()),
                body: rustok_api::RichTextDocument::single_paragraph("English body"),
                metadata: serde_json::json!({}),
                tags: vec![],
                channel_slugs: None,
            },
        )
        .await
        .expect_err("topic creation should fail without required localized custom field");

    match error {
        ForumError::Validation(message) => {
            assert!(
                message.contains("Custom field validation failed"),
                "unexpected error: {message}"
            );
        }
        other => panic!("expected validation error, got {other:?}"),
    }
}

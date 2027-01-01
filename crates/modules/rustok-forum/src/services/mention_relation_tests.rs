use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use rustok_api::RichTextDocument;
use rustok_core::SecurityContext;
use rustok_profiles_ports::{ProfileMentionReadError, ProfileMentionReader, ProfileMentionTarget};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectOptions, ConnectionTrait, Database,
    DatabaseConnection, EntityTrait, IntoActiveModel, PaginatorTrait, QueryFilter,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

use crate::dto::{ForumQuoteReferenceInput, ForumQuoteTargetKindInput, SetForumQuotesInput};
use crate::entities::{
    forum_relation_revision, forum_reply, forum_reply_body, forum_topic, forum_topic_translation,
    forum_user_mention,
};
use crate::mentions::{ForumContentTarget, ForumMentionTransactionReader, ForumQuoteReference};
use crate::state_machine::{ReplyStatus, TopicStatus};

use super::{ForumQuoteCommandService, mention_relation::MentionRelationService};

struct FakeProfileMentionReader {
    records: HashMap<(Uuid, String), ProfileMentionTarget>,
}

#[async_trait]
impl ProfileMentionReader for FakeProfileMentionReader {
    async fn find_mention_targets(
        &self,
        scope: rustok_api::StorageScope,
        handles: &[String],
        _requested_locale: Option<&str>,
        _tenant_default_locale: Option<&str>,
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        let mut result = HashMap::new();
        for handle in handles {
            if let Some(record) = self.records.get(&(scope.for_adapter(), handle.clone())) {
                result.insert(handle.clone(), record.clone());
            }
        }
        Ok(result)
    }
}

#[async_trait]
impl ForumMentionTransactionReader for FakeProfileMentionReader {
    async fn find_mention_targets_in_tx(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        handles: &[String],
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        self.find_mention_targets(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            handles,
            None,
            None,
        )
        .await
    }
}

fn profile(tenant_id: Uuid, user_id: Uuid, handle: &str) -> ProfileMentionTarget {
    ProfileMentionTarget {
        scope: rustok_api::StorageScope::try_from(tenant_id).unwrap(),
        user_id,
        handle: handle.to_string(),
    }
}

async fn setup_db() -> DatabaseConnection {
    let mut options = ConnectOptions::new(format!(
        "sqlite:file:forum_mentions_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    ));
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("SQLite mention database should connect");
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .expect("SQLite foreign keys should be enabled");
    for statement in [
        r#"CREATE TABLE forum_topics (
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            category_id TEXT NOT NULL,
            author_id TEXT,
            status TEXT NOT NULL,
            metadata TEXT NOT NULL,
            is_pinned INTEGER NOT NULL,
            is_locked INTEGER NOT NULL,
            reply_count INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            last_reply_at TEXT,
            deleted_at TEXT
        )"#,
        r#"CREATE TABLE forum_topic_translations (
            id TEXT PRIMARY KEY,
            topic_id TEXT NOT NULL,
            tenant_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            title TEXT NOT NULL,
            slug TEXT,
            body TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        )"#,
        r#"CREATE TABLE forum_replies (
            id TEXT PRIMARY KEY,
            tenant_id TEXT NOT NULL,
            topic_id TEXT NOT NULL,
            author_id TEXT,
            parent_reply_id TEXT,
            status TEXT NOT NULL,
            position INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            deleted_at TEXT
        )"#,
        r#"CREATE TABLE forum_reply_bodies (
            id TEXT PRIMARY KEY,
            reply_id TEXT NOT NULL,
            tenant_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        )"#,
        r#"CREATE TABLE forum_domain_events (
            sequence_no INTEGER PRIMARY KEY AUTOINCREMENT,
            event_id TEXT NOT NULL UNIQUE,
            tenant_id TEXT NOT NULL,
            aggregate_type TEXT NOT NULL,
            aggregate_id TEXT NOT NULL,
            event_type TEXT NOT NULL,
            schema_version INTEGER NOT NULL DEFAULT 1,
            actor_id TEXT,
            payload TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, sequence_no)
        )"#,
    ] {
        db.execute_unprepared(statement)
            .await
            .expect("source table should be created");
    }
    let schema = sea_orm::Schema::new(sea_orm::DbBackend::Sqlite);
    macro_rules! audience_table {
        ($module:ident) => {
            db.execute_raw(
                sea_orm::DbBackend::Sqlite
                    .build(&schema.create_table_from_entity(crate::entities::$module::Entity)),
            )
            .await
            .expect("audience fixture table");
        };
    }
    let mut category_table =
        schema.create_table_from_entity(crate::entities::forum_category::Entity);
    category_table.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(sea_orm::DbBackend::Sqlite.build(&category_table))
        .await
        .unwrap();
    let mut policy_table =
        schema.create_table_from_entity(crate::entities::forum_category_policy::Entity);
    policy_table.col(
        sea_orm::sea_query::ColumnDef::new(sea_orm::sea_query::Alias::new(
            rustok_api::bound_table::PARTITION,
        ))
        .uuid()
        .not_null(),
    );
    db.execute_raw(sea_orm::DbBackend::Sqlite.build(&policy_table))
        .await
        .unwrap();
    audience_table!(forum_category_audience_policy);
    audience_table!(forum_category_audience_role);
    audience_table!(forum_category_audience_channel);
    audience_table!(forum_category_audience_group);
    audience_table!(forum_category_audience_user);
    audience_table!(forum_topic_channel_access);
    audience_table!(forum_topic_audience_policy);
    audience_table!(forum_topic_audience_role);
    audience_table!(forum_topic_audience_channel);
    audience_table!(forum_topic_audience_group);
    audience_table!(forum_topic_audience_user);
    apply_relation_migrations(&db).await;
    db
}

async fn apply_relation_migrations(db: &DatabaseConnection) {
    let manager = SchemaManager::new(db);
    let names = [
        "m20260722_000004_add_forum_mention_quote_relations",
        "m20260722_000005_seed_forum_relation_revisions",
    ];
    let migrations: Vec<_> = crate::migrations::migrations()
        .into_iter()
        .filter(|migration| names.contains(&migration.name()))
        .collect();
    assert_eq!(
        migrations
            .iter()
            .map(|migration| migration.name())
            .collect::<Vec<_>>(),
        names,
    );
    for migration in migrations {
        migration
            .up(&manager)
            .await
            .expect("mention relation migration should apply");
    }
}

async fn insert_topic_source(db: &DatabaseConnection, tenant_id: Uuid, topic_id: Uuid, body: &str) {
    let body = stored_document(body);
    let category_id = Uuid::new_v4();
    let now = Utc::now().into();
    let category_tx = db.begin().await.unwrap();
    rustok_api::StorageScope::try_from(tenant_id)
        .expect("fixture storage")
        .insert_on::<crate::entities::forum_category::Entity>(
            &category_tx,
            [crate::entities::forum_category::Model {
                id: category_id,
                moderated: false,
                topic_count: 0,
                reply_count: 0,
                created_at: now,
                updated_at: now,
            }],
        )
        .await
        .expect("category fixture");
    category_tx.commit().await.unwrap();
    forum_topic::ActiveModel {
        id: Set(topic_id),
        tenant_id: Set(tenant_id),
        category_id: Set(category_id),
        author_id: Set(None),
        status: Set(TopicStatus::Open),
        metadata: Set(serde_json::json!({})),
        is_pinned: Set(false),
        is_locked: Set(false),
        reply_count: Set(0),
        created_at: Set(now),
        updated_at: Set(now),
        last_reply_at: Set(None),
    }
    .insert(db)
    .await
    .expect("topic source should be inserted");
    forum_topic_translation::ActiveModel {
        id: Set(Uuid::new_v4()),
        topic_id: Set(topic_id),
        tenant_id: Set(tenant_id),
        locale: Set("en".to_string()),
        title: Set("Topic".to_string()),
        slug: Set(None),
        body: Set(body),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await
    .expect("topic translation should be inserted");
}

async fn insert_reply_source(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    topic_id: Uuid,
    reply_id: Uuid,
    body: &str,
) {
    let body = stored_document(body);
    let now = Utc::now().into();
    forum_reply::ActiveModel {
        id: Set(reply_id),
        tenant_id: Set(tenant_id),
        topic_id: Set(topic_id),
        author_id: Set(None),
        parent_reply_id: Set(None),
        status: Set(ReplyStatus::Approved),
        position: Set(1),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await
    .expect("reply source should be inserted");
    forum_reply_body::ActiveModel {
        id: Set(Uuid::new_v4()),
        reply_id: Set(reply_id),
        tenant_id: Set(tenant_id),
        locale: Set("en".to_string()),
        body: Set(body),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await
    .expect("reply body should be inserted");
}

async fn update_topic_body(db: &DatabaseConnection, tenant_id: Uuid, topic_id: Uuid, body: &str) {
    let body = stored_document(body);
    let model = forum_topic_translation::Entity::find()
        .filter(forum_topic_translation::Column::TenantId.eq(tenant_id))
        .filter(forum_topic_translation::Column::TopicId.eq(topic_id))
        .filter(forum_topic_translation::Column::Locale.eq("en"))
        .one(db)
        .await
        .expect("topic body query should succeed")
        .expect("topic body should exist");
    let mut active = model.into_active_model();
    active.body = Set(body);
    active.updated_at = Set(Utc::now().into());
    active.update(db).await.expect("topic body should update");
}

fn document(body: &str) -> RichTextDocument {
    RichTextDocument::single_paragraph(body)
}

fn stored_document(body: &str) -> String {
    crate::richtext::serialize_discussion(document(body)).expect("test document should serialize")
}

async fn relation_revision_count(db: &DatabaseConnection, tenant_id: Uuid) -> u64 {
    forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .count(db)
        .await
        .expect("relation revision count should load")
}

#[tokio::test]
async fn relation_revision_replay_diff_quotes_and_guards_are_atomic() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    let other_topic_id = Uuid::new_v4();
    insert_topic_source(&db, tenant_id, topic_id, "Hello @alice").await;
    insert_reply_source(&db, tenant_id, topic_id, reply_id, "Quoted reply").await;
    insert_topic_source(&db, other_tenant_id, other_topic_id, "Foreign quote").await;

    assert_eq!(
        relation_revision_count(&db, tenant_id).await,
        2,
        "first body writes receive one captured relation identity each"
    );

    let alice_id = Uuid::new_v4();
    let bob_id = Uuid::new_v4();
    let reader = FakeProfileMentionReader {
        records: [
            (
                (tenant_id, "alice".to_string()),
                profile(tenant_id, alice_id, "alice"),
            ),
            (
                (tenant_id, "bob".to_string()),
                profile(tenant_id, bob_id, "bob"),
            ),
        ]
        .into_iter()
        .collect(),
    };
    let service = MentionRelationService::with_profiles(db.clone(), Arc::new(reader));
    let security = SecurityContext::system();

    let first_prepared = service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Hello @alice"),
            &security,
            [],
        )
        .await
        .expect("first mention projection should prepare");
    let txn = db.begin().await.expect("first transaction should begin");
    let first = service
        .persist_in_tx(&txn, first_prepared)
        .await
        .expect("first mention projection should persist");
    txn.commit().await.expect("first transaction should commit");
    assert!(!first.replayed());
    assert_eq!(first.added_user_ids(), &[alice_id]);
    assert_eq!(first.mention_count(), 1);

    let replay_prepared = service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Hello @alice"),
            &security,
            [],
        )
        .await
        .expect("replay should prepare");
    let txn = db.begin().await.expect("replay transaction should begin");
    let replay = service
        .persist_in_tx(&txn, replay_prepared)
        .await
        .expect("identical replay should persist idempotently");
    txn.commit()
        .await
        .expect("replay transaction should commit");
    assert!(replay.replayed());
    assert_eq!(replay.source().revision_id(), first.source().revision_id());
    assert!(replay.added_user_ids().is_empty());

    update_topic_body(&db, tenant_id, topic_id, "Hello @alice and @bob").await;
    let changed_prepared = service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Hello @alice and @bob"),
            &security,
            [],
        )
        .await
        .expect("changed projection should prepare");
    let txn = db.begin().await.expect("changed transaction should begin");
    let changed = service
        .persist_in_tx(&txn, changed_prepared)
        .await
        .expect("changed projection should persist");
    txn.commit()
        .await
        .expect("changed transaction should commit");
    assert!(!changed.replayed());
    assert_eq!(changed.added_user_ids(), &[bob_id]);
    assert!(changed.source().revision_id() > first.source().revision_id());

    let quote = ForumQuoteReference::new(
        ForumContentTarget::topic(topic_id),
        changed.source().revision_id(),
    )
    .expect("quote reference should be valid");
    let quote_prepared = service
        .prepare(
            tenant_id,
            ForumContentTarget::reply(reply_id),
            "en",
            &document("Quoted reply"),
            &security,
            [quote.clone()],
        )
        .await
        .expect("quote projection should prepare");
    let txn = db.begin().await.expect("quote transaction should begin");
    let quoted = service
        .persist_in_tx(&txn, quote_prepared)
        .await
        .expect("quote projection should persist");
    txn.commit().await.expect("quote transaction should commit");
    assert_eq!(quoted.quote_count(), 1);

    let before_foreign = relation_revision_count(&db, other_tenant_id).await;
    let foreign_prepared = service
        .prepare(
            other_tenant_id,
            ForumContentTarget::topic(other_topic_id),
            "en",
            &document("Foreign quote"),
            &security,
            [quote],
        )
        .await
        .expect("foreign quote projection should prepare without profile lookup");
    let txn = db.begin().await.expect("foreign transaction should begin");
    let error = service
        .persist_in_tx(&txn, foreign_prepared)
        .await
        .expect_err("cross-tenant quote revision must fail closed");
    txn.commit()
        .await
        .expect("validation error transaction should contain no writes");
    assert_eq!(error.stable_code(), "FORUM_QUOTE_TARGET_UNAVAILABLE");
    assert_eq!(
        relation_revision_count(&db, other_tenant_id).await,
        before_foreign,
        "quote validation must run before the first relation write"
    );

    let immutable_error = db
        .execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DbBackend::Sqlite,
            "UPDATE forum_user_mentions
             SET handle_snapshot = 'mallory'
             WHERE tenant_id = ? AND source_revision_id = ?",
            [tenant_id.into(), first.source().revision_id().into()],
        ))
        .await
        .expect_err("persisted mention rows must be immutable");
    assert!(
        immutable_error
            .to_string()
            .contains("forum relation projections are immutable")
    );
}

#[tokio::test]
async fn new_quote_requires_target_read_but_existing_reference_can_be_preserved() {
    use rustok_api::Permission;

    let db = setup_db().await;
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let reply = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Quoted topic").await;
    insert_reply_source(&db, tenant, topic, reply, "Consumer").await;
    let revision = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant))
        .filter(forum_relation_revision::Column::TargetKind.eq("topic"))
        .filter(forum_relation_revision::Column::TargetId.eq(topic))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let quote =
        ForumQuoteReference::new(ForumContentTarget::topic(topic), revision.revision_id).unwrap();
    let actor = Uuid::new_v4();
    let writer =
        SecurityContext::from_permission_snapshot(Some(actor), &[Permission::FORUM_REPLIES_UPDATE]);
    let reader = SecurityContext::from_permission_snapshot(
        Some(actor),
        &[
            Permission::FORUM_REPLIES_UPDATE,
            Permission::FORUM_TOPICS_READ,
        ],
    );
    let service = MentionRelationService::with_profiles(
        db.clone(),
        Arc::new(FakeProfileMentionReader {
            records: HashMap::new(),
        }),
    );
    let before = relation_revision_count(&db, tenant).await;
    for (security, allowed) in [(&writer, false), (&reader, true), (&writer, true)] {
        let prepared = service
            .prepare(
                tenant,
                ForumContentTarget::reply(reply),
                "en",
                &document("Consumer"),
                security,
                [quote.clone()],
            )
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let result = service.persist_in_tx(&txn, prepared).await;
        if allowed {
            assert_eq!(result.unwrap().quote_count(), 1);
        } else {
            assert_eq!(
                result.unwrap_err().stable_code(),
                "FORUM_QUOTE_TARGET_UNAVAILABLE"
            );
        }
        txn.commit().await.unwrap();
        assert_eq!(
            relation_revision_count(&db, tenant).await,
            before + if allowed { 1 } else { 0 }
        );
    }
    // A replay of an existing relation is not authorization to add a different
    // revision of the same target.
    let other = ForumQuoteReference::new(ForumContentTarget::topic(topic), i64::MAX).unwrap();
    let prepared = service
        .prepare(
            tenant,
            ForumContentTarget::reply(reply),
            "en",
            &document("Consumer"),
            &writer,
            [other],
        )
        .await
        .unwrap();
    let txn = db.begin().await.unwrap();
    assert_eq!(
        service
            .persist_in_tx(&txn, prepared)
            .await
            .unwrap_err()
            .stable_code(),
        "FORUM_QUOTE_TARGET_UNAVAILABLE"
    );
    txn.commit().await.unwrap();
    assert_eq!(relation_revision_count(&db, tenant).await, before + 1);
}

#[tokio::test]
async fn reply_quote_requires_both_reply_and_parent_topic_read() {
    use rustok_api::Permission;

    let db = setup_db().await;
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let quoted_reply = Uuid::new_v4();
    let consumer_topic = Uuid::new_v4();
    let consumer = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Quoted topic").await;
    insert_reply_source(&db, tenant, topic, quoted_reply, "Quoted reply").await;
    insert_topic_source(&db, tenant, consumer_topic, "Consumer topic").await;
    insert_reply_source(&db, tenant, consumer_topic, consumer, "Consumer").await;

    let revision = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant))
        .filter(forum_relation_revision::Column::TargetKind.eq("reply"))
        .filter(forum_relation_revision::Column::TargetId.eq(quoted_reply))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let quote = ForumQuoteReference::new(
        ForumContentTarget::reply(quoted_reply),
        revision.revision_id,
    )
    .unwrap();
    let actor = Uuid::new_v4();
    let service = MentionRelationService::with_profiles(
        db.clone(),
        Arc::new(FakeProfileMentionReader {
            records: HashMap::new(),
        }),
    );
    let before = relation_revision_count(&db, tenant).await;
    let reply_only = SecurityContext::from_permission_snapshot(
        Some(actor),
        &[
            Permission::FORUM_REPLIES_READ,
            Permission::FORUM_REPLIES_UPDATE,
        ],
    );
    let topic_only = SecurityContext::from_permission_snapshot(
        Some(actor),
        &[
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_REPLIES_UPDATE,
        ],
    );
    let both = SecurityContext::from_permission_snapshot(
        Some(actor),
        &[
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_REPLIES_READ,
            Permission::FORUM_REPLIES_UPDATE,
        ],
    );
    for (security, allowed, expected_count) in [
        (&reply_only, false, before),
        (&topic_only, false, before),
        (&both, true, before + 1),
        // A retained relation is not a new disclosure or a new revision.
        (&reply_only, true, before + 1),
    ] {
        let prepared = service
            .prepare(
                tenant,
                ForumContentTarget::reply(consumer),
                "en",
                &document("Consumer"),
                security,
                [quote.clone()],
            )
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        let result = service.persist_in_tx(&txn, prepared).await;
        if allowed {
            assert_eq!(result.unwrap().quote_count(), 1);
        } else {
            assert_eq!(
                result.unwrap_err().stable_code(),
                "FORUM_QUOTE_TARGET_UNAVAILABLE"
            );
        }
        txn.commit().await.unwrap();
        assert_eq!(relation_revision_count(&db, tenant).await, expected_count);
    }
}

struct QuoteTrustFacts {
    allowed: Uuid,
}

#[async_trait]
impl crate::ForumAudienceFactsPort for QuoteTrustFacts {
    async fn resolve_forum_audience_facts(
        &self,
        context: rustok_api::PortContext,
        request: crate::ForumAudienceFactsRequest,
    ) -> Result<crate::ForumAudienceFacts, rustok_api::PortError> {
        assert_eq!(context.tenant_id, request.tenant_id.to_string());
        assert_eq!(context.actor.id, request.user_id.to_string());
        assert!(request.include_trust_level);
        Ok(crate::ForumAudienceFacts {
            tenant_id: request.tenant_id,
            user_id: request.user_id,
            trust_level: Some(if request.user_id == self.allowed {
                8
            } else {
                1
            }),
            channel_memberships: vec![],
            group_memberships: vec![],
        })
    }
}

#[tokio::test]
async fn new_quotes_enforce_inherited_and_topic_audience_inside_owner_transaction() {
    use crate::entities::{
        forum_category, forum_category_audience_policy,
        forum_category_audience_user::ForumCategoryAudienceUserEffect, forum_topic_audience_policy,
        forum_topic_audience_user,
    };
    use crate::services::test_taxonomy_reads::TestTaxonomy;
    use rustok_api::{Permission, PortActor, PortContext};

    let db = setup_db().await;
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let quoted_reply = Uuid::new_v4();
    let consumer_topic = Uuid::new_v4();
    let consumer = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Quoted topic").await;
    insert_reply_source(&db, tenant, topic, quoted_reply, "Quoted reply").await;
    insert_topic_source(&db, tenant, consumer_topic, "Consumer topic").await;
    insert_reply_source(&db, tenant, consumer_topic, consumer, "Consumer").await;

    let mut taxonomy = TestTaxonomy::new();
    taxonomy.tenant = tenant;
    taxonomy.category = forum_topic::Entity::find_by_id(topic)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .category_id;
    taxonomy.require_transaction = true;
    let category_tx = db.begin().await.unwrap();
    rustok_api::StorageScope::try_from(tenant)
        .expect("fixture storage")
        .insert_on::<forum_category::Entity>(
            &category_tx,
            [forum_category::Model {
                id: taxonomy.parent,
                moderated: false,
                topic_count: 0,
                reply_count: 0,
                created_at: Utc::now().into(),
                updated_at: Utc::now().into(),
            }],
        )
        .await
        .unwrap();
    category_tx.commit().await.unwrap();
    let allowed = Uuid::new_v4();
    let denied = Uuid::new_v4();
    let low_trust = Uuid::new_v4();
    forum_category_audience_policy::ActiveModel {
        tenant_id: Set(tenant),
        category_id: Set(taxonomy.parent),
        minimum_trust_level: Set(Some(5)),
        updated_at: Set(Utc::now().into()),
    }
    .insert(&db)
    .await
    .unwrap();
    forum_topic_audience_policy::ActiveModel {
        tenant_id: Set(tenant),
        topic_id: Set(topic),
        minimum_trust_level: Set(None),
        updated_at: Set(Utc::now().into()),
    }
    .insert(&db)
    .await
    .unwrap();
    // A topic-local explicit deny must still win after an inherited trust grant.
    forum_topic_audience_user::ActiveModel {
        tenant_id: Set(tenant),
        topic_id: Set(topic),
        user_id: Set(denied),
        effect: Set(ForumCategoryAudienceUserEffect::Deny),
    }
    .insert(&db)
    .await
    .unwrap();

    let mut quotes = Vec::new();
    for (kind, target, target_id) in [
        ("topic", ForumContentTarget::topic(topic), topic),
        (
            "reply",
            ForumContentTarget::reply(quoted_reply),
            quoted_reply,
        ),
    ] {
        let revision = forum_relation_revision::Entity::find()
            .filter(forum_relation_revision::Column::TenantId.eq(tenant))
            .filter(forum_relation_revision::Column::TargetKind.eq(kind))
            .filter(forum_relation_revision::Column::TargetId.eq(target_id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        quotes.push(ForumQuoteReference::new(target, revision.revision_id).unwrap());
    }
    let service = MentionRelationService::with_profiles(
        db.clone(),
        Arc::new(FakeProfileMentionReader {
            records: HashMap::new(),
        }),
    );
    let before = relation_revision_count(&db, tenant).await;
    for (actor, context_actor, fact_actor, admit) in [
        (low_trust, Some(low_trust), allowed, false),
        (denied, Some(denied), denied, false),
        (allowed, None, allowed, false),
        (allowed, Some(low_trust), allowed, false),
        (allowed, Some(allowed), allowed, true),
    ] {
        let security = SecurityContext::from_permission_snapshot(
            Some(actor),
            &[
                Permission::FORUM_TOPICS_READ,
                Permission::FORUM_REPLIES_READ,
                Permission::FORUM_REPLIES_UPDATE,
            ],
        );
        let context = context_actor.map(|id| {
            PortContext::new(
                tenant.to_string(),
                PortActor::user(id.to_string()),
                "en",
                "quote-audience-regression",
            )
            .with_deadline(std::time::Duration::from_secs(5))
        });
        let prepared = service
            .prepare(
                tenant,
                ForumContentTarget::reply(consumer),
                "en",
                &document("Consumer"),
                &security,
                quotes.clone(),
            )
            .await
            .unwrap()
            .with_quote_audience(
                Arc::new(taxonomy.clone()),
                Some(Arc::new(QuoteTrustFacts {
                    allowed: fact_actor,
                })),
                context,
            );
        let txn = db.begin().await.unwrap();
        let result = service.persist_in_tx(&txn, prepared).await;
        if admit {
            assert_eq!(result.unwrap().quote_count(), 2);
        } else {
            assert_eq!(
                result.unwrap_err().stable_code(),
                "FORUM_QUOTE_TARGET_UNAVAILABLE"
            );
        }
        txn.commit().await.unwrap();
        assert_eq!(
            relation_revision_count(&db, tenant).await,
            before + if admit { 1 } else { 0 }
        );
    }
    // The historical resolver must enforce the same inherited and topic
    // policy for both target kinds, not only the quote-link command.
    let reader = super::quote_content_read::ForumQuoteContentReadService::new(
        db.clone(),
        Some(Arc::new(QuoteTrustFacts { allowed })),
    )
    .with_taxonomy_port(Arc::new(taxonomy.clone()));
    let context = |actor: Uuid| {
        PortContext::new(
            tenant.to_string(),
            PortActor::user(actor.to_string()),
            "en",
            "quote-read-audience",
        )
        .with_deadline(std::time::Duration::from_secs(5))
    };
    let security = |actor: Uuid| {
        SecurityContext::from_permission_snapshot(
            Some(actor),
            &[
                Permission::FORUM_TOPICS_READ,
                Permission::FORUM_REPLIES_READ,
            ],
        )
    };
    for quote in &quotes {
        for (actor, admit) in [(allowed, true), (denied, false), (low_trust, false)] {
            let result = reader
                .resolve_authenticated_owner_visible(
                    tenant,
                    security(actor),
                    context(actor),
                    quote.target(),
                    quote.revision_id(),
                    "en",
                )
                .await
                .unwrap();
            assert_eq!(result.is_some(), admit);
        }
        assert!(
            reader
                .resolve_authenticated_owner_visible(
                    tenant,
                    security(allowed),
                    context(allowed),
                    quote.target(),
                    quote.revision_id(),
                    "ru",
                )
                .await
                .unwrap()
                .is_none()
        );
    }
    crate::entities::forum_topic_channel_access::ActiveModel {
        tenant_id: Set(tenant),
        topic_id: Set(topic),
        channel_slug: Set("members".to_string()),
    }
    .insert(&db)
    .await
    .unwrap();
    for quote in &quotes {
        for (channel, admit) in [
            (None, false),
            (Some("other"), false),
            (Some("members"), true),
        ] {
            let mut ctx = context(allowed);
            if let Some(channel) = channel {
                ctx = ctx.with_channel(channel.to_string());
            }
            let result = reader
                .resolve_authenticated_storefront_visible(
                    tenant,
                    security(allowed),
                    ctx,
                    quote.target(),
                    quote.revision_id(),
                    "en",
                )
                .await
                .unwrap();
            assert_eq!(result.is_some(), admit);
        }
    }
    assert!(taxonomy.calls.lock().unwrap().contains(&"parents"));
}

#[tokio::test]
async fn new_source_rows_receive_one_unmaterialized_relation_identity() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();

    // Initial capture covers writers that do not materialize relations, including
    // imports, forks, splits and exact translation application.
    insert_topic_source(&db, tenant_id, topic_id, "Imported topic").await;
    insert_reply_source(&db, tenant_id, topic_id, reply_id, "Imported reply").await;

    let topic_revisions = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq("topic"))
        .filter(forum_relation_revision::Column::TargetId.eq(topic_id))
        .all(&db)
        .await
        .expect("topic revision query should succeed");
    assert_eq!(
        topic_revisions.len(),
        1,
        "a source INSERT must seed exactly one baseline revision"
    );
    assert_eq!(topic_revisions[0].locale, "en");
    assert_eq!(
        topic_revisions[0].projection_fingerprint, "unmaterialized",
        "a baseline revision must not claim a computed projection fingerprint"
    );

    let reply_revisions = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetKind.eq("reply"))
        .filter(forum_relation_revision::Column::TargetId.eq(reply_id))
        .all(&db)
        .await
        .expect("reply revision query should succeed");
    assert_eq!(reply_revisions.len(), 1);
    assert_eq!(reply_revisions[0].projection_fingerprint, "unmaterialized");

    // The baseline is the whole revision: nothing claims a mention that was never resolved.
    assert_eq!(
        forum_user_mention::Entity::find()
            .filter(forum_user_mention::Column::TenantId.eq(tenant_id))
            .count(&db)
            .await
            .expect("mention count should load"),
        0
    );

    // A relation-aware writer appends its own projection revision on top of the baseline, so the
    // read path keeps returning the resolved snapshot as the latest revision.
    let reader = FakeProfileMentionReader {
        records: [(
            (tenant_id, "alice".to_string()),
            profile(tenant_id, Uuid::new_v4(), "alice"),
        )]
        .into_iter()
        .collect(),
    };
    let service = MentionRelationService::with_profiles(db.clone(), Arc::new(reader));
    let prepared = service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Imported topic"),
            &SecurityContext::system(),
            [],
        )
        .await
        .expect("projection over a seeded baseline should prepare");
    let txn = db.begin().await.expect("transaction should begin");
    service
        .persist_in_tx(&txn, prepared)
        .await
        .expect("projection over a seeded baseline should persist");
    txn.commit().await.expect("transaction should commit");
    assert_eq!(
        relation_revision_count(&db, tenant_id).await,
        3,
        "the projection appends to the seeded baseline instead of replacing it"
    );
}

#[tokio::test]
async fn quote_owner_replace_replay_clear_and_cross_tenant_rejection_are_atomic() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let other_tenant_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    let other_topic_id = Uuid::new_v4();
    insert_topic_source(&db, tenant_id, topic_id, "Quote source").await;
    insert_reply_source(&db, tenant_id, topic_id, reply_id, "Quote consumer").await;
    insert_topic_source(&db, other_tenant_id, other_topic_id, "Foreign source").await;

    let relation_service = MentionRelationService::with_profiles(
        db.clone(),
        Arc::new(FakeProfileMentionReader {
            records: HashMap::new(),
        }),
    );
    let security = SecurityContext::system();
    let prepared = relation_service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Quote source"),
            &security,
            [],
        )
        .await
        .expect("quoted source revision should prepare");
    let txn = db.begin().await.expect("source transaction should begin");
    let source_revision = relation_service
        .persist_in_tx(&txn, prepared)
        .await
        .expect("quoted source revision should persist");
    txn.commit()
        .await
        .expect("source transaction should commit");

    let quote_input = ForumQuoteReferenceInput {
        target_kind: ForumQuoteTargetKindInput::Topic,
        target_id: topic_id,
        revision_id: source_revision.source().revision_id(),
    };
    let command = ForumQuoteCommandService::new(db.clone()).with_event_bus(
        rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        )),
    );
    let replaced = command
        .set_reply_quotes(
            tenant_id,
            reply_id,
            security.clone(),
            SetForumQuotesInput {
                locale: "en".to_string(),
                quotes: vec![quote_input.clone()],
            },
        )
        .await
        .expect("quote replacement should commit");
    assert_eq!(replaced.quotes.len(), 1);
    assert_eq!(replaced.quotes[0].target_kind, "topic");
    assert_eq!(replaced.quotes[0].target_id, topic_id);
    assert_eq!(
        replaced.quotes[0].revision_id,
        source_revision.source().revision_id()
    );

    let replay = command
        .set_reply_quotes(
            tenant_id,
            reply_id,
            security.clone(),
            SetForumQuotesInput {
                locale: "en".to_string(),
                quotes: vec![quote_input.clone()],
            },
        )
        .await
        .expect("identical replacement should replay");
    assert_eq!(replay.revision_id, replaced.revision_id);

    let cleared = command
        .set_reply_quotes(
            tenant_id,
            reply_id,
            security.clone(),
            SetForumQuotesInput {
                locale: "en".to_string(),
                quotes: Vec::new(),
            },
        )
        .await
        .expect("explicit empty list should clear quotes");
    assert!(cleared.quotes.is_empty());
    assert!(cleared.revision_id > replaced.revision_id);

    let before_foreign = relation_revision_count(&db, other_tenant_id).await;
    let error = command
        .set_topic_quotes(
            other_tenant_id,
            other_topic_id,
            security,
            SetForumQuotesInput {
                locale: "en".to_string(),
                quotes: vec![quote_input],
            },
        )
        .await
        .expect_err("cross-tenant quoted revision must fail closed");
    assert_eq!(error.stable_code(), "FORUM_QUOTE_TARGET_UNAVAILABLE");
    assert_eq!(
        relation_revision_count(&db, other_tenant_id).await,
        before_foreign,
        "failed quote replacement must not append a relation revision"
    );
}

struct QuoteEditSettings {
    tenant_id: Uuid,
    minutes: u32,
    unavailable: bool,
}

#[async_trait]
impl rustok_api::StaticModuleSettingsReader for QuoteEditSettings {
    async fn settings(
        &self,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError> {
        assert_eq!(tenant_id, self.tenant_id);
        assert_eq!(module_slug, "forum");
        if self.unavailable {
            return Err(rustok_api::PortError::unavailable(
                "settings_down",
                "settings unavailable",
            ));
        }
        Ok(Some(rustok_api::StaticModuleSettingsSnapshot {
            enabled: Some(true),
            settings: serde_json::json!({ "max_edit_window_minutes": self.minutes }),
        }))
    }
}

struct QuoteTransactionSettings {
    settings: Arc<QuoteEditSettings>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait]
impl rustok_api::StaticModuleSettingsTransactionReader for QuoteTransactionSettings {
    async fn settings_in_tx(
        &self,
        _txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        module_slug: &str,
    ) -> Result<Option<rustok_api::StaticModuleSettingsSnapshot>, rustok_api::PortError> {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        rustok_api::StaticModuleSettingsReader::settings(
            self.settings.as_ref(),
            tenant_id,
            module_slug,
        )
        .await
    }
}

async fn insert_owned_aged_quote_sources(db: &DatabaseConnection) -> (Uuid, Uuid, Uuid, Uuid) {
    let tenant_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    insert_topic_source(db, tenant_id, topic_id, "Topic").await;
    insert_reply_source(db, tenant_id, topic_id, reply_id, "Reply").await;
    let created_at = (Utc::now() - chrono::Duration::minutes(30)).fixed_offset();
    let mut topic = forum_topic::Entity::find_by_id(topic_id)
        .one(db)
        .await
        .unwrap()
        .unwrap()
        .into_active_model();
    topic.author_id = Set(Some(author_id));
    topic.created_at = Set(created_at);
    topic.update(db).await.unwrap();
    let mut reply = forum_reply::Entity::find_by_id(reply_id)
        .one(db)
        .await
        .unwrap()
        .unwrap()
        .into_active_model();
    reply.author_id = Set(Some(author_id));
    reply.created_at = Set(created_at);
    reply.update(db).await.unwrap();

    (tenant_id, topic_id, reply_id, author_id)
}

#[tokio::test]
async fn standalone_quote_commands_obey_the_author_edit_window_for_topics_and_replies() {
    use rustok_api::{
        Permission, SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
    };
    use rustok_core::UserRole;

    let db = setup_db().await;
    let (tenant_id, topic_id, reply_id, author_id) = insert_owned_aged_quote_sources(&db).await;

    for (minutes, unavailable, staff, allowed) in [
        (10, false, false, false), // Expired author window.
        (60, false, false, true),  // Author still inside the window.
        (0, false, false, true),   // Explicit unlimited policy.
        (10, false, true, true),   // Moderator is also the author.
        (0, true, false, false),   // Reader failures must not grant permission.
    ] {
        let security = if staff {
            SecurityContext::new(UserRole::Manager, Some(author_id))
        } else {
            SecurityContext::from_permissions(
                UserRole::Customer,
                Some(author_id),
                [
                    Permission::FORUM_TOPICS_UPDATE,
                    Permission::FORUM_REPLIES_UPDATE,
                ],
            )
        };
        let settings = Arc::new(QuoteEditSettings {
            tenant_id,
            minutes,
            unavailable,
        });
        let command = ForumQuoteCommandService::new(db.clone())
            .with_event_bus(rustok_core::events::TransactionalEventBus::new(Arc::new(
                rustok_outbox::OutboxTransport::new(db.clone()),
            )))
            .with_settings_providers(
                super::engagement_mode::ForumSettingsProviders::default().with_static_readers(
                    SharedStaticModuleSettingsReader(settings.clone()),
                    SharedStaticModuleSettingsTransactionReader(Arc::new(
                        QuoteTransactionSettings {
                            settings,
                            calls: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                        },
                    )),
                ),
            );
        for is_reply in [false, true] {
            let before = relation_revision_count(&db, tenant_id).await;
            let input = SetForumQuotesInput {
                locale: "en".into(),
                quotes: Vec::new(),
            };
            let result = if is_reply {
                command
                    .set_reply_quotes(tenant_id, reply_id, security.clone(), input)
                    .await
            } else {
                command
                    .set_topic_quotes(tenant_id, topic_id, security.clone(), input)
                    .await
            };
            assert_eq!(
                result.is_ok(),
                allowed,
                "minutes={minutes}, unavailable={unavailable}, staff={staff}, reply={is_reply}: {result:?}"
            );
            if !allowed {
                assert_eq!(relation_revision_count(&db, tenant_id).await, before);
                if !unavailable {
                    assert_eq!(result.unwrap_err().stable_code(), "FORUM_VALIDATION_FAILED");
                }
            }
        }
    }
}

#[tokio::test]
async fn standalone_quote_commands_recheck_transactional_policy_before_relation_writes() {
    use rustok_api::{
        Permission, SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
    };
    use rustok_core::UserRole;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let db = setup_db().await;
    let (tenant_id, topic_id, reply_id, author_id) = insert_owned_aged_quote_sources(&db).await;
    let security = SecurityContext::from_permissions(
        UserRole::Customer,
        Some(author_id),
        [
            Permission::FORUM_TOPICS_UPDATE,
            Permission::FORUM_REPLIES_UPDATE,
        ],
    );
    for (minutes, unavailable, allowed) in [
        (10, false, false),
        (60, false, true),
        (0, false, true),
        (0, true, false),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let providers = super::engagement_mode::ForumSettingsProviders::default()
            .with_static_readers(
                // Preflight always admits the 30-minute-old source. The transactional
                // policy can close the window or fail after that read has completed.
                SharedStaticModuleSettingsReader(Arc::new(QuoteEditSettings {
                    tenant_id,
                    minutes: 60,
                    unavailable: false,
                })),
                SharedStaticModuleSettingsTransactionReader(Arc::new(QuoteTransactionSettings {
                    settings: Arc::new(QuoteEditSettings {
                        tenant_id,
                        minutes,
                        unavailable,
                    }),
                    calls: calls.clone(),
                })),
            );
        let command = ForumQuoteCommandService::new(db.clone())
            .with_event_bus(rustok_core::events::TransactionalEventBus::new(Arc::new(
                rustok_outbox::OutboxTransport::new(db.clone()),
            )))
            .with_settings_providers(providers);
        for is_reply in [false, true] {
            let before = relation_revision_count(&db, tenant_id).await;
            let reads = calls.load(Ordering::SeqCst);
            let input = SetForumQuotesInput {
                locale: "en".into(),
                quotes: Vec::new(),
            };
            let result = if is_reply {
                command
                    .set_reply_quotes(tenant_id, reply_id, security.clone(), input)
                    .await
            } else {
                command
                    .set_topic_quotes(tenant_id, topic_id, security.clone(), input)
                    .await
            };
            assert_eq!(
                calls.load(Ordering::SeqCst),
                reads + 1,
                "must read the transactional policy"
            );
            assert_eq!(
                result.is_ok(),
                allowed,
                "minutes={minutes}, unavailable={unavailable}, reply={is_reply}: {result:?}"
            );
            if !allowed {
                assert_eq!(
                    relation_revision_count(&db, tenant_id).await,
                    before,
                    "rejected transactional admission must append no relation revision"
                );
                if !unavailable {
                    assert!(
                        matches!(result, Err(crate::ForumError::Validation(ref message)) if message.contains("edit window has closed"))
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn inline_quote_preserve_detects_concurrent_relation_replacement() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    insert_topic_source(&db, tenant_id, topic_id, "Quoted source").await;
    insert_reply_source(&db, tenant_id, topic_id, reply_id, "Reply body").await;

    let security = SecurityContext::system();
    let relation_service = MentionRelationService::with_profiles(
        db.clone(),
        Arc::new(FakeProfileMentionReader {
            records: HashMap::new(),
        }),
    );
    let prepared = relation_service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Quoted source"),
            &security,
            [],
        )
        .await
        .expect("quoted source should prepare");
    let txn = db.begin().await.expect("source transaction should begin");
    let source_revision = relation_service
        .persist_in_tx(&txn, prepared)
        .await
        .expect("quoted source should persist");
    txn.commit()
        .await
        .expect("source transaction should commit");

    let quote = ForumQuoteReferenceInput {
        target_kind: ForumQuoteTargetKindInput::Topic,
        target_id: topic_id,
        revision_id: source_revision.source().revision_id(),
    };
    let command = ForumQuoteCommandService::new(db.clone()).with_event_bus(
        rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        )),
    );
    command
        .set_reply_quotes(
            tenant_id,
            reply_id,
            security.clone(),
            SetForumQuotesInput {
                locale: "en".to_string(),
                quotes: vec![quote],
            },
        )
        .await
        .expect("initial quote replacement should commit");

    let resolved = super::relation_quote_input::resolve_inline_update_quotes(
        &db,
        tenant_id,
        ForumContentTarget::reply(reply_id),
        "en",
        None,
    )
    .await
    .expect("omitted inline quotes should resolve the latest snapshot");
    let (quotes, stale_expectation) = resolved.into_parts();
    assert_eq!(quotes.len(), 1);

    command
        .set_reply_quotes(
            tenant_id,
            reply_id,
            security,
            SetForumQuotesInput {
                locale: "en".to_string(),
                quotes: Vec::new(),
            },
        )
        .await
        .expect("concurrent explicit clear should commit");

    let txn = db.begin().await.expect("CAS transaction should begin");
    let error = super::relation_quote_input::lock_source_and_assert_latest_in_tx(
        &txn,
        tenant_id,
        ForumContentTarget::reply(reply_id),
        "en",
        stale_expectation,
    )
    .await
    .expect_err("stale omitted snapshot must conflict instead of restoring old quotes");
    txn.rollback()
        .await
        .expect("conflicting transaction should roll back");
    assert_eq!(error.stable_code(), "FORUM_RELATION_REVISION_CONFLICT");
    assert!(error.is_retryable());

    let explicit = super::relation_quote_input::resolve_inline_update_quotes(
        &db,
        tenant_id,
        ForumContentTarget::reply(reply_id),
        "en",
        Some(Vec::new()),
    )
    .await
    .expect("explicit clear should resolve independently of the previous snapshot");
    let (quotes, expectation) = explicit.into_parts();
    assert!(quotes.is_empty());
    assert_eq!(
        expectation,
        super::relation_quote_input::InlineQuoteExpectation::Any
    );
}

#[tokio::test]
async fn standalone_quote_commands_reject_read_only_settings_without_relation_writes() {
    use rustok_api::{Permission, SharedStaticModuleSettingsReader};
    use rustok_core::UserRole;

    let db = setup_db().await;
    let (tenant_id, topic_id, reply_id, author_id) = insert_owned_aged_quote_sources(&db).await;
    let security = SecurityContext::from_permissions(
        UserRole::Customer,
        Some(author_id),
        [
            Permission::FORUM_TOPICS_UPDATE,
            Permission::FORUM_REPLIES_UPDATE,
        ],
    );
    let settings = super::engagement_mode::ForumSettingsProviders::default().with_static_reader(
        SharedStaticModuleSettingsReader(Arc::new(QuoteEditSettings {
            tenant_id,
            minutes: 60,
            unavailable: false,
        })),
    );
    let command = ForumQuoteCommandService::new(db.clone())
        .with_event_bus(rustok_core::events::TransactionalEventBus::new(Arc::new(
            rustok_outbox::OutboxTransport::new(db.clone()),
        )))
        .with_settings_providers(settings);
    for is_reply in [false, true] {
        let before = relation_revision_count(&db, tenant_id).await;
        let input = SetForumQuotesInput {
            locale: "en".into(),
            quotes: Vec::new(),
        };
        let result = if is_reply {
            command
                .set_reply_quotes(tenant_id, reply_id, security.clone(), input)
                .await
        } else {
            command
                .set_topic_quotes(tenant_id, topic_id, security.clone(), input)
                .await
        };
        assert!(
            matches!(result, Err(ref error) if error.stable_code() == "FORUM_TRANSACTIONAL_SETTINGS_UNAVAILABLE"),
            "{result:?}"
        );
        assert_eq!(
            relation_revision_count(&db, tenant_id).await,
            before,
            "missing transactional settings must not admit a relation write"
        );
    }
}

#[tokio::test]
async fn removed_pending_locale_cannot_be_admitted_by_later_publication() {
    use sea_orm::{DbBackend, Statement};

    let db = setup_db().await;
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let reply = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Topic").await;
    insert_reply_source(&db, tenant, topic, reply, "Reply").await;

    for (kind, target, owner, localized, fk, extra_columns, public_status) in [
        (
            "topic",
            topic,
            "forum_topics",
            "forum_topic_translations",
            "topic_id",
            ", title, slug",
            "open",
        ),
        (
            "reply",
            reply,
            "forum_replies",
            "forum_reply_bodies",
            "reply_id",
            "",
            "approved",
        ),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("UPDATE {owner} SET status = 'pending' WHERE tenant_id = ? AND id = ?"),
            [tenant.into(), target.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("INSERT INTO {localized} (id, tenant_id, {fk}, locale, body, created_at, updated_at{extra_columns})
                     SELECT ?, tenant_id, {fk}, 'ru', body, created_at, updated_at{extra_columns}
                     FROM {localized} WHERE tenant_id = ? AND {fk} = ? AND locale = 'en'"),
            [Uuid::new_v4().into(), tenant.into(), target.into()],
        )).await.unwrap();
        let snapshot = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT snapshot_id FROM forum_quote_content_snapshots
             WHERE tenant_id = ? AND target_kind = ? AND target_id = ? AND locale = 'ru'",
                [tenant.into(), kind.into(), target.into()],
            ))
            .await
            .unwrap()
            .unwrap();
        let snapshot_id: i64 = snapshot.try_get("", "snapshot_id").unwrap();

        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("DELETE FROM {localized} WHERE tenant_id = ? AND {fk} = ? AND locale = 'ru'"),
            [tenant.into(), target.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("UPDATE {owner} SET status = ? WHERE tenant_id = ? AND id = ?"),
            [public_status.into(), tenant.into(), target.into()],
        ))
        .await
        .unwrap();

        let admission = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT snapshot_id FROM forum_quote_content_publications
             WHERE tenant_id = ? AND snapshot_id = ?",
                [tenant.into(), snapshot_id.into()],
            ))
            .await
            .unwrap();
        assert!(
            admission.is_none(),
            "removed {kind} locale received publication proof"
        );

        let forged = db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO forum_quote_content_publications
                (tenant_id, snapshot_id, evidence_kind, evidence_event_sequence_no, public_status)
             SELECT tenant_id, ?, 'status_transition', sequence_no, ?
             FROM forum_domain_events
             WHERE tenant_id = ? AND aggregate_type = ? AND aggregate_id = ?
               AND event_type = ?
               AND json_extract(payload, '$.new_status') = ?
             ORDER BY sequence_no DESC LIMIT 1",
                [
                    snapshot_id.into(),
                    public_status.into(),
                    tenant.into(),
                    kind.into(),
                    target.into(),
                    format!("forum.{kind}.status_changed").into(),
                    public_status.into(),
                ],
            ))
            .await;
        assert!(
            forged.is_err(),
            "removed {kind} locale accepted manually inserted proof"
        );
    }
}

#[tokio::test]
async fn inherited_unmaterialized_baseline_does_not_reannounce_mentions() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let alice_id = Uuid::new_v4();
    insert_topic_source(&db, tenant_id, topic_id, "Hello @alice").await;
    let baseline = forum_relation_revision::Entity::find()
        .filter(forum_relation_revision::Column::TenantId.eq(tenant_id))
        .filter(forum_relation_revision::Column::TargetId.eq(topic_id))
        .one(&db)
        .await
        .expect("baseline query")
        .expect("captured baseline");
    assert_eq!(baseline.projection_fingerprint, "unmaterialized");

    // Model a fork baseline with inherited children and no materialized revision.
    forum_user_mention::ActiveModel {
        tenant_id: Set(tenant_id),
        source_kind: Set("topic".to_string()),
        source_id: Set(topic_id),
        source_locale: Set("en".to_string()),
        source_revision_id: Set(baseline.revision_id),
        mentioned_user_id: Set(alice_id),
        handle_snapshot: Set("alice".to_string()),
        created_at: Set(Utc::now().into()),
    }
    .insert(&db)
    .await
    .expect("inherited mention");

    update_topic_body(&db, tenant_id, topic_id, "Hello again @alice").await;
    update_topic_body(&db, tenant_id, topic_id, "Still here @alice").await;
    let profiles = FakeProfileMentionReader {
        records: [(
            (tenant_id, "alice".to_string()),
            profile(tenant_id, alice_id, "alice"),
        )]
        .into_iter()
        .collect(),
    };
    let service = MentionRelationService::with_profiles(db.clone(), Arc::new(profiles));
    let prepared = service
        .prepare(
            tenant_id,
            ForumContentTarget::topic(topic_id),
            "en",
            &document("Still here @alice"),
            &SecurityContext::system(),
            [],
        )
        .await
        .expect("prepare inherited mention");
    let txn = db.begin().await.expect("relation transaction");
    let result = service
        .persist_in_tx(&txn, prepared)
        .await
        .expect("materialize inherited mention");
    txn.commit().await.expect("commit inherited mention");
    assert!(!result.replayed());
    assert_eq!(result.mention_count(), 1);
    assert!(
        result.added_user_ids().is_empty(),
        "inherited mentions must not be announced again"
    );
}

#[tokio::test]
async fn new_quote_links_and_owner_reads_reject_deleted_targets_and_parents() {
    use super::quote_content_read::quote_target_topic_if_readable_in_tx;
    use sea_orm::{DbBackend, Statement};

    let db = setup_db().await;
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let reply = Uuid::new_v4();
    let consumer_topic = Uuid::new_v4();
    let consumer = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Quoted topic").await;
    insert_reply_source(&db, tenant, topic, reply, "Quoted reply").await;
    insert_topic_source(&db, tenant, consumer_topic, "Consumer topic").await;
    insert_reply_source(&db, tenant, consumer_topic, consumer, "Consumer").await;
    let security = SecurityContext::system();
    let service = MentionRelationService::with_profiles(
        db.clone(),
        Arc::new(FakeProfileMentionReader {
            records: HashMap::new(),
        }),
    );
    let before = relation_revision_count(&db, tenant).await;
    for (table, owner_id, deleted_status, live_status, target) in [
        (
            "forum_replies",
            reply,
            "deleted",
            "approved",
            ForumContentTarget::reply(reply),
        ),
        (
            "forum_topics",
            topic,
            "archived",
            "open",
            ForumContentTarget::topic(topic),
        ),
        (
            "forum_topics",
            topic,
            "archived",
            "open",
            ForumContentTarget::reply(reply),
        ),
    ] {
        let revision = forum_relation_revision::Entity::find()
            .filter(forum_relation_revision::Column::TenantId.eq(tenant))
            .filter(forum_relation_revision::Column::TargetId.eq(target.id()))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let quote = ForumQuoteReference::new(target, revision.revision_id).unwrap();
        let prepared = service
            .prepare(
                tenant,
                ForumContentTarget::reply(consumer),
                "en",
                &document("Consumer"),
                &security,
                [quote],
            )
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!("UPDATE {table} SET status = ?, deleted_at = CURRENT_TIMESTAMP WHERE tenant_id = ? AND id = ?"),
            [deleted_status.into(), tenant.into(), owner_id.into()],
        )).await.unwrap();
        assert_eq!(
            quote_target_topic_if_readable_in_tx(&txn, tenant, target, &security, true)
                .await
                .unwrap(),
            None,
            "even system authority must not resolve a deleted target or parent"
        );
        assert_eq!(
            service
                .persist_in_tx(&txn, prepared)
                .await
                .unwrap_err()
                .stable_code(),
            "FORUM_QUOTE_TARGET_UNAVAILABLE",
        );
        assert_eq!(
            forum_relation_revision::Entity::find()
                .filter(forum_relation_revision::Column::TenantId.eq(tenant))
                .count(&txn)
                .await
                .unwrap(),
            before,
        );
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            format!(
                "UPDATE {table} SET status = ?, deleted_at = NULL WHERE tenant_id = ? AND id = ?"
            ),
            [live_status.into(), tenant.into(), owner_id.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            quote_target_topic_if_readable_in_tx(&txn, tenant, target, &security, true)
                .await
                .unwrap(),
            Some(topic),
            "restoration should re-enable the original identity subject to audience admission"
        );
        txn.rollback().await.unwrap();
    }
}

#[tokio::test]
async fn quote_capture_initial_schema_rejects_existing_content_without_backfill() {
    let db = setup_db().await;
    let manager = SchemaManager::new(&db);
    let capture = crate::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20260722_000005_seed_forum_relation_revisions")
        .expect("capture migration");
    capture
        .down(&manager)
        .await
        .expect("empty history can roll back");

    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Preexisting content").await;
    let error = capture
        .up(&manager)
        .await
        .expect_err("capture cannot reconstruct history");
    assert!(
        error
            .to_string()
            .contains("historical backfill is unsupported"),
        "{error}"
    );
    assert_eq!(
        forum_topic_translation::Entity::find()
            .filter(forum_topic_translation::Column::TenantId.eq(tenant))
            .count(&db)
            .await
            .unwrap(),
        1,
    );
    assert_eq!(relation_revision_count(&db, tenant).await, 0);
}

#[tokio::test]
async fn quote_history_schema_and_capture_refuse_rollback_after_first_snapshot() {
    let db = setup_db().await;
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    insert_topic_source(&db, tenant, topic, "Immutable history").await;
    let manager = SchemaManager::new(&db);
    for migration in crate::migrations::migrations()
        .into_iter()
        .filter(|migration| {
            matches!(
                migration.name(),
                "m20260722_000004_add_forum_mention_quote_relations"
                    | "m20260722_000005_seed_forum_relation_revisions"
            )
        })
    {
        let error = migration
            .down(&manager)
            .await
            .expect_err("history cannot be dropped");
        assert!(error.to_string().contains("rollback is refused"), "{error}");
    }
    assert_eq!(relation_revision_count(&db, tenant).await, 1);
    assert_eq!(
        crate::entities::forum_quote_content_snapshot::Entity::find()
            .filter(crate::entities::forum_quote_content_snapshot::Column::TenantId.eq(tenant))
            .count(&db)
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn revoked_mention_target_is_not_persisted() {
    struct RevocableReader {
        target: ProfileMentionTarget,
    }

    #[async_trait]
    impl ProfileMentionReader for RevocableReader {
        async fn find_mention_targets(
            &self,
            scope: rustok_api::StorageScope,
            handles: &[String],
            _requested_locale: Option<&str>,
            _tenant_default_locale: Option<&str>,
        ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
            assert_eq!(scope, self.target.scope);
            assert_eq!(handles, &[self.target.handle.as_str()]);
            // The preflight keeps admitting Alice. Only the transaction
            // sees the revocation below, so falling back to this method fails.
            Ok(HashMap::from([(
                self.target.handle.clone(),
                self.target.clone(),
            )]))
        }
    }

    #[async_trait]
    impl ForumMentionTransactionReader for RevocableReader {
        async fn find_mention_targets_in_tx(
            &self,
            txn: &sea_orm::DatabaseTransaction,
            tenant_id: Uuid,
            handles: &[String],
        ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
            assert!(self.target.scope.matches(tenant_id));
            assert_eq!(handles, &[self.target.handle.as_str()]);
            let row = txn
                .query_one_raw(sea_orm::Statement::from_string(
                    sea_orm::DbBackend::Sqlite,
                    "SELECT admitted FROM mention_test_admission",
                ))
                .await
                .expect("read admission on the Forum transaction")
                .expect("admission row exists");
            let admitted: i32 = row.try_get("", "admitted").expect("admission flag");
            assert_eq!(
                admitted, 0,
                "the same transaction sees the uncommitted revocation"
            );
            Ok(HashMap::new())
        }
    }

    let db = setup_db().await;
    db.execute_unprepared("CREATE TABLE mention_test_admission (admitted INTEGER NOT NULL);")
        .await
        .expect("create admission fixture");
    db.execute_unprepared("INSERT INTO mention_test_admission VALUES (1);")
        .await
        .expect("seed admitted identity");
    let tenant = Uuid::new_v4();
    let topic = Uuid::new_v4();
    let body = "Hello @alice";
    insert_topic_source(&db, tenant, topic, body).await;
    let before = relation_revision_count(&db, tenant).await;
    let reader = Arc::new(RevocableReader {
        target: profile(tenant, Uuid::new_v4(), "alice"),
    });
    let service = MentionRelationService::with_profiles(db.clone(), reader);
    let prepared = service
        .prepare(
            tenant,
            ForumContentTarget::topic(topic),
            "en",
            &document(body),
            &SecurityContext::system(),
            [],
        )
        .await
        .expect("initial lookup admits Alice");
    let txn = db.begin().await.expect("transaction");
    txn.execute_unprepared("UPDATE mention_test_admission SET admitted = 0;")
        .await
        .expect("revoke mention admission in the caller transaction");
    let result = service.persist_in_tx(&txn, prepared).await;
    assert!(matches!(
        result,
        Err(crate::ForumError::MentionTargetUnavailable)
    ));
    txn.rollback().await.expect("rollback");
    assert_eq!(relation_revision_count(&db, tenant).await, before);
    assert_eq!(
        forum_user_mention::Entity::find()
            .filter(forum_user_mention::Column::TenantId.eq(tenant))
            .count(&db)
            .await
            .expect("mention count"),
        0
    );
}

#[tokio::test]
async fn missing_mention_reader_denies_only_identity_bound_mentions() {
    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    let service = MentionRelationService::new(db, None);
    let tenant = Uuid::new_v4();
    let topic = ForumContentTarget::topic(Uuid::new_v4());
    for body in ["No mentions", "Notify @moderators"] {
        service
            .prepare(
                tenant,
                topic,
                "en",
                &document(body),
                &SecurityContext::system(),
                [],
            )
            .await
            .expect("a write without individual mentions needs no Profiles reader");
    }
    let rejected = service
        .prepare(
            tenant,
            topic,
            "en",
            &document("Hello @alice"),
            &SecurityContext::system(),
            [],
        )
        .await;
    assert!(matches!(
        rejected,
        Err(crate::ForumError::CapabilityUnavailable {
            code: "FORUM_MENTION_PROFILES_UNAVAILABLE",
            ..
        })
    ));
}

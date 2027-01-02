#![recursion_limit = "512"]

use async_graphql::{EmptyMutation, EmptySubscription, Schema};
use rustok_api::Permission;
use rustok_core::SecurityContext;
use rustok_forum::{
    ForumContentTarget, ForumQuery, ForumRelationReadService, ForumRelationSnapshotQuery,
    RevisionService,
};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend, Statement};
use uuid::Uuid;

#[test]
fn quote_revision_fields_are_distinct_from_content_version_fields() {
    let schema = Schema::build(ForumQuery::default(), EmptyMutation, EmptySubscription).finish();
    let sdl = schema.sdl();
    assert!(sdl.contains("type GqlForumTopic {"));
    assert!(sdl.contains("type GqlForumReply {"));
    for kind in ["type GqlForumTopic {", "type GqlForumReply {"] {
        let fields = sdl.split(kind).nth(1).unwrap().split('}').next().unwrap();
        assert!(
            fields.contains("quoteRevisionId: String"),
            "{kind} must expose an exact decimal revision"
        );
        assert!(
            fields.contains("savedQuotes: [GqlForumSavedQuoteReference!]!"),
            "{kind} must expose saved references"
        );
    }
    for field in ["forumQuoteContent(", "forumQuoteContentOwner("] {
        let args = sdl.split(field).nth(1).unwrap().split(')').next().unwrap();
        assert!(
            args.contains("revisionId: String!"),
            "{field} must accept a decimal string"
        );
    }
    let fields = sdl
        .split("type GqlForumQuoteContent {")
        .nth(1)
        .unwrap()
        .split('}')
        .next()
        .unwrap();
    assert!(fields.contains("revisionId: String!"));
    assert!(fields.contains("snapshotId: String!"));
    for field in [
        "forumStorefrontTopicQuoteRevision(",
        "forumStorefrontReplyQuoteRevision(",
        "forumStorefrontTopicCurrentRevision(",
        "forumStorefrontReplyCurrentRevision(",
        "forumQuoteContent(",
        "forumQuoteContentOwner(",
    ] {
        assert!(sdl.contains(field), "missing revision contract {field}");
    }
}

#[test]
fn quote_content_openapi_exposes_both_exact_read_routes() {
    let document = rustok_forum::openapi::openapi_document();
    for suffix in ["", "/owner"] {
        let path =
            format!("/api/forum/quotes/{{target_kind}}/{{target_id}}/{{revision_id}}{suffix}");
        let operation = document
            .paths
            .paths
            .get(&path)
            .and_then(|item| item.get.as_ref())
            .expect("exact quote read must be registered");
        for status in ["200", "400", "403", "404", "500"] {
            assert!(
                operation.responses.responses.contains_key(status),
                "{path}: missing {status}"
            );
        }
    }
}

#[test]
fn quote_transports_share_context_gate_and_native_transactional_settings() {
    let rest = include_str!("../src/controllers/quote_content.rs");
    let graphql = include_str!("../src/graphql/quote_query.rs");
    let native = include_str!("../storefront/src/transport/native_server_adapter.rs");
    let native_quote = native
        .split("async fn resolve_quote_content_native(")
        .nth(1)
        .expect("native quote resolver")
        .split("#[server(")
        .next()
        .unwrap();
    assert_eq!(rest.matches("validate_quote_read_context(").count(), 2);
    assert_eq!(graphql.matches("validate_quote_read_context(").count(), 2);
    assert!(native_quote.contains("validate_quote_read_context("));
    assert!(native_quote.contains("SharedStaticModuleSettingsReader"));
    assert!(native_quote.contains("SharedStaticModuleSettingsTransactionReader"));
    assert!(native_quote.contains("ForumQuoteContentReadService::new("));
}

#[tokio::test]
async fn quote_revision_uses_global_relation_primary_key_scoped_to_exact_target_and_locale() {
    let mut options = ConnectOptions::new(format!(
        "sqlite:file:forum_quote_revision_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    ));
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await.expect("sqlite");
    db.execute_unprepared(
        "CREATE TABLE forum_relation_revisions (\
            revision_id INTEGER PRIMARY KEY, tenant_id TEXT NOT NULL, target_kind TEXT NOT NULL, \
            target_id TEXT NOT NULL, locale TEXT NOT NULL)",
    )
    .await
    .expect("relation fixture table");
    db.execute_unprepared(
        "CREATE TABLE forum_topic_revisions (\
            id INTEGER PRIMARY KEY, tenant_id TEXT NOT NULL, topic_id TEXT NOT NULL)",
    )
    .await
    .expect("content fixture table");

    let tenant = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    let topic_id = Uuid::new_v4();
    let reply_id = Uuid::new_v4();
    let other_topic_id = Uuid::new_v4();
    for (revision, scope_tenant, kind, target, locale) in [
        (1_i64, tenant, "topic", other_topic_id, "en"),
        (12, foreign_tenant, "topic", topic_id, "en"),
        (13, tenant, "reply", reply_id, "en"),
        (40, tenant, "topic", topic_id, "en"),
        (41, tenant, "topic", topic_id, "ru"),
        (42, tenant, "reply", topic_id, "en"),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO forum_relation_revisions \
             (revision_id, tenant_id, target_kind, target_id, locale) \
             VALUES (?, ?, ?, ?, ?)",
            [
                revision.into(),
                scope_tenant.into(),
                kind.into(),
                target.into(),
                locale.into(),
            ],
        ))
        .await
        .expect("relation fixture");
    }

    let service = RevisionService::new(db);
    assert_eq!(
        service
            .current_quote_revision(tenant, ForumContentTarget::topic(topic_id), "en")
            .await
            .unwrap(),
        Some(40)
    );
    assert_eq!(
        service
            .current_quote_revision(tenant, ForumContentTarget::topic(topic_id), "ru")
            .await
            .unwrap(),
        Some(41)
    );
    assert_eq!(
        service
            .current_quote_revision(tenant, ForumContentTarget::reply(reply_id), "en")
            .await
            .unwrap(),
        Some(13)
    );
    assert_eq!(
        service
            .current_quote_revision(tenant, ForumContentTarget::reply(reply_id), "ru")
            .await
            .unwrap(),
        None
    );
    // Reactions' next content version is not the quote relation primary key.
    assert_eq!(
        service
            .current_topic_revision(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                topic_id
            )
            .await
            .unwrap(),
        1
    );
}

#[tokio::test]
async fn ordinary_resource_read_cannot_access_history_or_relation_snapshots() {
    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    // No tables: denial must precede all persistence reads.
    let tenant = Uuid::new_v4();
    let target = Uuid::new_v4();
    let revisions = RevisionService::new(db.clone());
    let relations = ForumRelationReadService::new(db);
    let read_only = SecurityContext::from_permission_snapshot(
        Some(Uuid::new_v4()),
        &[
            Permission::FORUM_TOPICS_READ,
            Permission::FORUM_REPLIES_READ,
        ],
    );
    for security in [SecurityContext::public_read(), read_only] {
        assert_eq!(
            revisions
                .list_topic_revisions(tenant, target, None, 10, security.clone())
                .await
                .unwrap_err()
                .stable_code(),
            "FORUM_FORBIDDEN"
        );
        assert_eq!(
            revisions
                .list_reply_revisions(tenant, target, None, 10, security.clone())
                .await
                .unwrap_err()
                .stable_code(),
            "FORUM_FORBIDDEN"
        );
        for kind in ["topic", "reply"] {
            assert_eq!(
                relations
                    .get(
                        tenant,
                        security.clone(),
                        ForumRelationSnapshotQuery {
                            target_kind: kind.into(),
                            target_id: target,
                            locale: "en".into(),
                            revision_id: None,
                        }
                    )
                    .await
                    .unwrap_err()
                    .stable_code(),
                "FORUM_FORBIDDEN"
            );
        }
    }
}

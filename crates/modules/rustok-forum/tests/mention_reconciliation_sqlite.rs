use rustok_core::{MigrationSource, SecurityContext, UserRole};
use rustok_forum::{ForumMentionDriftKind, ForumMentionReconciliationService, ForumModule};
use rustok_outbox::OutboxModule;
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

async fn setup_db() -> DatabaseConnection {
    let mut opt = ConnectOptions::new("sqlite::memory:".to_string());
    opt.max_connections(1);
    let db = Database::connect(opt)
        .await
        .expect("in-memory sqlite should connect");

    let manager = SchemaManager::new(&db);
    for migration in OutboxModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("outbox migration should apply");
    }
    for migration in TaxonomyModule.migrations() {
        migration
            .up(&manager)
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
    flex::cache_generation::create_field_definition_cache_generation_table(&manager)
        .await
        .expect("Flex generation prerequisite");
    for migration in ForumModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("forum migration should apply");
    }

    db
}

fn sql_uuid(id: Uuid) -> String {
    format!("X'{}'", id.simple().to_string().to_uppercase())
}

async fn seed_category(db: &DatabaseConnection, tenant_id: Uuid, category_id: Uuid) {
    db.execute_unprepared(&format!(
        "INSERT INTO forum_categories \
         (id, tenant_id, moderated, topic_count, reply_count) \
         VALUES ({}, {}, 0, 0, 0)",
        sql_uuid(category_id),
        sql_uuid(tenant_id),
    ))
    .await
    .expect("category seed should succeed");
}

async fn seed_topic(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    category_id: Uuid,
    topic_id: Uuid,
    author_id: Uuid,
    locale: &str,
) {
    db.execute_unprepared(&format!(
        "INSERT INTO forum_topics \
         (id, tenant_id, category_id, author_id, status, metadata, is_pinned, is_locked, reply_count) \
         VALUES ({}, {}, {}, {}, 'open', '{{}}', 0, 0, 0); \
         INSERT INTO forum_topic_translations \
         (id, topic_id, tenant_id, locale, title, slug, body) \
         VALUES ({}, {}, {}, '{}', 'Topic', 'topic-{topic_id}', 'Topic body')",
        sql_uuid(topic_id),
        sql_uuid(tenant_id),
        sql_uuid(category_id),
        sql_uuid(author_id),
        sql_uuid(Uuid::new_v4()),
        sql_uuid(topic_id),
        sql_uuid(tenant_id),
        locale,
    ))
    .await
    .expect("topic seed should succeed");
}

async fn seed_relation_revision(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    revision_id: i64,
    target_kind: &str,
    target_id: Uuid,
    locale: &str,
    fingerprint: &str,
) {
    db.execute_unprepared(&format!(
        "INSERT INTO forum_relation_revisions \
         (revision_id, tenant_id, target_kind, target_id, locale, projection_fingerprint, created_at) \
         VALUES ({}, {}, '{}', {}, '{}', '{}', CURRENT_TIMESTAMP)",
        revision_id,
        sql_uuid(tenant_id),
        target_kind,
        sql_uuid(target_id),
        locale,
        fingerprint,
    ))
    .await
    .expect("relation revision seed should succeed");
}

async fn seed_user_mention(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    source_kind: &str,
    source_id: Uuid,
    source_locale: &str,
    source_revision_id: i64,
    mentioned_user_id: Uuid,
    handle: &str,
) {
    db.execute_unprepared(&format!(
        "INSERT INTO forum_user_mentions \
         (tenant_id, source_kind, source_id, source_locale, source_revision_id, mentioned_user_id, handle_snapshot, created_at) \
         VALUES ({}, '{}', {}, '{}', {}, {}, '{}', CURRENT_TIMESTAMP)",
        sql_uuid(tenant_id),
        source_kind,
        sql_uuid(source_id),
        source_locale,
        source_revision_id,
        sql_uuid(mentioned_user_id),
        handle,
    ))
    .await
    .expect("user mention seed should succeed");
}

#[tokio::test]
async fn mention_reconciliation_requires_manage_permissions() {
    let db = setup_db().await;
    let service = ForumMentionReconciliationService::new(db);
    let tenant_id = Uuid::new_v4();

    // 1. Customer rejected
    let customer = SecurityContext::new(UserRole::Customer, Some(Uuid::new_v4()));
    let err = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &customer,
            None,
            None,
        )
        .await
        .expect_err("customer must be rejected");
    assert!(matches!(err, rustok_forum::ForumError::Forbidden(_)));

    // 2. Anonymous rejected
    let anonymous = SecurityContext::new(UserRole::Customer, None);
    let err = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &anonymous,
            None,
            None,
        )
        .await
        .expect_err("anonymous must be rejected");
    assert!(matches!(err, rustok_forum::ForumError::Forbidden(_)));

    // 3. Admin succeeds
    let admin = SecurityContext::system();
    let report = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .expect("admin should succeed");
    assert!(report.is_clean());
}

#[tokio::test]
async fn mention_reconciliation_detects_clean_state_and_all_drifts_sqlite() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let user1 = Uuid::new_v4();
    let cat_id = Uuid::new_v4();
    let top1 = Uuid::new_v4();

    seed_category(&db, tenant_id, cat_id).await;
    seed_topic(&db, tenant_id, cat_id, top1, author_id, "en").await;

    // Clean relation revision #1 pointing to top1 in "en" with valid fingerprint
    let clean_fingerprint = "0".repeat(64);
    // The canonical translation capture trigger already creates revision 1.
    // Attach the fixture mention to that real immutable revision.
    seed_user_mention(&db, tenant_id, "topic", top1, "en", 1, user1, "alice").await;

    let service = ForumMentionReconciliationService::new(db.clone());
    let admin = SecurityContext::system();

    // 1. Clean check
    let clean = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .expect("clean report");
    assert!(clean.is_clean());
    assert_eq!(clean.drift_count(), 0);
    assert_eq!(clean.inspected_relation_revisions, 1);
    assert_eq!(clean.inspected_mention_revisions, 1);

    // Drop validation triggers to simulate drifted states
    db.execute_unprepared("DROP TRIGGER IF EXISTS forum_relation_revision_source_guard;")
        .await
        .unwrap();
    db.execute_unprepared("DROP TRIGGER IF EXISTS forum_user_mentions_source_guard;")
        .await
        .unwrap();
    // Corrupt evidence deliberately for the diagnostic only. The production
    // revision-to-content mapping rejects a missing source as well.
    db.execute_unprepared("DROP TRIGGER IF EXISTS forum_relation_revision_quote_content_map;")
        .await
        .unwrap();

    // 2. SourceUnavailable drift: revision pointing to non-existent topic translation
    let missing_top_id = Uuid::new_v4();
    seed_relation_revision(
        &db,
        tenant_id,
        2,
        "topic",
        missing_top_id,
        "en",
        &clean_fingerprint,
    )
    .await;
    seed_user_mention(
        &db,
        tenant_id,
        "topic",
        missing_top_id,
        "en",
        2,
        user1,
        "bob",
    )
    .await;

    let drift1 = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .expect("drift report 1");
    let d1 = drift1
        .drifts
        .iter()
        .find(|d| d.kind == ForumMentionDriftKind::SourceUnavailable)
        .expect("SourceUnavailable should be detected");
    assert_eq!(d1.revision_id, 2);
    assert_eq!(d1.source_id, missing_top_id);

    // 3. ChildSourceMismatch drift: user mention has different source_locale than parent revision
    seed_relation_revision(&db, tenant_id, 3, "topic", top1, "en", &clean_fingerprint).await;
    // user mention says source_locale = "fr" while revision has locale = "en"
    seed_user_mention(&db, tenant_id, "topic", top1, "fr", 3, user1, "carol").await;

    let drift2 = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .expect("drift report 2");
    let d2 = drift2
        .drifts
        .iter()
        .find(|d| d.kind == ForumMentionDriftKind::ChildSourceMismatch)
        .expect("ChildSourceMismatch should be detected");
    assert_eq!(d2.revision_id, 3);

    // 4. A 64-character non-hex fingerprint passes the physical length check but is invalid evidence.
    seed_relation_revision(&db, tenant_id, 4, "topic", top1, "en", &"z".repeat(64)).await;
    seed_user_mention(&db, tenant_id, "topic", top1, "en", 4, user1, "dave").await;

    let drift3 = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .expect("drift report 3");
    let d3 = drift3
        .drifts
        .iter()
        .find(|d| d.kind == ForumMentionDriftKind::ProjectionFingerprintInvalid)
        .expect("ProjectionFingerprintInvalid should be detected");
    assert_eq!(d3.revision_id, 4);
    // Physical length permits noncanonical locale syntax; the report must
    // diagnose it rather than silently normalizing the stored evidence.
    seed_relation_revision(
        &db,
        tenant_id,
        5,
        "topic",
        top1,
        "en_us",
        &clean_fingerprint,
    )
    .await;
    seed_user_mention(&db, tenant_id, "topic", top1, "en_us", 5, user1, "locale").await;

    // The aggregate mention bound belongs to the report independently of
    // individual-row persistence constraints.
    seed_relation_revision(&db, tenant_id, 6, "topic", top1, "en", &clean_fingerprint).await;
    for i in 0..=rustok_forum::mentions::FORUM_MAX_MENTION_TARGETS_PER_REVISION {
        seed_user_mention(
            &db,
            tenant_id,
            "topic",
            top1,
            "en",
            6,
            Uuid::new_v4(),
            &format!("user-{i}"),
        )
        .await;
    }
    let all = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .unwrap();
    assert!(
        all.drifts
            .iter()
            .any(|drift| drift.kind == ForumMentionDriftKind::LocaleInvalid
                && drift.revision_id == 5)
    );
    assert!(all.drifts.iter().any(|drift| drift.kind
        == ForumMentionDriftKind::TargetLimitExceeded
        && drift.revision_id == 6));
    let foreign = service
        .report_page(
            rustok_api::StorageScope::try_from(Uuid::new_v4()).unwrap(),
            &admin,
            None,
            None,
        )
        .await
        .unwrap();
    assert!(foreign.is_clean() && foreign.inspected_relation_revisions == 0);
}

#[tokio::test]
async fn mention_reconciliation_pagination_sqlite() {
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let user_id = Uuid::new_v4();
    let cat_id = Uuid::new_v4();
    let top_id = Uuid::new_v4();

    seed_category(&db, tenant_id, cat_id).await;
    seed_topic(&db, tenant_id, cat_id, top_id, author_id, "en").await;

    let clean_fingerprint = "0".repeat(64);
    // Revision 1 was captured automatically by the owner. Materialize two more.
    for rev_id in 1..=3 {
        if rev_id > 1 {
            seed_relation_revision(
                &db,
                tenant_id,
                rev_id,
                "topic",
                top_id,
                "en",
                &clean_fingerprint,
            )
            .await;
        }
        seed_user_mention(
            &db,
            tenant_id,
            "topic",
            top_id,
            "en",
            rev_id,
            user_id,
            &format!("user{rev_id}"),
        )
        .await;
    }

    let service = ForumMentionReconciliationService::new(db);
    let admin = SecurityContext::system();

    // Page 1: limit 2
    let page1 = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            Some(2),
            None,
        )
        .await
        .expect("page 1");
    assert_eq!(page1.effective_limit, 2);
    assert_eq!(page1.inspected_relation_revisions, 2);
    assert!(page1.has_more_relation_revisions);
    assert_eq!(page1.relation_cursor, Some(2));

    // Page 2: after cursor 2
    let page2 = service
        .report_page(
            rustok_api::StorageScope::try_from(tenant_id).unwrap(),
            &admin,
            Some(2),
            page1.relation_cursor,
        )
        .await
        .expect("page 2");
    assert_eq!(page2.inspected_relation_revisions, 1);
    assert!(!page2.has_more_relation_revisions);
    assert_eq!(page2.relation_cursor, Some(3));
}

#[tokio::test]
async fn automatic_content_revision_preserves_quotes_and_mentions_without_duplicate_events_sqlite()
{
    let db = setup_db().await;
    let tenant_id = Uuid::new_v4();
    let author_id = Uuid::new_v4();
    let mentioned_user_id = Uuid::new_v4();
    let category_id = Uuid::new_v4();
    let source_topic_id = Uuid::new_v4();
    let quoted_topic_id = Uuid::new_v4();

    seed_category(&db, tenant_id, category_id).await;
    seed_topic(
        &db,
        tenant_id,
        category_id,
        source_topic_id,
        author_id,
        "en",
    )
    .await;
    seed_topic(
        &db,
        tenant_id,
        category_id,
        quoted_topic_id,
        author_id,
        "en",
    )
    .await;

    let target_revision_row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT MAX(revision_id) AS revision_id \
             FROM forum_relation_revisions \
             WHERE tenant_id = ? AND target_kind = 'topic' AND target_id = ? AND locale = 'en'",
            [tenant_id.into(), quoted_topic_id.into()],
        ))
        .await
        .expect("target revision query should succeed")
        .expect("target revision should exist");
    let quoted_revision_id: i64 = target_revision_row
        .try_get("", "revision_id")
        .expect("target revision ID");

    // A materialized relation revision is the stable source for the automatic
    // trigger-created revision. Its children are immutable projections.
    let materialized_revision_id = 10_000_i64;
    let fingerprint = "a".repeat(64);
    seed_relation_revision(
        &db,
        tenant_id,
        materialized_revision_id,
        "topic",
        source_topic_id,
        "en",
        &fingerprint,
    )
    .await;
    seed_user_mention(
        &db,
        tenant_id,
        "topic",
        source_topic_id,
        "en",
        materialized_revision_id,
        mentioned_user_id,
        "alice",
    )
    .await;

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO forum_audience_mentions \
         (tenant_id, source_kind, source_id, source_locale, source_revision_id, audience, created_at) \
         VALUES (?, 'topic', ?, 'en', ?, 'moderators', CURRENT_TIMESTAMP)",
        [
            tenant_id.into(),
            source_topic_id.into(),
            materialized_revision_id.into(),
        ],
    ))
    .await
    .expect("audience mention seed should succeed");

    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO forum_quotes \
         (tenant_id, source_kind, source_id, source_locale, source_revision_id, \
          quoted_kind, quoted_id, quoted_revision_id, created_at) \
         VALUES (?, 'topic', ?, 'en', ?, 'topic', ?, ?, CURRENT_TIMESTAMP)",
        [
            tenant_id.into(),
            source_topic_id.into(),
            materialized_revision_id.into(),
            quoted_topic_id.into(),
            quoted_revision_id.into(),
        ],
    ))
    .await
    .expect("quote relation seed should succeed");

    // Model the two notification events emitted when the original relation was
    // admitted. The database copy trigger must not emit them a second time.
    db.execute_unprepared(&format!(
        "INSERT INTO forum_domain_events \
         (event_id, tenant_id, aggregate_type, aggregate_id, event_type, schema_version, actor_id, payload) \
         VALUES \
         (randomblob(16), {}, 'topic', {}, 'forum.mention.user_added', 1, {}, \
          json_object('source_kind', 'topic', 'source_id', lower(hex({})), 'source_revision_id', {}, 'mentioned_user_id', lower(hex({})))), \
         (randomblob(16), {}, 'topic', {}, 'forum.mention.audience_added', 1, {}, \
          json_object('source_kind', 'topic', 'source_id', lower(hex({})), 'source_revision_id', {}, 'audience', 'moderators'))",
        sql_uuid(tenant_id),
        sql_uuid(source_topic_id),
        sql_uuid(author_id),
        sql_uuid(source_topic_id),
        materialized_revision_id,
        sql_uuid(mentioned_user_id),
        sql_uuid(tenant_id),
        sql_uuid(source_topic_id),
        sql_uuid(author_id),
        sql_uuid(source_topic_id),
        materialized_revision_id,
    ))
    .await
    .expect("original mention events should be inserted");

    let events_before = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS event_count FROM forum_domain_events \
             WHERE tenant_id = ? AND aggregate_id = ? \
               AND event_type IN ('forum.mention.user_added', 'forum.mention.audience_added')",
            [tenant_id.into(), source_topic_id.into()],
        ))
        .await
        .expect("mention event count query should succeed")
        .expect("mention event count row");
    let events_before: i64 = events_before
        .try_get("", "event_count")
        .expect("mention event count");
    assert_eq!(events_before, 2);

    // This content write creates an unmaterialized relation revision in a DB
    // trigger. It must copy existing relation children and leave notification
    // history untouched.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "UPDATE forum_topic_translations SET body = ? \
         WHERE tenant_id = ? AND topic_id = ? AND locale = 'en'",
        [
            "Edited source body".into(),
            tenant_id.into(),
            source_topic_id.into(),
        ],
    ))
    .await
    .expect("automatic content revision should succeed");

    let automatic_revision_row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT MAX(revision_id) AS revision_id \
             FROM forum_relation_revisions \
             WHERE tenant_id = ? AND target_kind = 'topic' AND target_id = ? AND locale = 'en'",
            [tenant_id.into(), source_topic_id.into()],
        ))
        .await
        .expect("automatic revision query should succeed")
        .expect("automatic revision should exist");
    let automatic_revision_id: i64 = automatic_revision_row
        .try_get("", "revision_id")
        .expect("automatic revision ID");
    assert!(automatic_revision_id > materialized_revision_id);

    let copied_user_count = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS row_count FROM forum_user_mentions \
             WHERE tenant_id = ? AND source_revision_id = ?",
            [tenant_id.into(), automatic_revision_id.into()],
        ))
        .await
        .expect("copied user mention query should succeed")
        .expect("copied user mention count row");
    let copied_user_count: i64 = copied_user_count
        .try_get("", "row_count")
        .expect("copied user mention count");
    assert_eq!(copied_user_count, 1);

    let copied_audience_count = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS row_count FROM forum_audience_mentions \
             WHERE tenant_id = ? AND source_revision_id = ?",
            [tenant_id.into(), automatic_revision_id.into()],
        ))
        .await
        .expect("copied audience mention query should succeed")
        .expect("copied audience mention count row");
    let copied_audience_count: i64 = copied_audience_count
        .try_get("", "row_count")
        .expect("copied audience mention count");
    assert_eq!(copied_audience_count, 1);

    let copied_quote = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT quoted_revision_id FROM forum_quotes \
             WHERE tenant_id = ? AND source_revision_id = ?",
            [tenant_id.into(), automatic_revision_id.into()],
        ))
        .await
        .expect("copied quote query should succeed")
        .expect("copied quote should exist");
    let copied_quoted_revision_id: i64 = copied_quote
        .try_get("", "quoted_revision_id")
        .expect("copied quoted revision ID");
    assert_eq!(copied_quoted_revision_id, quoted_revision_id);

    let events_after = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS event_count FROM forum_domain_events \
             WHERE tenant_id = ? AND aggregate_id = ? \
               AND event_type IN ('forum.mention.user_added', 'forum.mention.audience_added')",
            [tenant_id.into(), source_topic_id.into()],
        ))
        .await
        .expect("mention event count query should succeed")
        .expect("mention event count row");
    let events_after: i64 = events_after
        .try_get("", "event_count")
        .expect("mention event count");
    assert_eq!(events_after, events_before);
}

mod support;

use std::time::Duration;

use rustok_api::{PortActor, PortContext, PortErrorKind};
use rustok_core::MigrationSource;
use rustok_social_graph::{
    SetSocialRelationCommand, SocialGraphCommandPort, SocialGraphFollowBatchRequest,
    SocialGraphFollowReadPort, SocialGraphModule, SocialGraphPairRequest,
    SocialGraphPrivacyReadPort, SocialGraphService, SocialRelationKind,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

#[tokio::test]
async fn follow_state_read_retains_revision_for_conflict_recovery() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let target_id = Uuid::new_v4();
    let other_id = Uuid::new_v4();
    insert_identity(&db, tenant_id, actor_id).await;
    insert_identity(&db, tenant_id, target_id).await;
    insert_identity(&db, tenant_id, other_id).await;

    let service = support::write_service(db);
    let initial = SocialGraphFollowReadPort::source_follow_state(
        &service,
        user_context(tenant_id, actor_id, "follow-state-initial"),
        SocialGraphPairRequest {
            source_user_id: actor_id,
            target_user_id: target_id,
        },
    )
    .await
    .expect("missing relation should resolve as an inactive state");
    assert!(!initial.following);
    assert_eq!(initial.revision, None);

    let followed = SocialGraphCommandPort::set_relation(
        &service,
        user_context(tenant_id, actor_id, "follow-state-create"),
        SetSocialRelationCommand {
            source_user_id: actor_id,
            target_user_id: target_id,
            relation_kind: SocialRelationKind::Follow,
            active: true,
            expected_revision: None,
        },
    )
    .await
    .expect("follow relation should be created");
    assert_eq!(followed.revision, 1);

    let active = SocialGraphFollowReadPort::source_follow_state(
        &service,
        user_context(tenant_id, actor_id, "follow-state-active"),
        SocialGraphPairRequest {
            source_user_id: actor_id,
            target_user_id: target_id,
        },
    )
    .await
    .expect("active state should resolve");
    assert!(active.following);
    assert_eq!(active.revision, Some(1));

    SocialGraphCommandPort::set_relation(
        &service,
        user_context(tenant_id, actor_id, "follow-state-deactivate"),
        SetSocialRelationCommand {
            source_user_id: actor_id,
            target_user_id: target_id,
            relation_kind: SocialRelationKind::Follow,
            active: false,
            expected_revision: active.revision,
        },
    )
    .await
    .expect("unfollow should accept the recovered revision");

    let inactive = SocialGraphFollowReadPort::source_follow_state(
        &service,
        user_context(tenant_id, actor_id, "follow-state-inactive"),
        SocialGraphPairRequest {
            source_user_id: actor_id,
            target_user_id: target_id,
        },
    )
    .await
    .expect("inactive relation should retain its revision");
    assert!(!inactive.following);
    assert_eq!(inactive.revision, Some(2));

    let mismatch = SocialGraphFollowReadPort::source_follow_state(
        &service,
        user_context(tenant_id, other_id, "follow-state-mismatch"),
        SocialGraphPairRequest {
            source_user_id: actor_id,
            target_user_id: target_id,
        },
    )
    .await
    .expect_err("user actors must own the follow source");
    assert_eq!(mismatch.kind, PortErrorKind::Forbidden);
}

#[tokio::test]
async fn authoritative_reads_honor_deadline_while_waiting_for_a_connection() {
    let db = setup().await;
    let service = SocialGraphService::new(db.clone());
    let tenant = Uuid::new_v4();
    let source = Uuid::new_v4();
    let target = Uuid::new_v4();
    let pair = SocialGraphPairRequest::new(source, target).unwrap();
    let targets = SocialGraphFollowBatchRequest::new(source, vec![target]).unwrap();
    let context = || user_context(tenant, source, "read").with_deadline(Duration::from_millis(30));
    let held = db.begin().await.expect("reserve the only connection");

    let (block, mute, follows, batch, state) =
        tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(
                SocialGraphPrivacyReadPort::blocks_between(&service, context(), pair),
                SocialGraphPrivacyReadPort::source_mutes_target(&service, context(), pair),
                SocialGraphPrivacyReadPort::source_follows_target(&service, context(), pair),
                SocialGraphPrivacyReadPort::source_follows_targets(&service, context(), targets),
                SocialGraphFollowReadPort::source_follow_state(&service, context(), pair),
            )
        })
        .await
        .expect("all owner reads must honor the shorter caller deadline");

    for error in [
        block.expect_err("blocked relation is unknown"),
        mute.expect_err("muted relation is unknown"),
        follows.expect_err("follow relation is unknown"),
        batch.expect_err("follow batch is unknown"),
        state.expect_err("revision-bearing follow state is unknown"),
    ] {
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "port.deadline_exceeded");
        assert!(error.retryable);
    }

    held.rollback().await.expect("release the connection");
    let state = SocialGraphFollowReadPort::source_follow_state(
        &service,
        user_context(tenant, source, "retry"),
        pair,
    )
    .await
    .expect("a fresh read should acquire the released connection");
    assert!(!state.following);
    assert_eq!(state.revision, None);
}

async fn setup() -> DatabaseConnection {
    let mut options = ConnectOptions::new("sqlite::memory:");
    options.max_connections(1);
    let db = Database::connect(options)
        .await
        .expect("SQLite should connect");
    db.execute_unprepared(
        "PRAGMA foreign_keys = ON; CREATE TABLE tenants (id TEXT PRIMARY KEY NOT NULL); CREATE TABLE users (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, FOREIGN KEY (tenant_id) REFERENCES tenants(id) ON DELETE CASCADE);",
    )
    .await
    .expect("identity fixture should migrate");
    support::migrate_outbox(&db).await;
    let manager = SchemaManager::new(&db);
    for migration in SocialGraphModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("social graph migration should apply");
    }
    db
}

async fn insert_identity(db: &DatabaseConnection, tenant_id: Uuid, user_id: Uuid) {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT OR IGNORE INTO tenants (id) VALUES (?)",
        [tenant_id.into()],
    ))
    .await
    .expect("tenant should insert");
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
        [user_id.into(), tenant_id.into()],
    ))
    .await
    .expect("user should insert");
}

fn user_context(tenant_id: Uuid, actor_id: Uuid, key: &str) -> PortContext {
    PortContext::new(
        tenant_id.to_string(),
        PortActor::user(actor_id.to_string()),
        "en",
        Uuid::new_v4().to_string(),
    )
    .with_deadline(Duration::from_secs(1))
    .with_idempotency_key(key)
}

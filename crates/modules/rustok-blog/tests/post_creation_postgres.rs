#[path = "support/parity.rs"]
pub mod parity;
#[path = "support/postgres.rs"]
mod postgres_support;
mod support;
#[path = "support/transport.rs"]
pub mod transport;

use std::{sync::Arc, time::Duration};

use parity::{Api, Client, draft, patch};
use rustok_api::{Permission, RichTextDocument};
use rustok_blog::{BlogError, BlogPublicError, CreatePostInput, PostService};
use rustok_core::{SecurityContext, UserRole};
use rustok_outbox::{OutboxTransport, TransactionalEventBus};
use rustok_test_utils::{postgres_fixture::with_postgres_database, unique_postgres_database_name};
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serde_json::{Value, json};
use uuid::Uuid;

fn service(db: DatabaseConnection) -> PostService {
    PostService::new(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db))),
    )
}

fn input(slug: &str) -> CreatePostInput {
    CreatePostInput {
        command_id: Uuid::new_v4(),
        locale: "en".into(),
        title: "Replayable post".into(),
        content: RichTextDocument::single_paragraph("Original body"),
        excerpt: None,
        slug: Some(slug.into()),
        publish: false,
        tags: vec![],
        category_id: None,
        featured_image_url: None,
        seo_title: None,
        seo_description: None,
        channel_slugs: None,
        metadata: None,
        scheduled_at: None,
    }
}

async fn cardinalities(db: &DatabaseConnection) -> (i64, i64) {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT (SELECT COUNT(*) FROM blog_posts)::bigint AS posts, \
             (SELECT COUNT(*) FROM sys_events)::bigint AS events",
        ))
        .await
        .unwrap()
        .unwrap();
    (
        row.try_get("", "posts").unwrap(),
        row.try_get("", "events").unwrap(),
    )
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn concurrent_creation_retries_commit_one_identity_and_one_event() {
    let control_url = postgres_support::postgres_database_url().unwrap();
    let name = unique_postgres_database_name("blog_create_replay");
    with_postgres_database(&control_url, &name, |fixture| async move {
        let db = fixture.connection();
        support::apply_blog_schema(&db).await.unwrap();
        let tenant = Uuid::new_v4();
        let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let command = input("creation-replay");

        // A real database lock pauses the first owner after durable admission
        // and before its first row write. No sleep is used as concurrency proof.
        let lock = db.begin().await.unwrap();
        lock.execute_unprepared("LOCK TABLE blog_posts IN SHARE MODE")
            .await
            .unwrap();
        let application = format!("blog_create_{}", Uuid::new_v4().simple());
        let worker = fixture.connect_single_session().await.unwrap();
        worker
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT set_config('application_name', $1, false)",
                [application.clone().into()],
            ))
            .await
            .unwrap();
        let worker_actor = actor.clone();
        let worker_command = command.clone();
        let mut first = tokio::task::JoinSet::new();
        first.spawn(async move {
            service(worker)
                .create_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    worker_actor,
                    worker_command,
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let waiting = db
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "SELECT COUNT(*)::bigint AS count FROM pg_stat_activity \
                         WHERE application_name = $1 AND wait_event_type = 'Lock' \
                         AND query ILIKE '%INSERT%blog_posts%'",
                        [application.clone().into()],
                    ))
                    .await
                    .unwrap()
                    .unwrap()
                    .try_get::<i64>("", "count")
                    .unwrap();
                if waiting == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("creation must be blocked at its real owner INSERT");
        let duplicate = tokio::time::timeout(
            Duration::from_secs(5),
            service(db.clone()).create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                actor.clone(),
                command.clone(),
            ),
        )
        .await
        .expect("duplicate must not wait for the blocked owner write")
        .expect_err("an active receipt must not admit another creation");
        assert!(!matches!(&duplicate, BlogError::CreationRejected(_)));
        assert_eq!(BlogPublicError::from(duplicate).status, 503);
        assert_eq!(cardinalities(&db).await, (0, 0));
        lock.commit().await.unwrap();
        let id = tokio::time::timeout(Duration::from_secs(10), first.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(cardinalities(&db).await, (1, 1));

        // Reconstruct the service and pool to prove durable response replay,
        // with Create-only authority and no surviving command-local memory.
        let restarted = service(fixture.connect().await.unwrap());
        let creator = SecurityContext::from_permissions(
            UserRole::Admin,
            actor.user_id,
            [Permission::BLOG_POSTS_CREATE],
        );
        assert_eq!(
            restarted
                .create_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    creator.clone(),
                    command.clone()
                )
                .await
                .unwrap(),
            id
        );
        assert_eq!(cardinalities(&db).await, (1, 1));
        let mut changed = command;
        changed.title = "Different payload".into();
        let error = restarted
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                creator,
                changed,
            )
            .await
            .unwrap_err();
        assert_eq!(BlogPublicError::from(error).status, 409);
        assert_eq!(cardinalities(&db).await, (1, 1));
        Ok::<(), std::convert::Infallible>(())
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn creation_outbox_failure_rolls_back_and_allows_the_same_command() {
    let control_url = postgres_support::postgres_database_url().unwrap();
    let name = unique_postgres_database_name("blog_create_rollback");
    with_postgres_database(&control_url, &name, |fixture| async move {
        let db = fixture.connection();
        support::apply_blog_schema(&db).await.unwrap();
        db.execute_unprepared(
            "CREATE FUNCTION reject_creation_event() RETURNS trigger LANGUAGE plpgsql AS $$ \
             BEGIN RAISE EXCEPTION 'injected outbox failure'; END $$; \
             CREATE TRIGGER reject_creation_event BEFORE INSERT ON sys_events \
             FOR EACH ROW EXECUTE FUNCTION reject_creation_event()",
        )
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let actor = SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()));
        let command = input("creation-rollback");
        let posts = service(db.clone());
        let error = posts
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                actor.clone(),
                command.clone(),
            )
            .await
            .unwrap_err();
        assert!(!matches!(error, BlogError::CreationRejected(_)));
        assert_eq!(cardinalities(&db).await, (0, 0));
        db.execute_unprepared("DROP TRIGGER reject_creation_event ON sys_events")
            .await
            .unwrap();
        let id = posts
            .create_post(
                rustok_api::StorageScope::try_from(tenant).unwrap(),
                actor.clone(),
                command.clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            posts
                .create_post(
                    rustok_api::StorageScope::try_from(tenant).unwrap(),
                    actor,
                    command
                )
                .await
                .unwrap(),
            id
        );
        assert_eq!(cardinalities(&db).await, (1, 1));
        Ok::<(), std::convert::Infallible>(())
    })
    .await
    .unwrap();
}

async fn session_id(client: &Client) -> i32 {
    client
        .db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_backend_pid() AS pid",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "pid")
        .unwrap()
}

async fn wait_for_writers(db: &DatabaseConnection, sessions: &[i32]) {
    let sql = "SELECT pid FROM pg_stat_activity WHERE datname = current_database()
               AND state = 'active' AND wait_event_type = 'Lock'
               AND query ILIKE '%blog_posts%' AND cardinality(pg_blocking_pids(pid)) > 0";
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let blocked = db
                .query_all_raw(Statement::from_string(DbBackend::Postgres, sql))
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.try_get::<i32>("", "pid").unwrap())
                .collect::<Vec<_>>();
            if sessions.iter().all(|pid| blocked.contains(pid)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("each named API session must reach the locked Blog write");
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL and disposable-database permission"]
async fn routed_commands_survive_rollback_and_revision_races() {
    let control = postgres_support::postgres_database_url().unwrap();
    let name = unique_postgres_database_name("blog_api_race");
    with_postgres_database(&control, &name, |fixture| async move {
        let db = fixture.connection();
        let client = Client::from(transport::fixture_on(db.clone()).await);
        let rest = client.on(fixture.connect_single_session().await.unwrap());
        let gql = client.on(fixture.connect_single_session().await.unwrap());
        let sessions = [session_id(&rest).await, session_id(&gql).await];
        assert_ne!(sessions[0], sessions[1]);

        // Keep failures inside the owner transaction, after admission on a separate transaction.
        db.execute_unprepared(
            "CREATE FUNCTION reject_blog_event() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN RAISE EXCEPTION 'injected outbox failure'; END $$;
             CREATE TRIGGER reject_blog_event BEFORE INSERT ON sys_events
             FOR EACH ROW EXECUTE FUNCTION reject_blog_event()",
        )
        .await
        .unwrap();
        let key = Uuid::new_v4();
        let input = draft(key);
        gql.create(Api::Graphql, &input)
            .await
            .unwrap_err()
            .check(Api::Graphql, 500, false);
        let observer = client.on(fixture.connect().await.unwrap());
        assert_eq!(observer.counts().await, (0, 0, 1));
        observer.receipt(key, None, "released", Value::Null).await;
        let remnants = observer
            .db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT (SELECT COUNT(*) FROM blog_post_translations) +
                    (SELECT COUNT(*) FROM blog_post_routes) AS remnants",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(remnants.try_get::<i64>("", "remnants").unwrap(), 0);
        db.execute_unprepared("ALTER TABLE sys_events DISABLE TRIGGER reject_blog_event")
            .await
            .unwrap();

        let lock = db.begin().await.unwrap();
        lock.execute_unprepared("LOCK TABLE blog_posts IN SHARE MODE")
            .await
            .unwrap();
        let mut creator = tokio::task::JoinSet::new();
        let first = rest.clone();
        let original = input.clone();
        creator.spawn(async move { first.create(Api::Rest, &original).await });
        wait_for_writers(&db, &sessions[..1]).await;
        let busy = tokio::time::timeout(Duration::from_secs(5), gql.create(Api::Graphql, &input))
            .await
            .unwrap()
            .unwrap_err();
        busy.check(Api::Graphql, 503, false);
        assert_eq!(busy.code, "EXTERNAL_SERVICE_ERROR");
        assert_eq!(observer.counts().await, (0, 0, 1));
        observer.receipt(key, None, "processing", Value::Null).await;
        lock.commit().await.unwrap();
        let id = tokio::time::timeout(Duration::from_secs(15), creator.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(gql.create(Api::Graphql, &input).await.unwrap(), id);
        observer.receipt(key, None, "completed", json!(id)).await;
        observer.assert_effects(id, 1, 1).await;

        db.execute_unprepared("ALTER TABLE sys_events ENABLE TRIGGER reject_blog_event")
            .await
            .unwrap();
        let edit_key = Uuid::new_v4();
        let first_edit = patch(edit_key, 1, "Recovered");
        rest.edit(Api::Rest, id, &first_edit)
            .await
            .unwrap_err()
            .check(Api::Rest, 500, false);
        let observer = client.on(fixture.connect().await.unwrap());
        observer
            .assert_draft(Api::Graphql, id, "en", 1, "Original", Some("Intro"))
            .await;
        observer
            .receipt(edit_key, Some(id), "released", Value::Null)
            .await;
        observer.assert_effects(id, 1, 2).await;
        db.execute_unprepared("DROP TRIGGER reject_blog_event ON sys_events")
            .await
            .unwrap();

        let lock = db.begin().await.unwrap();
        lock.execute_unprepared("SELECT id FROM blog_posts FOR UPDATE")
            .await
            .unwrap();
        let first = gql.clone();
        let original = first_edit.clone();
        let mut editor = tokio::task::JoinSet::new();
        editor.spawn(async move { first.edit(Api::Graphql, id, &original).await });
        wait_for_writers(&db, &sessions[1..]).await;
        let busy = tokio::time::timeout(
            Duration::from_secs(5),
            rest.edit(Api::Rest, id, &first_edit),
        )
        .await
        .unwrap()
        .unwrap_err();
        busy.check(Api::Rest, 503, false);
        assert_eq!(busy.code, "EXTERNAL_SERVICE_ERROR");
        observer
            .receipt(edit_key, Some(id), "processing", Value::Null)
            .await;
        lock.commit().await.unwrap();
        tokio::time::timeout(Duration::from_secs(15), editor.join_next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .unwrap();
        rest.edit(Api::Rest, id, &first_edit).await.unwrap();
        observer.assert_effects(id, 2, 2).await;
        observer
            .receipt(
                edit_key,
                Some(id),
                "completed",
                json!({"revision":2,"schedule_changed":false}),
            )
            .await;

        let lock = db.begin().await.unwrap();
        lock.execute_unprepared("SELECT id FROM blog_posts FOR UPDATE")
            .await
            .unwrap();
        let mut writers = tokio::task::JoinSet::new();
        for (worker, api, title) in [
            (rest, Api::Rest, "REST winner"),
            (gql, Api::Graphql, "GraphQL winner"),
        ] {
            let command = Uuid::new_v4();
            writers.spawn(async move {
                let result = worker.edit(api, id, &patch(command, 2, title)).await;
                (api, command, title, result)
            });
        }
        wait_for_writers(&db, &sessions).await;
        lock.commit().await.unwrap();
        let observer = client.on(fixture.connect().await.unwrap());
        let mut winner = None;
        let mut failures = 0;
        while let Some(result) = tokio::time::timeout(Duration::from_secs(15), writers.join_next())
            .await
            .unwrap()
        {
            let (api, command, title, result) = result.unwrap();
            let retry = observer
                .edit(api.other(), id, &patch(command, 2, title))
                .await;
            match result {
                Ok(()) => {
                    assert!(winner.replace(title).is_none());
                    retry.unwrap();
                    observer
                        .receipt(
                            command,
                            Some(id),
                            "completed",
                            json!({"revision":3,"schedule_changed":false}),
                        )
                        .await;
                }
                Err(error) => {
                    failures += 1;
                    error.check(api, 409, true);
                    let refusal = retry.unwrap_err();
                    refusal.check(api.other(), 409, true);
                    assert_eq!(error.code, refusal.code);
                    observer
                        .receipt(command, Some(id), "failed", Value::Null)
                        .await;
                }
            }
        }
        assert_eq!(failures, 1);
        let observer = client.on(fixture.connect().await.unwrap());
        for api in parity::BOTH {
            observer
                .assert_draft(api, id, "en", 3, winner.unwrap(), Some("Intro"))
                .await;
        }
        observer.assert_effects(id, 3, 4).await;
        Ok::<(), std::convert::Infallible>(())
    })
    .await
    .unwrap();
}

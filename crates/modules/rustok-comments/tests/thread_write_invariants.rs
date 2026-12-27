use rustok_api::StorageScope;
use rustok_comments::entities::{comment, comment_thread};
use rustok_comments::migrations;
use rustok_comments::{CommentStatus, CommentThreadStatus, CommentsService, CreateCommentInput};
use rustok_core::{SecurityContext, UserRole};
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbErr, EntityTrait,
    PaginatorTrait, QueryFilter, QueryOrder, Set, TransactionTrait,
};
use sea_orm_migration::SchemaManager;
use std::{collections::HashSet, error::Error};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const COMMENTS_TEST_DATABASE_ENV: &str = "RUSTOK_COMMENTS_TEST_DATABASE_URL";

async fn setup_sqlite_database() -> DatabaseConnection {
    let database_url = format!(
        "sqlite:file:comments_thread_write_invariants_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let db = Database::connect(database_url)
        .await
        .expect("SQLite connection should succeed");
    apply_comments_migrations(&db)
        .await
        .expect("comments migrations should apply");
    db
}

async fn apply_comments_migrations(db: &DatabaseConnection) -> Result<(), DbErr> {
    let manager = SchemaManager::new(db);
    for migration in migrations::migrations() {
        migration.up(&manager).await?;
    }
    Ok(())
}

fn author() -> SecurityContext {
    SecurityContext::new(UserRole::Admin, Some(Uuid::new_v4()))
}

fn approved_comment(target_id: Uuid) -> CreateCommentInput {
    CreateCommentInput {
        target_type: "blog_post".into(),
        target_id,
        locale: "en".into(),
        body: rustok_api::RichTextDocument::single_paragraph("Comment"),
        parent_comment_id: None,
        status: CommentStatus::Approved,
    }
}

#[tokio::test]
async fn owner_writes_allocate_positions_and_repair_stale_counts() {
    let db = setup_sqlite_database().await;
    let service = CommentsService::new(db.clone());
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let author = author();
    let input = approved_comment(Uuid::new_v4());
    let first = service
        .create_comment(storage, author.clone(), input.clone())
        .await
        .unwrap();
    let second = service
        .create_comment(storage, author.clone(), input)
        .await
        .unwrap();
    assert_eq!((first.position, second.position), (1, 2));
    assert_eq!(second.thread_id, first.thread_id);

    comment_thread::Entity::update_many()
        .set(comment_thread::ActiveModel {
            comment_count: Set(999),
            ..Default::default()
        })
        .filter(storage.predicate::<comment_thread::Entity>())
        .filter(comment_thread::Column::Id.eq(first.thread_id))
        .exec(&db)
        .await
        .unwrap();
    service
        .delete_comment(storage, author, first.id, first.revision)
        .await
        .unwrap();

    let repaired = storage
        .rows::<comment_thread::Entity>()
        .filter(comment_thread::Column::Id.eq(first.thread_id))
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(repaired.comment_count, 1);
    assert_eq!(
        repaired.last_commented_at.unwrap(),
        chrono::DateTime::parse_from_rfc3339(&second.created_at).unwrap()
    );
}

#[tokio::test]
async fn status_only_thread_update_preserves_comment_count() {
    let db = setup_sqlite_database().await;
    let service = CommentsService::new(db);
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let comment = service
        .create_comment(storage, author(), approved_comment(Uuid::new_v4()))
        .await
        .unwrap();
    let updated = service
        .set_thread_status(
            storage,
            author(),
            comment.thread_id,
            CommentThreadStatus::Closed,
            1,
        )
        .await
        .expect("status-only update should succeed");
    assert_eq!(updated.status, CommentThreadStatus::Closed);
    assert_eq!(updated.comment_count, 1);
}

#[tokio::test]
async fn thread_status_commands_preserve_noop_timestamp_and_tenant_scope() {
    use rustok_comments::CommentsError;

    let db = setup_sqlite_database().await;
    let service = CommentsService::new(db.clone());
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let foreign_tenant_id = Uuid::new_v4();
    let target_id = Uuid::new_v4();
    let actor = author;
    let thread_id = service
        .create_comment(storage, actor(), approved_comment(target_id))
        .await
        .expect("comment should insert")
        .thread_id;

    let closed = service
        .set_thread_status(storage, actor(), thread_id, CommentThreadStatus::Closed, 1)
        .await
        .expect("close should succeed");
    assert_eq!(closed.status, CommentThreadStatus::Closed);
    assert_eq!(closed.comment_count, 1);

    service
        .set_thread_status_for_target(
            storage,
            actor(),
            "blog_post",
            target_id,
            CommentThreadStatus::Closed,
            2,
        )
        .await
        .expect("repeated close should succeed");
    let same = service
        .set_thread_status(storage, actor(), thread_id, CommentThreadStatus::Closed, 2)
        .await
        .expect("repeated close by ID should succeed");
    assert_eq!(same.updated_at, closed.updated_at);
    assert_eq!(same.comment_count, 1);

    let foreign = service
        .set_thread_status(
            rustok_api::StorageScope::try_from(foreign_tenant_id).unwrap(),
            actor(),
            thread_id,
            CommentThreadStatus::Open,
            2,
        )
        .await;
    assert!(matches!(
        foreign,
        Err(CommentsError::CommentThreadNotFound { .. })
    ));
    let foreign_target = service
        .set_thread_status_for_target(
            rustok_api::StorageScope::try_from(foreign_tenant_id).unwrap(),
            actor(),
            "blog_post",
            target_id,
            CommentThreadStatus::Open,
            2,
        )
        .await;
    assert!(matches!(
        foreign_target,
        Err(CommentsError::CommentThreadNotFound { .. })
    ));

    let persisted = comment_thread::Entity::find_by_id(thread_id)
        .filter(storage.predicate::<comment_thread::Entity>())
        .one(&db)
        .await
        .expect("lookup should succeed")
        .expect("thread should exist");
    assert_eq!(
        CommentThreadStatus::from(persisted.status),
        CommentThreadStatus::Closed
    );

    service
        .set_thread_status_for_target(
            storage,
            actor(),
            "blog_post",
            target_id,
            CommentThreadStatus::Open,
            2,
        )
        .await
        .expect("reopen should succeed");
    let opened = service
        .set_thread_status(storage, actor(), thread_id, CommentThreadStatus::Open, 3)
        .await
        .expect("repeated open should succeed");
    assert_eq!(opened.status, CommentThreadStatus::Open);
    assert_eq!(opened.comment_count, 1);
    assert_eq!(closed.status_revision, 2);
    assert_eq!(same.status_revision, 2);
    assert_eq!(opened.status_revision, 3);

    // Reject a delayed close after the thread has returned to open (ABA).
    let stale = service
        .set_thread_status(storage, actor(), thread_id, CommentThreadStatus::Closed, 1)
        .await;
    assert!(matches!(
        stale,
        Err(CommentsError::StaleRevision {
            expected: 1,
            actual: 3
        })
    ));
    let stale_noop = service
        .set_thread_status_for_target(
            storage,
            actor(),
            "blog_post",
            target_id,
            CommentThreadStatus::Open,
            2,
        )
        .await;
    assert!(matches!(
        stale_noop,
        Err(CommentsError::StaleRevision {
            expected: 2,
            actual: 3
        })
    ));
    let invalid = service
        .set_thread_status(storage, actor(), thread_id, CommentThreadStatus::Closed, 0)
        .await;
    assert!(matches!(invalid, Err(CommentsError::Validation(_))));

    service
        .create_comment(storage, actor(), approved_comment(target_id))
        .await
        .expect("counter refresh should not change the status revision");
    let after = comment_thread::Entity::find_by_id(thread_id)
        .filter(storage.predicate::<comment_thread::Entity>())
        .one(&db)
        .await
        .expect("lookup should succeed")
        .expect("thread should exist");
    assert_eq!(
        CommentThreadStatus::from(after.status),
        CommentThreadStatus::Open
    );
    assert_eq!(after.status_revision, 3);
    assert_eq!(after.comment_count, 2);
}

#[tokio::test]
async fn unique_position_index_rejects_direct_duplicate() {
    let db = setup_sqlite_database().await;
    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let comment = CommentsService::new(db.clone())
        .create_comment(storage, author(), approved_comment(Uuid::new_v4()))
        .await
        .unwrap();
    let model = comment::Entity::find_by_id(comment.id)
        .filter(storage.predicate::<comment::Entity>())
        .one(&db)
        .await
        .unwrap()
        .unwrap();

    // Exercise the physical invariant without allocating a position through the owner.
    let txn = db.begin().await.unwrap();
    let duplicate = storage
        .insert_on::<comment::Entity>(
            &txn,
            [comment::Model {
                id: Uuid::new_v4(),
                ..model
            }],
        )
        .await;
    assert!(matches!(
        duplicate.err().and_then(|error| error.sql_err()),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    ));
    txn.rollback().await.unwrap();
}

struct PostgresCommentsTestDb {
    control: DatabaseConnection,
    db_a: DatabaseConnection,
    db_b: DatabaseConnection,
    schema_name: String,
}

impl PostgresCommentsTestDb {
    async fn setup(prefix: &str) -> TestResult<Option<Self>> {
        let Some(database_url) = postgres_database_url() else {
            #[allow(clippy::print_stderr)]
            {
                eprintln!(
                    "{COMMENTS_TEST_DATABASE_ENV} is not set to a PostgreSQL URL; skipping comments thread concurrency test"
                );
            }
            return Ok(None);
        };

        let control = connect_postgres(&database_url).await?;
        let schema_name = format!(
            "rustok_comments_{}_{}",
            sanitize_identifier(prefix),
            Uuid::new_v4().simple()
        );
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let setup_result = async {
            let db_a = connect_postgres(&database_url).await?;
            let db_b = connect_postgres(&database_url).await?;
            set_search_path(&db_a, &schema_name).await?;
            set_search_path(&db_b, &schema_name).await?;
            apply_comments_migrations(&db_a).await?;
            Ok::<_, Box<dyn Error + Send + Sync>>((db_a, db_b))
        }
        .await;

        match setup_result {
            Ok((db_a, db_b)) => Ok(Some(Self {
                control,
                db_a,
                db_b,
                schema_name,
            })),
            Err(error) => {
                drop(
                    control
                        .execute_unprepared(&format!(
                            r#"DROP SCHEMA IF EXISTS "{schema_name}" CASCADE"#
                        ))
                        .await,
                );
                Err(error)
            }
        }
    }

    async fn cleanup(self) -> TestResult<()> {
        self.control
            .execute_unprepared(&format!(
                r#"DROP SCHEMA IF EXISTS "{}" CASCADE"#,
                self.schema_name
            ))
            .await?;
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_concurrent_creates_and_delete_preserve_thread_invariants() -> TestResult<()> {
    let Some(test_db) = PostgresCommentsTestDb::setup("thread_concurrency").await? else {
        return Ok(());
    };

    let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
    let input = approved_comment(Uuid::new_v4());
    let actor = author();
    let a = CommentsService::new(test_db.db_a.clone());
    let b = CommentsService::new(test_db.db_b.clone());
    let (first, second) = tokio::join!(
        a.create_comment(storage, actor.clone(), input.clone()),
        b.create_comment(storage, actor.clone(), input.clone()),
    );
    let first = first?;
    let second = second?;
    assert_eq!(first.thread_id, second.thread_id);
    let thread_id = first.thread_id;
    let first_positions: HashSet<i64> = [first.position, second.position].into_iter().collect();
    assert_eq!(first_positions, HashSet::from([1, 2]));

    let (third, deleted) = tokio::join!(
        a.create_comment(storage, actor.clone(), input),
        b.delete_comment(storage, actor, first.id, first.revision),
    );
    let third = third?;
    deleted?;
    assert_eq!(third.position, 3);

    let comments = storage
        .rows::<comment::Entity>()
        .filter(comment::Column::ThreadId.eq(thread_id))
        .order_by_asc(comment::Column::Position)
        .all(&test_db.db_a)
        .await?;
    let positions: Vec<i64> = comments.iter().map(|comment| comment.position).collect();
    let unique_positions: HashSet<i64> = positions.iter().copied().collect();
    assert_eq!(positions, vec![1, 2, 3]);
    assert_eq!(unique_positions.len(), positions.len());

    let active_count = storage
        .rows::<comment::Entity>()
        .filter(comment::Column::ThreadId.eq(thread_id))
        .filter(comment::Column::DeletedAt.is_null())
        .count(&test_db.db_a)
        .await?;
    let thread = comment_thread::Entity::find_by_id(thread_id)
        .filter(storage.predicate::<comment_thread::Entity>())
        .one(&test_db.db_a)
        .await?
        .expect("thread should exist after concurrent writes");
    assert_eq!(active_count, 2);
    assert_eq!(thread.comment_count, active_count as i32);

    test_db.cleanup().await
}

fn postgres_database_url() -> Option<String> {
    std::env::var(COMMENTS_TEST_DATABASE_ENV)
        .or_else(|_| std::env::var("DATABASE_URL"))
        .ok()
        .filter(|url| url.starts_with("postgres://") || url.starts_with("postgresql://"))
}

async fn connect_postgres(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn set_search_path(db: &DatabaseConnection, schema_name: &str) -> TestResult<()> {
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}", public"#))
        .await?;
    Ok(())
}

fn sanitize_identifier(value: &str) -> String {
    let normalized = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    let normalized = normalized.trim_matches('_');
    if normalized.is_empty() {
        "test".to_string()
    } else {
        normalized.to_string()
    }
}

// Moderation is an owner command, not a direct ActiveModel status change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn postgres_concurrent_moderation_and_delete_serialize_owner_revision() -> TestResult<()> {
    use rustok_comments::CommentsError;

    let Some(test_db) = PostgresCommentsTestDb::setup("moderate_delete").await? else {
        return Ok(());
    };
    let tenant = Uuid::new_v4();
    let storage = rustok_api::StorageScope::try_from(tenant).unwrap();
    let actor = SecurityContext::new(rustok_core::UserRole::Admin, Some(Uuid::new_v4()));
    let a = CommentsService::new(test_db.db_a.clone());
    let b = CommentsService::new(test_db.db_b.clone());
    let created = a
        .create_comment(
            storage,
            actor.clone(),
            CreateCommentInput {
                target_type: "blog_post".into(),
                target_id: Uuid::new_v4(),
                locale: "en".into(),
                body: rustok_api::RichTextDocument::single_paragraph("Moderate concurrently"),
                parent_comment_id: None,
                status: CommentStatus::Pending,
            },
        )
        .await?;
    let id = created.id;
    let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            a.set_comment_status(
                storage,
                actor.clone(),
                id,
                CommentStatus::Approved,
                1,
                "en",
                None
            ),
            b.set_comment_status(
                storage,
                actor.clone(),
                id,
                CommentStatus::Approved,
                1,
                "en",
                None
            ),
        )
    })
    .await?;
    assert!(matches!(
        (first, second),
        (
            Ok(_),
            Err(CommentsError::StaleRevision {
                expected: 1,
                actual: 2
            })
        ) | (
            Err(CommentsError::StaleRevision {
                expected: 1,
                actual: 2
            }),
            Ok(_)
        )
    ));
    let approved = comment::Entity::find_by_id(id)
        .filter(storage.predicate::<comment::Entity>())
        .one(&test_db.db_a)
        .await?
        .unwrap();
    assert_eq!(
        CommentStatus::from(approved.status),
        CommentStatus::Approved
    );
    assert_eq!(
        approved.revision, 2,
        "identical concurrent moderation advances once"
    );

    let (moderated, deleted) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            a.set_comment_status(
                storage,
                actor.clone(),
                id,
                CommentStatus::Spam,
                2,
                "en",
                None
            ),
            b.delete_comment(storage, actor.clone(), id, Some(2)),
        )
    })
    .await?;
    // If moderation wins, delete sees a stale revision and must be retried
    // only after a fresh decision; if delete wins, moderation sees no live row.
    if matches!(
        &deleted,
        Err(CommentsError::StaleRevision {
            expected: 2,
            actual: 3
        })
    ) {
        b.delete_comment(storage, actor.clone(), id, Some(3))
            .await?;
    } else {
        deleted?;
    }
    let final_row = comment::Entity::find_by_id(id)
        .filter(storage.predicate::<comment::Entity>())
        .one(&test_db.db_a)
        .await?
        .unwrap();
    assert!(final_row.deleted_at.is_some());
    match moderated {
        Ok(_) => {
            assert_eq!(CommentStatus::from(final_row.status), CommentStatus::Spam);
            assert_eq!(final_row.revision, 4);
        }
        Err(CommentsError::CommentNotFound(missing)) => {
            assert_eq!(missing, id);
            assert_eq!(
                CommentStatus::from(final_row.status),
                CommentStatus::Approved
            );
            assert_eq!(final_row.revision, 3);
        }
        Err(error) => return Err(error.into()),
    }
    let thread = comment_thread::Entity::find_by_id(final_row.thread_id)
        .filter(storage.predicate::<comment_thread::Entity>())
        .one(&test_db.db_a)
        .await?
        .unwrap();
    assert_eq!(thread.comment_count, 0);
    test_db.cleanup().await
}

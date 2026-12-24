#[path = "support/postgres.rs"]
mod postgres_support;
mod support;

use std::{
    error::Error,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use rustok_blog::BlogModule;
use rustok_core::{
    ModuleEventListenerContext, ModuleEventListenerRegistry, ModuleRuntimeExtensions, RusToKModule,
    events::{DispatcherConfig, EventBus, EventDispatcher, EventHandler, HandlerResult},
};
use rustok_events::{DomainEvent, EventEnvelope};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
};
use uuid::Uuid;

type TestResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

const DISPATCHER_DUPLICATE_DELIVERIES: usize = 2;

struct PostgresBlogDispatcherDuplicateTestDb {
    control: DatabaseConnection,
    db: DatabaseConnection,
    schema_name: String,
}

impl PostgresBlogDispatcherDuplicateTestDb {
    async fn setup() -> TestResult<Self> {
        let database_url = postgres_database_url()?;

        let control = connect(&database_url).await?;
        let schema_name = format!(
            "rustok_blog_dispatcher_duplicate_{}",
            Uuid::new_v4().simple()
        );
        control
            .execute_unprepared(&format!(r#"CREATE SCHEMA "{schema_name}""#))
            .await?;

        let db = connect(&database_url).await?;
        set_search_path(&db, &schema_name).await?;

        if let Err(error) = create_projection_tables(&db).await {
            if let Err(cleanup_error) = control
                .execute_unprepared(&format!(r#"DROP SCHEMA IF EXISTS "{schema_name}" CASCADE"#))
                .await
            {
                return Err(io::Error::other(format!(
                    "Blog fixture migration failed: {error}; schema cleanup failed: {cleanup_error}"
                ))
                .into());
            }
            return Err(error.into());
        }

        Ok(Self {
            control,
            db,
            schema_name,
        })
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

struct ObservedProjectionHandler {
    inner: Arc<dyn EventHandler>,
    completed: Arc<AtomicUsize>,
    failed: Arc<AtomicUsize>,
}

impl ObservedProjectionHandler {
    fn new(
        inner: Arc<dyn EventHandler>,
        completed: Arc<AtomicUsize>,
        failed: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            inner,
            completed,
            failed,
        }
    }
}

#[async_trait]
impl EventHandler for ObservedProjectionHandler {
    fn name(&self) -> &'static str {
        self.inner.name()
    }

    fn handles(&self, event: &DomainEvent) -> bool {
        self.inner.handles(event)
    }

    async fn handle(&self, envelope: &EventEnvelope) -> HandlerResult {
        let result = self.inner.handle(envelope).await;
        if result.is_err() {
            self.failed.fetch_add(1, Ordering::SeqCst);
        }
        self.completed.fetch_add(1, Ordering::SeqCst);
        result
    }

    async fn on_error(&self, envelope: &EventEnvelope, error: &rustok_core::Error) {
        self.inner.on_error(envelope, error).await;
    }
}

#[tokio::test]
#[ignore = "requires explicit RUSTOK_BLOG_TEST_DATABASE_URL"]
async fn event_dispatcher_replays_duplicate_envelope_without_double_commit() -> TestResult<()> {
    let test_db = PostgresBlogDispatcherDuplicateTestDb::setup().await?;

    let tenant_id = Uuid::new_v4();
    let post_id = Uuid::new_v4();
    let actor_id = Uuid::new_v4();
    let comment_id = Uuid::new_v4();
    insert_post(&test_db.db, tenant_id, post_id, actor_id).await?;

    let mut extensions = ModuleRuntimeExtensions::default();
    extensions.insert(rustok_core::events::TransactionalEventBus::new(
        std::sync::Arc::new(rustok_outbox::OutboxTransport::new(test_db.db.clone())),
    ));
    let (comments_port, comments_state) = support::comments::comments_port();
    comments_state.set_count(tenant_id, post_id, 1);
    extensions.insert(comments_port);
    let context = ModuleEventListenerContext {
        db: test_db.db.clone(),
        extensions: &extensions,
    };
    let mut registry = ModuleEventListenerRegistry::new();
    BlogModule.register_event_listeners(&mut registry, &context);

    let mut handlers = registry.into_handlers();
    // The module also registers its `TargetDeleted` route purge, so the handler under
    // test is selected by name instead of by position.
    let projection_index = handlers
        .iter()
        .position(|handler| handler.name() == "blog_comment_projection")
        .expect("Blog must register the comment projection handler");
    let projection = handlers.remove(projection_index);
    assert_eq!(projection.name(), "blog_comment_projection");

    let completed = Arc::new(AtomicUsize::new(0));
    let failed = Arc::new(AtomicUsize::new(0));
    let observed =
        ObservedProjectionHandler::new(projection, Arc::clone(&completed), Arc::clone(&failed));
    let bus = EventBus::new();
    let mut dispatcher = EventDispatcher::with_config(
        bus,
        DispatcherConfig {
            fail_fast: true,
            max_concurrent: 1,
            retry_count: 0,
            retry_delay_ms: 0,
            max_queue_depth: 128,
        },
    );
    dispatcher.register(observed);
    assert_eq!(dispatcher.handler_count(), 1);

    let envelope = comment_approved_envelope(tenant_id, actor_id, comment_id, post_id);
    let running = dispatcher.start();
    for _ in 0..DISPATCHER_DUPLICATE_DELIVERIES {
        running.bus().publish_envelope(envelope.clone())?;
    }
    wait_for_completed_dispatches(&completed).await?;

    assert_eq!(
        completed.load(Ordering::SeqCst),
        DISPATCHER_DUPLICATE_DELIVERIES
    );
    assert_eq!(failed.load(Ordering::SeqCst), 0);
    assert_eq!(
        load_post_state(&test_db.db, tenant_id, post_id).await?,
        (1, 1)
    );
    assert_eq!(count_delivery(&test_db.db, envelope.id).await?, 1);
    assert_eq!(count_outbox_events(&test_db.db).await?, 1);

    running.stop().await.expect("dispatcher stop");
    test_db.cleanup().await
}

fn comment_approved_envelope(
    tenant_id: Uuid,
    actor_id: Uuid,
    comment_id: Uuid,
    post_id: Uuid,
) -> EventEnvelope {
    EventEnvelope::new(
        tenant_id,
        Some(actor_id),
        DomainEvent::CommentStatusChanged {
            comment_id,
            target_type: "blog_post".to_string(),
            target_id: post_id,
            author_id: actor_id,
            old_status: "pending".to_string(),
            new_status: "approved".to_string(),
        },
    )
}

async fn wait_for_completed_dispatches(completed: &AtomicUsize) -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if completed.load(Ordering::SeqCst) >= DISPATCHER_DUPLICATE_DELIVERIES {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "event dispatcher did not complete both duplicate deliveries",
        )
    })?;
    Ok(())
}

async fn create_projection_tables(db: &DatabaseConnection) -> Result<(), sea_orm::DbErr> {
    support::apply_blog_schema(db).await
}

async fn insert_post(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    post_id: Uuid,
    author_id: Uuid,
) -> Result<(), sea_orm::DbErr> {
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        r#"
        INSERT INTO blog_posts (
            id, tenant_id, author_id, status, slug, metadata, published_at,
            comment_count, version
        ) VALUES ($1, $2, $3, 'published', 'dispatcher-duplicate-test', '{}'::jsonb, NOW(), 0, 1)
        "#,
        vec![post_id.into(), tenant_id.into(), author_id.into()],
    ))
    .await?;
    Ok(())
}

async fn load_post_state(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    post_id: Uuid,
) -> Result<(i32, i32), sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT comment_count, version FROM blog_posts WHERE tenant_id = $1 AND id = $2",
            vec![tenant_id.into(), post_id.into()],
        ))
        .await?
        .expect("Blog post state should exist");
    Ok((
        row.try_get("", "comment_count")?,
        row.try_get("", "version")?,
    ))
}

async fn count_delivery(db: &DatabaseConnection, event_id: Uuid) -> Result<i64, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT COUNT(*)::bigint AS count FROM blog_comment_projection_deliveries WHERE event_id = $1",
            vec![event_id.into()],
        ))
        .await?
        .expect("delivery count query should return one row");
    row.try_get("", "count")
}

async fn count_outbox_events(db: &DatabaseConnection) -> Result<i64, sea_orm::DbErr> {
    let row = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT COUNT(*)::bigint AS count FROM sys_events".to_string(),
        ))
        .await?
        .expect("outbox count query should return one row");
    row.try_get("", "count")
}

fn postgres_database_url() -> TestResult<String> {
    postgres_support::postgres_database_url()
}

async fn connect(database_url: &str) -> TestResult<DatabaseConnection> {
    let mut options = ConnectOptions::new(database_url.to_owned());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    Ok(Database::connect(options).await?)
}

async fn set_search_path(db: &DatabaseConnection, schema_name: &str) -> TestResult<()> {
    db.execute_unprepared(&format!(r#"SET search_path TO "{schema_name}""#))
        .await?;
    Ok(())
}

use std::sync::Arc;

use rustok_core::MigrationSource;
use rustok_forum::{ForumModule, ForumSettingsProviders};
use rustok_outbox::{OutboxModule, OutboxTransport, TransactionalEventBus};
use rustok_taxonomy::TaxonomyModule;
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection};
use sea_orm_migration::SchemaManager;
use uuid::Uuid;

pub fn test_settings_providers(db: DatabaseConnection) -> ForumSettingsProviders {
    ForumSettingsProviders::default().with_static_readers(
        rustok_test_host::settings_reader(db.clone()),
        rustok_test_host::transactional_settings_reader(db),
    )
}

async fn setup_forum_test_db() -> DatabaseConnection {
    let db_url = format!(
        "sqlite:file:forum_settings_{}?mode=memory&cache=shared",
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

pub async fn setup(
    settings: serde_json::Value,
) -> (DatabaseConnection, TransactionalEventBus, Uuid) {
    let db = setup_forum_test_db().await;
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

    let project = rustok_test_host::setup_module_settings(&db)
        .await
        .expect("prepare module settings");
    rustok_test_host::enable_module(&db, project, "forum", settings)
        .await
        .expect("enable Forum");
    let module = ForumModule;
    flex::cache_generation::create_field_definition_cache_generation_table(&schema)
        .await
        .expect("Flex cache generation migration prerequisite");
    for migration in module.migrations() {
        migration
            .up(&schema)
            .await
            .expect("forum migration should apply");
    }

    let event_bus = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    (db, event_bus, project)
}

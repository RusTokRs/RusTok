//! Test-only embedded host composition for modules requiring real platform data.
use rustok_core::ModuleRegistry;
use rustok_tenant::entities::{tenant, tenant_locale, tenant_module};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, DbBackend, DbErr,
    EntityTrait, QueryFilter, Schema, Set,
    sea_query::{Expr, TableCreateStatement},
};
use uuid::Uuid;

pub fn registry() -> ModuleRegistry {
    ModuleRegistry::new().register(rustok_tenant::TenantModule)
}

#[cfg(feature = "server")]
pub fn active_project(id: Uuid) -> rustok_api::TenantContext {
    rustok_api::TenantContext {
        id,
        name: "Test project".into(),
        slug: format!("project-{id}"),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: rustok_api::PLATFORM_FALLBACK_LOCALE.into(),
        is_active: true,
    }
}

/// Bind a fixture to a project without giving the service its identity or connection.
#[cfg(feature = "server")]
pub fn bound_table<E>(
    db: &DatabaseConnection,
    id: Uuid,
) -> Result<rustok_api::bound_table::BoundTable<E>, DbErr>
where
    E: EntityTrait,
    E::PrimaryKey: sea_orm::PrimaryKeyTrait<ValueType = Uuid>,
{
    rustok_api::bound_table::BoundTable::bind(db.clone(), &active_project(id))
}

/// Detached schema fixture with a fresh direct user in the selected project.
/// The application supplies its permission list and GraphQL document only.
#[cfg(feature = "graphql")]
pub fn graphql_request(
    id: Uuid,
    permissions: Vec<rustok_api::Permission>,
    document: &str,
) -> async_graphql::Request {
    async_graphql::Request::new(document)
        .data(active_project(id))
        .data(rustok_api::AuthContext {
            tenant_id: id,
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            grant_type: "direct".into(),
            client_id: None,
            scopes: Vec::new(),
            permissions,
        })
}

pub fn storefront_languages(db: DatabaseConnection) -> rustok_api::StorefrontLanguages {
    rustok_tenant::ports::storefront_languages(rustok_tenant::in_process_tenant_storefront_binding(
        db,
    ))
}

pub fn project_table(schema: &Schema) -> TableCreateStatement {
    schema.create_table_from_entity(tenant::Entity)
}

pub async fn create_project_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
    let backend = db.get_database_backend();
    let schema = Schema::new(backend);
    for mut table in [
        project_table(&schema),
        schema.create_table_from_entity(tenant_locale::Entity),
    ] {
        table.if_not_exists();
        db.execute_raw(backend.build(&table)).await?;
    }
    Ok(())
}

/// Real Tenant owner transaction policy selected by a detached host fixture.
pub fn transaction_language_policy()
-> rustok_tenant::SharedTenantLocalePolicyTransactionPort<sea_orm::DatabaseTransaction> {
    rustok_tenant::in_process_tenant_locale_policy_transaction_port()
}

pub fn language_policy(db: DatabaseConnection) -> std::sync::Arc<dyn rustok_api::LocalePolicyPort> {
    rustok_tenant::application_locale_policy_port(Some(std::sync::Arc::new(
        rustok_tenant::TenantService::new(db),
    )))
}

pub fn module_table(schema: &Schema) -> TableCreateStatement {
    schema.create_table_from_entity(tenant_module::Entity)
}

pub async fn insert_project(
    db: &DatabaseConnection,
    id: Uuid,
    name: &str,
    slug: &str,
    locale: &str,
    domain: Option<&str>,
) -> Result<(), DbErr> {
    let mut row = tenant::ActiveModel::new(name, slug);
    row.id = Set(id);
    row.default_locale = Set(locale.to_owned());
    row.domain = Set(domain.map(str::to_owned));
    row.insert(db).await?;
    Ok(())
}

/// Minimal identity projection for an isolated SQLite owner database.
pub async fn setup_project_users(
    db: &DatabaseConnection,
    id: Uuid,
    users: &[Uuid],
) -> Result<(), DbErr> {
    if db.get_database_backend() != DbBackend::Sqlite {
        return Err(DbErr::Custom("Expected an isolated SQLite fixture".into()));
    }
    db.execute_unprepared("PRAGMA foreign_keys = ON").await?;
    create_project_schema(db).await?;
    insert_project(db, id, "Test project", "test-project", "en", None).await?;
    db.execute_unprepared("CREATE TABLE users (id TEXT PRIMARY KEY NOT NULL, tenant_id TEXT NOT NULL, FOREIGN KEY (tenant_id) REFERENCES tenants(id) ON DELETE CASCADE)").await?;
    for user in users {
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO users (id, tenant_id) VALUES (?, ?)",
            [(*user).into(), id.into()],
        ))
        .await?;
    }
    Ok(())
}

pub async fn enable_module(
    db: &DatabaseConnection,
    id: Uuid,
    slug: &str,
    settings: serde_json::Value,
) -> Result<(), DbErr> {
    let now = chrono::Utc::now().fixed_offset();
    tenant_module::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(id),
        module_slug: Set(slug.to_owned()),
        allowed: Set(true),
        enabled: Set(Some(true)),
        settings: Set(settings),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await?;
    Ok(())
}

/// Install the real Modules access schema on a migrated host fixture.
/// Include the generation table used by both enablement and grant triggers.
#[cfg(feature = "module-settings")]
pub async fn apply_module_access_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
    use sea_orm::TransactionTrait;
    use sea_orm_migration::SchemaManager;

    let migrations = rustok_modules::migrations::migrations();
    for name in [
        "m20250101_000060_create_tenant_modules",
        "m20261127_000105_static_intent_authority_generation",
        "m20261225_000354_native_module_grants",
    ] {
        let migration = migrations
            .iter()
            .find(|migration| migration.name() == name)
            .ok_or_else(|| DbErr::Migration(format!("Missing Modules migration {name}")))?;
        // Match the migration runner's transaction boundary. In particular,
        // static intent generation locks tenant_modules before backfilling it.
        if migration.use_transaction() == Some(true)
            || (migration.use_transaction() != Some(false)
                && db.get_database_backend() == DbBackend::Postgres)
        {
            let txn = db.begin().await?;
            migration.up(&SchemaManager::new(&txn)).await?;
            txn.commit().await?;
        } else {
            migration.up(&SchemaManager::new(db)).await?;
        }
    }
    Ok(())
}

/// Prepare a fresh SQLite database for the Modules settings readers.
pub async fn create_module_settings_schema(db: &DatabaseConnection) -> Result<(), DbErr> {
    let backend = db.get_database_backend();
    if backend != DbBackend::Sqlite {
        return Err(DbErr::Custom("Expected an isolated SQLite fixture".into()));
    }
    let schema = Schema::new(backend);
    create_project_schema(db).await?;
    db.execute_raw(backend.build(&module_table(&schema)))
        .await?;
    db.execute_unprepared("CREATE VIEW tenant_identity_keys AS SELECT id FROM tenants")
        .await?;
    db.execute_unprepared(
        "CREATE UNIQUE INDEX idx_fixture_module ON tenant_modules (tenant_id, module_slug)",
    )
    .await?;
    Ok(())
}

pub async fn setup_module_settings(db: &DatabaseConnection) -> Result<Uuid, DbErr> {
    create_module_settings_schema(db).await?;
    let id = Uuid::new_v4();
    insert_project(db, id, "Test project", "test-project", "en", None).await?;
    Ok(id)
}

/// Change an existing module's settings without changing its grant or enablement.
pub async fn replace_module_settings(
    db: &DatabaseConnection,
    id: Uuid,
    slug: &str,
    settings: serde_json::Value,
) -> Result<(), DbErr> {
    use tenant_module::Column;
    let result = tenant_module::Entity::update_many()
        .col_expr(Column::Settings, Expr::value(settings))
        .col_expr(
            Column::UpdatedAt,
            Expr::value(chrono::Utc::now().fixed_offset()),
        )
        .filter(Column::TenantId.eq(id))
        .filter(Column::ModuleSlug.eq(slug))
        .exec(db)
        .await?;
    ensure_one_row(result.rows_affected, slug)
}

#[cfg(feature = "module-settings")]
pub fn settings_reader(db: DatabaseConnection) -> rustok_api::SharedStaticModuleSettingsReader {
    rustok_modules::DatabaseStaticModuleSettingsReader::shared(db)
}

#[cfg(feature = "module-settings")]
pub fn transactional_settings_reader(
    db: DatabaseConnection,
) -> rustok_api::SharedStaticModuleSettingsTransactionReader {
    rustok_api::SharedStaticModuleSettingsTransactionReader(std::sync::Arc::new(
        rustok_modules::DatabaseStaticModuleSettingsReader::new(db),
    ))
}

/// A fixture lifecycle change always addresses one existing installation.
pub async fn set_module_enabled(
    db: &DatabaseConnection,
    id: Uuid,
    slug: &str,
    enabled: bool,
) -> Result<(), DbErr> {
    use tenant_module::Column;
    let result = tenant_module::Entity::update_many()
        .col_expr(Column::Enabled, Expr::value(enabled))
        .col_expr(
            Column::UpdatedAt,
            Expr::value(chrono::Utc::now().fixed_offset()),
        )
        .filter(Column::TenantId.eq(id))
        .filter(Column::ModuleSlug.eq(slug))
        .exec(db)
        .await?;
    ensure_one_row(result.rows_affected, slug)
}

fn ensure_one_row(rows: u64, key: &str) -> Result<(), DbErr> {
    if rows != 1 {
        return Err(DbErr::Custom(format!(
            "Expected one fixture row for {key}, updated {rows}"
        )));
    }
    Ok(())
}

pub async fn insert_language(
    db: &DatabaseConnection,
    id: Uuid,
    locale: &str,
    name: &str,
    native_name: &str,
    is_default: bool,
) -> Result<(), DbErr> {
    let now = chrono::Utc::now().fixed_offset();
    tenant_locale::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(id),
        locale: Set(locale.to_owned()),
        name: Set(name.to_owned()),
        native_name: Set(native_name.to_owned()),
        is_default: Set(is_default),
        is_enabled: Set(true),
        fallback_locale: Set(None),
        policy_revision: Set(0),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await?;
    Ok(())
}

pub async fn disable_language(
    db: &DatabaseConnection,
    id: Uuid,
    locale: &str,
) -> Result<(), DbErr> {
    use tenant_locale::Column;
    let result = tenant_locale::Entity::update_many()
        .col_expr(Column::IsEnabled, Expr::value(false))
        .filter(Column::TenantId.eq(id))
        .filter(Column::Locale.eq(locale))
        .exec(db)
        .await?;
    ensure_one_row(result.rows_affected, locale)
}

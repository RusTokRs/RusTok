//! Test-only embedded host composition for modules requiring real platform data.
use rustok_core::ModuleRegistry;
use rustok_tenant::entities::{tenant, tenant_module};
use sea_orm::{
    ActiveModelTrait, DatabaseConnection, DbErr, Schema, Set, sea_query::TableCreateStatement,
};
use uuid::Uuid;

pub fn registry() -> ModuleRegistry {
    ModuleRegistry::new().register(rustok_tenant::TenantModule)
}

pub fn storefront_languages(db: DatabaseConnection) -> rustok_api::StorefrontLanguages {
    rustok_tenant::ports::storefront_languages(rustok_tenant::in_process_tenant_storefront_binding(
        db,
    ))
}

pub fn project_table(schema: &Schema) -> TableCreateStatement {
    schema.create_table_from_entity(tenant::Entity)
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
        allowed: sea_orm::NotSet,
        enabled: Set(Some(true)),
        settings: Set(settings),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await?;
    Ok(())
}

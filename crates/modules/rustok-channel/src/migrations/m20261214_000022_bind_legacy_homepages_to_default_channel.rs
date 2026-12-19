use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Statement};
use sea_orm_migration::prelude::*;
use serde_json::Value;
use uuid::Uuid;

use crate::entities::channel;
use crate::homepage_assignments::{ChannelHomepages, HOMEPAGE_ASSIGNMENTS_KEY};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // A standalone Channel fixture need not install legacy module settings.
        if !manager.has_table("tenant_modules").await? {
            return Ok(());
        }
        let db = manager.get_connection();
        let defaults = channel::Entity::find()
            .filter(channel::Column::IsDefault.eq(true))
            .filter(channel::Column::IsActive.eq(true))
            .all(db)
            .await?;
        for channel in defaults {
            if channel.settings.get(HOMEPAGE_ASSIGNMENTS_KEY).is_some() {
                continue;
            }
            let rows = db.query_all_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                "SELECT module_slug, settings FROM tenant_modules WHERE tenant_id = $1 AND module_slug IN ('pages','commerce','blog','forum')",
                [channel.tenant_id.into()],
            )).await?;
            let mut profile = ChannelHomepages::default();
            for row in rows {
                let owner: String = row.try_get("", "module_slug")?;
                let settings: Value = row.try_get("", "settings")?;
                let section = match owner.as_str() {
                    "pages" => "site",
                    "commerce" => "shop",
                    "blog" => "blog",
                    "forum" => "forum",
                    _ => continue,
                };
                let mut copy = |section: &str, key: &str| {
                    if let Some(id) = settings
                        .get(key)
                        .and_then(Value::as_str)
                        .and_then(|raw| Uuid::parse_str(raw.trim()).ok())
                        .filter(|id| !id.is_nil())
                    {
                        profile.legacy.insert(section.to_owned(), id);
                    }
                };
                copy(section, "storefront_home_page_id");
                if owner == "pages" {
                    copy("category", "storefront_category_layout_page_id");
                }
            }
            if profile.legacy.is_empty() {
                continue;
            }
            let settings = profile
                .into_settings(channel.settings.clone())
                .map_err(|error| DbErr::Custom(error.to_string()))?;
            let rows = channel::Entity::update_many()
                .col_expr(
                    channel::Column::Settings,
                    sea_orm::sea_query::Expr::value(settings),
                )
                .filter(channel::Column::Id.eq(channel.id))
                .filter(channel::Column::TenantId.eq(channel.tenant_id))
                .filter(channel::Column::IsDefault.eq(true))
                .filter(channel::Column::IsActive.eq(true))
                .filter(channel::Column::Settings.eq(channel.settings))
                .exec(db)
                .await?;
            if rows.rows_affected != 1 {
                return Err(DbErr::Custom(
                    "default channel changed during homepage settings backfill".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Older code ignores the extra key. Never erase subsequent operator edits.
        Ok(())
    }
}

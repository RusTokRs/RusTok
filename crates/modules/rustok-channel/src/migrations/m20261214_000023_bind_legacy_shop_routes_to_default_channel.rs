use sea_orm::{ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter, Statement};
use sea_orm_migration::prelude::*;
use serde_json::Value;

use crate::entities::channel;
use crate::homepage_assignments::ChannelHomepages;
use crate::homepage_web_routing::{
    LEGACY_SHOP_URLS_SETTING, MAX_ROUTE_LOCALES, normalize_shop_segment,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if !manager.has_table("tenant_modules").await? {
            return Ok(());
        }
        let db = manager.get_connection();
        let defaults = channel::Entity::find()
            .filter(channel::Column::IsDefault.eq(true))
            .filter(channel::Column::IsActive.eq(true))
            .all(db)
            .await?;
        for row in defaults {
            let mut profile = ChannelHomepages::from_channel_settings(&row.settings)
                .map_err(|error| DbErr::Custom(error.to_string()))?;
            if !profile.web.shop_segments.is_empty() {
                continue;
            }
            let Some(legacy) = db.query_one_raw(Statement::from_sql_and_values(
                db.get_database_backend(),
                "SELECT settings FROM tenant_modules WHERE tenant_id = $1 AND module_slug = 'commerce'",
                [row.tenant_id.into()],
            )).await? else {
                continue;
            };
            let settings: Value = legacy.try_get("", "settings")?;
            let Some(routes) = settings
                .get(LEGACY_SHOP_URLS_SETTING)
                .and_then(Value::as_object)
            else {
                continue;
            };
            profile.web.shop_segments = routes
                .iter()
                .filter_map(|(locale, value)| {
                    let locale = rustok_api::TenantLocale::new(locale).ok()?.into_inner();
                    let segment = normalize_shop_segment(value.as_str()?, &[])?;
                    Some((locale, segment))
                })
                .take(MAX_ROUTE_LOCALES)
                .collect();
            if profile.web.shop_segments.is_empty() {
                continue;
            }
            let settings = profile
                .into_settings(row.settings.clone())
                .map_err(|error| DbErr::Custom(error.to_string()))?;
            let result = channel::Entity::update_many()
                .col_expr(
                    channel::Column::Settings,
                    sea_orm::sea_query::Expr::value(settings),
                )
                .filter(channel::Column::Id.eq(row.id))
                .filter(channel::Column::TenantId.eq(row.tenant_id))
                .filter(channel::Column::IsDefault.eq(true))
                .filter(channel::Column::IsActive.eq(true))
                .filter(channel::Column::Settings.eq(row.settings))
                .exec(db)
                .await?;
            if result.rows_affected != 1 {
                return Err(DbErr::Custom(
                    "default channel changed during Shop route backfill".into(),
                ));
            }
        }
        Ok(())
    }

    async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
        // Do not erase subsequent operator changes to the Channel defaults.
        Ok(())
    }
}

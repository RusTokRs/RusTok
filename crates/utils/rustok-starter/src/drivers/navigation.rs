use sea_orm::{ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter};
use uuid::Uuid;

use rustok_api::{RequestContext, StorageScope};
use rustok_core::SecurityContext;
use rustok_navigation::dto::{
    CreateMenuInput, MenuItemInput, MenuItemTranslationInput, MenuLocation, MenuTranslationInput,
};
use rustok_navigation::services::MenuService;

use crate::error::{StarterError, StarterResult};
use crate::model::NavigationMenuStarter;

/// Imports navigation menus and menu trees.
pub async fn import_navigation(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    security: &SecurityContext,
    menus: &[NavigationMenuStarter],
    locale: &str,
) -> StarterResult<(usize, usize)> {
    let storage = StorageScope::try_from(tenant_id)
        .map_err(|error| StarterError::Validation(error.to_string()))?;
    let service = MenuService::new(db.clone());
    let mut created = 0;
    let mut skipped = 0;

    for menu in menus {
        let (location, location_str) = match menu.location.to_ascii_lowercase().as_str() {
            "header" => (MenuLocation::Header, "header"),
            "footer" => (MenuLocation::Footer, "footer"),
            "sidebar" => (MenuLocation::Sidebar, "sidebar"),
            "mobile" => (MenuLocation::Mobile, "mobile"),
            _ => (MenuLocation::Header, "header"),
        };

        if service
            .has_menu_for_location(storage, security, location)
            .await?
        {
            tracing::info!(location = %location_str, "Navigation menu already exists, skipping");
            skipped += 1;
            continue;
        }

        let items: Vec<MenuItemInput> = menu
            .items
            .iter()
            .map(|item| MenuItemInput {
                translations: vec![MenuItemTranslationInput {
                    locale: locale.to_string(),
                    title: item.title.clone(),
                }],
                url: Some(item.url.clone()),
                icon: item.icon.clone(),
                position: item.position,
                children: None,
            })
            .collect();

        let created_menu = service
            .create(
                storage,
                security.clone(),
                locale,
                CreateMenuInput {
                    translations: vec![MenuTranslationInput {
                        locale: locale.to_string(),
                        name: menu.name.clone(),
                    }],
                    location,
                    items,
                },
            )
            .await?;

        // If channels exist, bind the created menu to the default channel so it is immediately active on Storefront.
        // A channel lookup or binding failure is part of the import result; it must not be reported as success.
        let channels = rustok_channel::entities::channel::Entity::find()
            .filter(rustok_channel::entities::channel::Column::TenantId.eq(tenant_id))
            .all(db)
            .await?;
        let target_channel = channels
            .iter()
            .find(|channel| channel.is_default)
            .or_else(|| channels.first());
        if let Some(channel) = target_channel {
            let request = RequestContext {
                tenant_id,
                user_id: security.user_id,
                channel_id: Some(channel.id),
                channel_slug: Some(channel.slug.clone()),
                channel_resolution_source: None,
                locale: locale.to_owned(),
                correlation_id: format!("starter-navigation-{}", created_menu.id),
            };
            let binding_service = rustok_navigation::services::MenuBindingService::new(db.clone())
                .with_active_channel_reader(Some(
                    rustok_channel::ports::in_process_active_identity_read_port(db.clone()),
                ));
            binding_service
                .bind(
                    storage,
                    security.clone(),
                    &request,
                    location,
                    created_menu.id,
                )
                .await?;
        }

        created += 1;
    }

    Ok((created, skipped))
}

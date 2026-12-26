use std::{sync::Arc, time::Duration};

use chrono::Utc;
use rustok_api::{Action, PortActor, RequestContext, Resource, StorageScope};
use rustok_channel_ports::{CHANNEL_ACTIVE_IDENTITY_READ_CLAIM, ChannelActiveIdentityReadPort};
use rustok_core::SecurityContext;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter, TransactionTrait,
    sea_query::Expr,
};
use uuid::Uuid;

use crate::dto::{ActiveMenuBindingResponse, MenuLocation, MenuResponse};
use crate::entities::{menu, menu_binding};
use crate::error::{NavigationError, NavigationResult};
use crate::services::MenuService;
use crate::services::menu::{begin_menu_read_snapshot, is_unique_constraint};
use crate::services::rbac::enforce_scope;

pub struct MenuBindingService {
    db: DatabaseConnection,
    channels: Option<Arc<dyn ChannelActiveIdentityReadPort>>,
}

impl MenuBindingService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db, channels: None }
    }

    pub fn with_active_channel_reader(
        mut self,
        channels: Option<Arc<dyn ChannelActiveIdentityReadPort>>,
    ) -> Self {
        self.channels = channels;
        self
    }

    pub async fn bind(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        request: &RequestContext,
        location: MenuLocation,
        menu_id: Uuid,
    ) -> NavigationResult<ActiveMenuBindingResponse> {
        if !request.matches_binding(storage.for_adapter()) {
            return Err(NavigationError::forbidden(
                "Channel request binding mismatch",
            ));
        }
        let channel_id = request.channel_id.ok_or_else(|| {
            NavigationError::validation("Active menu binding requires a resolved current channel")
        })?;
        if channel_id.is_nil() {
            return Err(NavigationError::validation("Channel ID must not be nil"));
        }
        if menu_id.is_nil() {
            return Err(NavigationError::validation("Menu ID must not be nil"));
        }
        enforce_scope(&security, Resource::Navigation, Action::Update)?;
        self.ensure_channel_scope(storage, request, channel_id)
            .await?;

        let now = Utc::now();
        let storage_location = menu_location_to_storage(location);

        let txn = self.db.begin().await?;

        let menu = menu::Entity::find_by_id(menu_id)
            .filter(storage.predicate::<menu::Entity>())
            .one(&txn)
            .await?
            .ok_or_else(|| NavigationError::menu_not_found(menu_id))?;
        if menu.location != storage_location {
            txn.rollback().await?;
            return Err(NavigationError::validation(format!(
                "Menu `{menu_id}` belongs to location `{}` and cannot be bound to `{storage_location}`",
                menu.location,
            )));
        }

        let existing = storage
            .rows::<menu_binding::Entity>()
            .filter(menu_binding::Column::ChannelId.eq(channel_id))
            .filter(menu_binding::Column::Location.eq(storage_location))
            .one(&txn)
            .await?;

        let id = if let Some(existing) = existing {
            let updated = menu_binding::Entity::update_many()
                .col_expr(menu_binding::Column::MenuId, Expr::value(menu_id))
                .col_expr(
                    menu_binding::Column::UpdatedAt,
                    Expr::value(now.fixed_offset()),
                )
                .filter(storage.predicate::<menu_binding::Entity>())
                .filter(menu_binding::Column::Id.eq(existing.id))
                .filter(menu_binding::Column::MenuId.eq(existing.menu_id))
                .filter(menu_binding::Column::UpdatedAt.eq(existing.updated_at))
                .exec(&txn)
                .await?;
            if updated.rows_affected != 1 {
                txn.rollback().await?;
                return Err(NavigationError::conflict(
                    "Active menu binding changed concurrently",
                ));
            }
            existing.id
        } else {
            let id = Uuid::new_v4();
            let res = storage
                .insert_on::<menu_binding::Entity>(
                    &txn,
                    [menu_binding::Model {
                        id,
                        channel_id,
                        location: storage_location.to_string(),
                        menu_id,
                        created_at: now.into(),
                        updated_at: now.into(),
                    }],
                )
                .await;
            match res {
                Ok(()) => id,
                Err(err) if is_unique_constraint(&err) => {
                    txn.rollback().await?;
                    return Err(NavigationError::conflict(format!(
                        "Concurrent binding conflict for location `{storage_location}` on channel `{channel_id}`"
                    )));
                }
                Err(err) => {
                    txn.rollback().await?;
                    return Err(NavigationError::Database(err));
                }
            }
        };
        txn.commit().await?;

        Ok(ActiveMenuBindingResponse {
            id,
            channel_id,
            location,
            menu_id,
        })
    }

    pub async fn get_binding(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        channel_id: Uuid,
        location: MenuLocation,
    ) -> NavigationResult<Option<ActiveMenuBindingResponse>> {
        validate_binding_read(&security, channel_id)?;
        find_binding_in(&self.db, storage, channel_id, location).await
    }

    pub async fn get_active(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        channel_id: Uuid,
        location: MenuLocation,
        effective_locale: &str,
    ) -> NavigationResult<Option<MenuResponse>> {
        validate_binding_read(&security, channel_id)?;
        let txn = begin_menu_read_snapshot(&self.db).await?;
        let menu = match find_binding_in(&txn, storage, channel_id, location).await? {
            Some(binding) => {
                let mut menu = MenuService::new(self.db.clone())
                    .get_in(&txn, storage, &security, binding.menu_id, effective_locale)
                    .await?;
                menu.location = binding.location;
                Some(menu)
            }
            None => None,
        };
        txn.commit().await?;
        Ok(menu)
    }

    async fn ensure_channel_scope(
        &self,
        storage: StorageScope,
        request: &RequestContext,
        channel_id: Uuid,
    ) -> NavigationResult<()> {
        let channels = self
            .channels
            .as_deref()
            .ok_or(NavigationError::ChannelUnavailable)?;
        let context = storage
            .port_context(
                PortActor::service("navigation"),
                request.locale.as_str(),
                request.correlation_id.as_str(),
            )
            .with_claim(CHANNEL_ACTIVE_IDENTITY_READ_CLAIM)
            .with_deadline(Duration::from_secs(2));
        let active = tokio::time::timeout(
            Duration::from_secs(2),
            channels.is_channel_active(context, channel_id),
        )
        .await
        .map_err(|_| NavigationError::ChannelUnavailable)?;
        match active {
            Ok(true) => Ok(()),
            Ok(false) => Err(NavigationError::validation(
                "Active menu binding requires an active channel in the current tenant",
            )),
            Err(error) => {
                tracing::warn!(code = %error.code, %channel_id, "Channel identity provider denied or failed the binding check");
                Err(NavigationError::ChannelUnavailable)
            }
        }
    }
}

fn validate_binding_read(security: &SecurityContext, channel_id: Uuid) -> NavigationResult<()> {
    if channel_id.is_nil() {
        return Err(NavigationError::validation("Channel ID must not be nil"));
    }
    enforce_scope(security, Resource::Navigation, Action::Read)
}

async fn find_binding_in(
    connection: &impl ConnectionTrait,
    storage: StorageScope,
    channel_id: Uuid,
    location: MenuLocation,
) -> NavigationResult<Option<ActiveMenuBindingResponse>> {
    let model = storage
        .rows::<menu_binding::Entity>()
        .filter(menu_binding::Column::ChannelId.eq(channel_id))
        .filter(menu_binding::Column::Location.eq(menu_location_to_storage(location)))
        .one(connection)
        .await?;
    model.map(binding_response).transpose()
}

fn binding_response(model: menu_binding::Model) -> NavigationResult<ActiveMenuBindingResponse> {
    Ok(ActiveMenuBindingResponse {
        id: model.id,
        channel_id: model.channel_id,
        location: menu_location_from_storage(&model.location)?,
        menu_id: model.menu_id,
    })
}

pub(crate) fn menu_location_to_storage(location: MenuLocation) -> &'static str {
    match location {
        MenuLocation::Header => "header",
        MenuLocation::Footer => "footer",
        MenuLocation::Sidebar => "sidebar",
        MenuLocation::Mobile => "mobile",
    }
}

fn menu_location_from_storage(value: &str) -> NavigationResult<MenuLocation> {
    match value {
        "header" => Ok(MenuLocation::Header),
        "footer" => Ok(MenuLocation::Footer),
        "sidebar" => Ok(MenuLocation::Sidebar),
        "mobile" => Ok(MenuLocation::Mobile),
        _ => Err(NavigationError::validation(format!(
            "Unsupported active menu location: {value}"
        ))),
    }
}

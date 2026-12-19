use std::{sync::Arc, time::Duration};

use chrono::Utc;
use rustok_api::{Action, PortActor, PortContext, RequestContext, Resource};
use rustok_channel_ports::{CHANNEL_ACTIVE_IDENTITY_READ_CLAIM, ChannelActiveIdentityReadPort};
use rustok_core::SecurityContext;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    EntityTrait, IntoActiveModel, QueryFilter, TransactionTrait,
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
        tenant_id: Uuid,
        security: SecurityContext,
        request: &RequestContext,
        location: MenuLocation,
        menu_id: Uuid,
    ) -> NavigationResult<ActiveMenuBindingResponse> {
        if tenant_id.is_nil() {
            return Err(NavigationError::validation("Tenant ID must not be nil"));
        }
        if request.tenant_id != tenant_id {
            return Err(NavigationError::forbidden(
                "Channel request tenant mismatch",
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
        self.ensure_channel_scope(request, channel_id).await?;

        let now = Utc::now();
        let storage_location = menu_location_to_storage(location);

        let txn = self.db.begin().await?;

        let menu = menu::Entity::find_by_id(menu_id)
            .filter(menu::Column::TenantId.eq(tenant_id))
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

        let existing = menu_binding::Entity::find()
            .filter(menu_binding::Column::TenantId.eq(tenant_id))
            .filter(menu_binding::Column::ChannelId.eq(channel_id))
            .filter(menu_binding::Column::Location.eq(storage_location))
            .one(&txn)
            .await?;

        let model = if let Some(existing) = existing {
            let mut active = existing.into_active_model();
            active.menu_id = Set(menu_id);
            active.updated_at = Set(now.into());
            active.update(&txn).await?
        } else {
            let res = menu_binding::ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant_id),
                channel_id: Set(channel_id),
                location: Set(storage_location.to_string()),
                menu_id: Set(menu_id),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
            }
            .insert(&txn)
            .await;
            match res {
                Ok(inserted) => inserted,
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

        binding_response(model)
    }

    pub async fn get_binding(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        channel_id: Uuid,
        location: MenuLocation,
    ) -> NavigationResult<Option<ActiveMenuBindingResponse>> {
        validate_binding_read(tenant_id, &security, channel_id)?;
        find_binding_in(&self.db, tenant_id, channel_id, location).await
    }

    pub async fn get_active(
        &self,
        tenant_id: Uuid,
        security: SecurityContext,
        channel_id: Uuid,
        location: MenuLocation,
        effective_locale: &str,
    ) -> NavigationResult<Option<MenuResponse>> {
        validate_binding_read(tenant_id, &security, channel_id)?;
        let txn = begin_menu_read_snapshot(&self.db).await?;
        let menu = match find_binding_in(&txn, tenant_id, channel_id, location).await? {
            Some(binding) => {
                let mut menu = MenuService::new(self.db.clone())
                    .get_in(
                        &txn,
                        tenant_id,
                        &security,
                        binding.menu_id,
                        effective_locale,
                    )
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
        request: &RequestContext,
        channel_id: Uuid,
    ) -> NavigationResult<()> {
        let channels = self
            .channels
            .as_deref()
            .ok_or(NavigationError::ChannelUnavailable)?;
        let context = PortContext::new(
            request.tenant_id.to_string(),
            PortActor::service("navigation"),
            request.locale.as_str(),
            request.correlation_id.as_str(),
        )
        .with_claim(CHANNEL_ACTIVE_IDENTITY_READ_CLAIM)
        .with_deadline(Duration::from_secs(2));
        match channels.is_channel_active(context, channel_id).await {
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

fn validate_binding_read(
    tenant_id: Uuid,
    security: &SecurityContext,
    channel_id: Uuid,
) -> NavigationResult<()> {
    if tenant_id.is_nil() {
        return Err(NavigationError::validation("Tenant ID must not be nil"));
    }
    if channel_id.is_nil() {
        return Err(NavigationError::validation("Channel ID must not be nil"));
    }
    enforce_scope(security, Resource::Navigation, Action::Read)
}

async fn find_binding_in(
    connection: &impl ConnectionTrait,
    tenant_id: Uuid,
    channel_id: Uuid,
    location: MenuLocation,
) -> NavigationResult<Option<ActiveMenuBindingResponse>> {
    let model = menu_binding::Entity::find()
        .filter(menu_binding::Column::TenantId.eq(tenant_id))
        .filter(menu_binding::Column::ChannelId.eq(channel_id))
        .filter(menu_binding::Column::Location.eq(menu_location_to_storage(location)))
        .one(connection)
        .await?;
    model.map(binding_response).transpose()
}

fn binding_response(model: menu_binding::Model) -> NavigationResult<ActiveMenuBindingResponse> {
    Ok(ActiveMenuBindingResponse {
        id: model.id,
        tenant_id: model.tenant_id,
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

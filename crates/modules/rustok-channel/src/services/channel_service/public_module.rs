use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ReadChannelPublicModule,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, EntityTrait, QueryFilter,
};

use super::{ChannelService, normalize_channel_slug, normalize_module_slug};
use crate::entities::channel;
use crate::ports::{map_channel_error, parse_tenant_id};

const MAX_PUBLIC_MODULE_READ_DEADLINE: Duration = Duration::from_secs(30);

pub fn in_process_public_module_read_port(
    db: DatabaseConnection,
) -> Arc<dyn ChannelPublicModuleReadPort> {
    Arc::new(ChannelService::new(db))
}

fn public_module_read_scope(context: &PortContext) -> Result<(uuid::Uuid, Duration), PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == CHANNEL_PUBLIC_MODULE_READ_CLAIM)
    {
        return Err(PortError::forbidden(
            "channel.public_module_forbidden",
            "Channel availability access is denied",
        ));
    }
    let tenant_id = parse_tenant_id(context)?;
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    if deadline > MAX_PUBLIC_MODULE_READ_DEADLINE {
        return Err(PortError::validation(
            "channel.public_module_request_invalid",
            "Channel availability request exceeds its bounds",
        ));
    }
    Ok((tenant_id, deadline))
}

#[async_trait]
impl ChannelPublicModuleReadPort for ChannelService {
    async fn is_public_module_available(
        &self,
        context: PortContext,
        request: ReadChannelPublicModule,
    ) -> Result<bool, PortError> {
        read_public_module(&self.db, context, request).await
    }
}

async fn read_public_module(
    connection: &impl ConnectionTrait,
    context: PortContext,
    request: ReadChannelPublicModule,
) -> Result<bool, PortError> {
    let (tenant_id, deadline) = public_module_read_scope(&context)?;
    let module_slug = normalize_module_slug(&request.module_slug).map_err(|_| {
        PortError::validation(
            "channel.public_module_request_invalid",
            "Channel availability request exceeds its bounds",
        )
    })?;
    let (selector, required_identity) = match request.channel {
        ChannelPublicModuleSelector::Id(id) | ChannelPublicModuleSelector::IdAndSlug { id, .. }
            if id.is_nil() =>
        {
            return Err(PortError::validation(
                "channel.public_module_request_invalid",
                "Channel ID must not be nil",
            ));
        }
        ChannelPublicModuleSelector::Id(id) => {
            (Condition::all().add(channel::Column::Id.eq(id)), true)
        }
        ChannelPublicModuleSelector::Slug(slug) => {
            let slug = normalize_channel_slug(&slug).map_err(|_| {
                PortError::validation(
                    "channel.public_module_request_invalid",
                    "Channel slug exceeds its bounds",
                )
            })?;
            (Condition::all().add(channel::Column::Slug.eq(slug)), false)
        }
        ChannelPublicModuleSelector::IdAndSlug { id, slug } => {
            let canonical = normalize_channel_slug(&slug).map_err(|_| {
                PortError::validation(
                    "channel.public_module_request_invalid",
                    "Channel slug exceeds its bounds",
                )
            })?;
            if canonical != slug {
                return Ok(false);
            }
            (
                Condition::all()
                    .add(channel::Column::Id.eq(id))
                    .add(channel::Column::Slug.eq(slug)),
                false,
            )
        }
    };

    let query = channel::Entity::find()
        .filter(channel::Column::TenantId.eq(tenant_id))
        .filter(selector);
    let state = tokio::time::timeout(
        deadline,
        ChannelService::read_module_availability(connection, query, &module_slug),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "channel.public_module_timeout",
            "Channel availability read timed out",
        )
    })?
    .map_err(map_channel_error)?;
    match state {
        Some(enabled) => Ok(enabled),
        None if required_identity => Err(PortError::not_found(
            "channel.public_module_channel_not_found",
            "Channel is not available in this tenant",
        )),
        None => Ok(false),
    }
}

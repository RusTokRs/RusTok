use std::{collections::HashSet, sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{ChannelContext, PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ChannelStorefrontModuleAdmissionPort, ReadChannelPublicModule, StorefrontModuleRequestChannel,
};
use sea_orm::{ColumnTrait, Condition, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect};

use super::{ChannelService, normalize_channel_slug, normalize_module_slug};
use crate::entities::{channel, channel_module_binding};
use crate::ports::{map_channel_error, parse_tenant_id};
use crate::{ChannelError, ChannelResult};

const MAX_PUBLIC_MODULE_READ_DEADLINE: Duration = Duration::from_secs(30);

impl ChannelService {
    /// Intersect the tenant's effective storefront policy with the active
    /// channel's public module bindings. A channel can disable, never install
    /// or re-enable, a module outside that policy.
    async fn admit_storefront_modules_in_snapshot(
        &self,
        tenant_id: uuid::Uuid,
        request: StorefrontModuleRequestChannel<'_>,
        selected: Option<&ChannelContext>,
        mut enabled: Vec<String>,
    ) -> ChannelResult<Vec<String>> {
        if tenant_id.is_nil() || request.tenant_id != tenant_id {
            return Err(ChannelError::Validation(
                "storefront module tenant mismatch".into(),
            ));
        }
        let (id, slug) = match (request.id, request.slug, selected) {
            (None, None, None) => return Ok(enabled),
            (Some(id), Some(slug), Some(context))
                if context.id == id
                    && context.slug == slug
                    && context.tenant_id == tenant_id
                    && context.is_active =>
            {
                (id, slug)
            }
            _ => {
                return Err(ChannelError::Validation(
                    "storefront module channel mismatch".into(),
                ));
            }
        };

        let txn = self.begin_resolution_snapshot().await?;
        let model = Self::ensure_channel_for_tenant_on(&txn, tenant_id, id).await?;
        if !model.is_active || model.slug != slug {
            return Err(ChannelError::NotFound(id));
        }
        let disabled: HashSet<String> = channel_module_binding::Entity::find()
            .filter(channel_module_binding::Column::ChannelId.eq(id))
            .filter(channel_module_binding::Column::IsEnabled.eq(false))
            .select_only()
            .column(channel_module_binding::Column::ModuleSlug)
            .into_tuple::<String>()
            .all(&txn)
            .await?
            .into_iter()
            .collect();
        txn.commit().await?;
        enabled.retain(|slug| !disabled.contains(slug));
        Ok(enabled)
    }
}

pub fn in_process_public_module_read_port(
    db: DatabaseConnection,
) -> Arc<dyn ChannelPublicModuleReadPort> {
    Arc::new(ChannelService::new(db))
}

pub fn in_process_storefront_module_admission_port(
    db: DatabaseConnection,
) -> Arc<dyn ChannelStorefrontModuleAdmissionPort> {
    Arc::new(ChannelService::new(db))
}

#[async_trait]
impl ChannelStorefrontModuleAdmissionPort for ChannelService {
    async fn admit_storefront_modules(
        &self,
        context: PortContext,
        request: StorefrontModuleRequestChannel<'_>,
        selected: Option<&ChannelContext>,
        enabled: Vec<String>,
    ) -> Result<Vec<String>, PortError> {
        let (tenant_id, deadline) = public_module_read_scope(&context)?;
        tokio::time::timeout(
            deadline,
            self.admit_storefront_modules_in_snapshot(tenant_id, request, selected, enabled),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "channel.public_module_timeout",
                "Channel availability read timed out",
            )
        })?
        .map_err(map_channel_error)
    }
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
        let (tenant_id, deadline) = public_module_read_scope(&context)?;
        let module_slug = normalize_module_slug(&request.module_slug).map_err(|_| {
            PortError::validation(
                "channel.public_module_request_invalid",
                "Channel availability request exceeds its bounds",
            )
        })?;
        let (selector, required_identity) = match request.channel {
            ChannelPublicModuleSelector::Id(id)
            | ChannelPublicModuleSelector::IdAndSlug { id, .. }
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
        let state =
            tokio::time::timeout(deadline, self.read_module_availability(query, &module_slug))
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
}

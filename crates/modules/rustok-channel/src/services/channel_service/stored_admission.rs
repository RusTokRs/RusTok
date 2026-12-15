use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    CHANNEL_STORED_ADMISSION_CLAIM, ChannelSelection, StoredChannelAdmission,
    StoredChannelAdmissionPort,
};
use sea_orm::{
    ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QuerySelect,
    sea_query::{Expr, ExprTrait, Query},
};

use super::{ChannelService, normalize_channel_slug, normalize_module_slug};
use crate::{
    entities::{channel, channel_module_binding},
    ports::{map_channel_error, parse_tenant_id, validate_slug_selector},
};

pub fn in_process_stored_channel_admission_port(
    db: DatabaseConnection,
) -> Arc<dyn StoredChannelAdmissionPort> {
    Arc::new(ChannelService::new(db))
}

#[async_trait]
impl StoredChannelAdmissionPort for ChannelService {
    async fn read_stored_channel_admission(
        &self,
        context: PortContext,
        selector: ChannelSelection,
        required_modules: &[&str],
    ) -> Result<StoredChannelAdmission, PortError> {
        context.require_read_semantics()?;
        if context.actor.kind != PortActorKind::Service
            || context.actor.id.trim().is_empty()
            || !context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_STORED_ADMISSION_CLAIM)
        {
            return Err(PortError::forbidden(
                "channel.stored_admission_forbidden",
                "Stored Channel admission requires a dedicated service grant",
            ));
        }

        let tenant = parse_tenant_id(&context)?;
        let deadline = Duration::from_millis(context.deadline_ms.unwrap_or_default());
        let invalid_request = || {
            PortError::validation(
                "channel.stored_admission_invalid",
                "Stored Channel admission request exceeds its bounds",
            )
        };
        if required_modules.is_empty()
            || required_modules.len() > 16
            || deadline > Duration::from_secs(30)
        {
            return Err(invalid_request());
        }
        let modules = required_modules
            .iter()
            .map(|slug| normalize_module_slug(slug).map_err(|_| invalid_request()))
            .collect::<Result<Vec<_>, _>>()?;
        let (id, slug) = match &selector {
            ChannelSelection::Id(id) => (Some(*id), None),
            ChannelSelection::Slug(slug) => (None, Some(slug)),
            ChannelSelection::IdAndSlug { id, slug } => (Some(*id), Some(slug)),
        };
        if id.is_some_and(|id| id.is_nil()) {
            return Err(PortError::validation(
                "channel.selector_invalid",
                "Channel selection requires non-nil identities",
            ));
        }
        let slug = slug.map(|slug| validate_slug_selector(slug)).transpose()?;

        let scoped = channel::Entity::find()
            .filter(channel::Column::TenantId.eq(tenant))
            .filter(channel::Column::IsActive.eq(true));
        // For a stored pair, resolve by ID and then compare the canonical slug.
        // Looking up by the slug instead could silently pick a replacement row.
        let scoped = match id {
            Some(id) => scoped.filter(channel::Column::Id.eq(id)),
            None => scoped
                .filter(channel::Column::Slug.eq(slug.as_deref().ok_or_else(invalid_request)?)),
        };
        let denied = Query::select()
            .column(channel_module_binding::Column::ChannelId)
            .from(channel_module_binding::Entity)
            .and_where(channel_module_binding::Column::ModuleSlug.is_in(modules))
            .and_where(channel_module_binding::Column::IsEnabled.eq(false))
            .to_owned();
        let (stored_slug, permits_modules) = tokio::time::timeout(
            deadline,
            scoped
                .select_only()
                .column(channel::Column::Slug)
                .expr_as(
                    Expr::col((channel::Entity, channel::Column::Id)).not_in_subquery(denied),
                    "permits_modules",
                )
                .into_tuple::<(String, bool)>()
                .one(&self.db),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "port.deadline_exceeded",
                "channel read port call exceeded the caller's deadline budget",
            )
        })?
        .map_err(|error| map_channel_error(error.into()))?
        .ok_or_else(|| {
            PortError::not_found(
                "channel.not_found",
                "The selected channel is not available in this tenant",
            )
        })?;
        let canonical_slug = normalize_channel_slug(&stored_slug).map_err(|_| {
            PortError::invariant_violation(
                "channel.projection_invalid",
                "The Channel owner returned an invalid channel slug",
            )
        })?;
        if slug
            .as_ref()
            .is_some_and(|expected| expected != &canonical_slug)
        {
            return Err(PortError::validation(
                "channel.selector_mismatch",
                "Channel ID and slug must identify the same channel",
            ));
        }
        Ok(StoredChannelAdmission {
            canonical_slug,
            permits_modules,
        })
    }
}

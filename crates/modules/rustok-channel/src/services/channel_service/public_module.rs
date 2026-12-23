use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleReadPort, ChannelPublicModuleSelector,
    ChannelPublicModuleTransactionReadPort, ReadChannelPublicModule,
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    EntityTrait, QueryFilter, Statement,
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

pub fn in_process_public_module_transaction_read_port()
-> Arc<dyn ChannelPublicModuleTransactionReadPort> {
    Arc::new(PostgresPublicModuleTransaction)
}

struct PostgresPublicModuleTransaction;

#[async_trait]
impl ChannelPublicModuleTransactionReadPort for PostgresPublicModuleTransaction {
    async fn is_public_module_available_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        request: ReadChannelPublicModule,
    ) -> Result<bool, PortError> {
        if transaction.get_database_backend() != DbBackend::Postgres {
            return Err(PortError::invariant_violation(
                "channel.public_module_transaction_backend_unsupported",
                "Channel public module snapshots require PostgreSQL",
            ));
        }
        read_public_module(transaction, context, request).await
    }

    async fn current_public_module_slug_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        channel_id: uuid::Uuid,
        module_slug: &str,
        minimum_revision: u64,
    ) -> Result<Option<String>, PortError> {
        let (tenant_id, deadline) = public_module_read_scope(&context)?;
        let invalid = || {
            PortError::validation(
                "channel.public_module_request_invalid",
                "Invalid revision-aware Channel request",
            )
        };
        let minimum = i64::try_from(minimum_revision).map_err(|_| invalid())?;
        let module_slug = normalize_module_slug(module_slug).map_err(|_| invalid())?;
        if transaction.get_database_backend() != DbBackend::Postgres
            || channel_id.is_nil()
            || minimum <= 0
        {
            return Err(invalid());
        }
        let behind = || {
            PortError::unavailable(
                "channel.public_module_revision_unavailable",
                "Committed Channel revision is not visible",
            )
        };
        tokio::time::timeout(deadline, async {
            let owner = transaction.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT slug, index_revision AS revision FROM channels WHERE tenant_id = $1 AND id = $2
                 UNION ALL
                 SELECT NULL::text, source_version FROM channel_index_tombstones
                 WHERE tenant_id = $1 AND channel_id = $2
                   AND NOT EXISTS (SELECT 1 FROM channels WHERE tenant_id = $1 AND id = $2)",
                [tenant_id.into(), channel_id.into()],
            )).await.map_err(|err| map_channel_error(err.into()))?.ok_or_else(behind)?;
            let revision: i64 = owner.try_get("", "revision")
                .map_err(|err| map_channel_error(err.into()))?;
            if revision < minimum {
                return Err(behind());
            }
            let Some(slug) = owner.try_get::<Option<String>>("", "slug")
                .map_err(|err| map_channel_error(err.into()))? else {
                return Ok(None);
            };
            let query = channel::Entity::find_by_id(channel_id)
                .filter(channel::Column::TenantId.eq(tenant_id))
                .filter(channel::Column::Slug.eq(&slug));
            match ChannelService::read_module_availability(transaction, query, &module_slug)
                .await.map_err(map_channel_error)? {
                Some(true) => Ok(Some(slug)),
                Some(false) => Ok(None),
                None => Err(behind()),
            }
        }).await.map_err(|_| PortError::timeout(
            "channel.public_module_timeout", "Channel availability read timed out",
        ))?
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

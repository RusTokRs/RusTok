use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelActiveIdentityTransactionReadPort, ChannelSelection,
    normalize_channel_selection_slug,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, QueryFilter,
    QuerySelect, Statement,
};
use uuid::Uuid;

use crate::entities::channel;
use crate::ports::{map_channel_error, parse_tenant_id};

pub fn in_process_active_identity_transaction_read_port()
-> Arc<dyn ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>> {
    Arc::new(PostgresActiveChannelIdentity)
}

struct PostgresActiveChannelIdentity;

fn read_scope(
    transaction: &DatabaseTransaction,
    context: &PortContext,
) -> Result<(Uuid, Duration), PortError> {
    context.require_read_semantics()?;
    if context.actor.kind != PortActorKind::Service
        || context.actor.id.trim().is_empty()
        || !context
            .claims
            .iter()
            .any(|claim| claim == CHANNEL_ACTIVE_SELECTION_CLAIM)
    {
        return Err(PortError::forbidden(
            "channel.active_identity_forbidden",
            "Channel identity read is denied",
        ));
    }
    let tenant = parse_tenant_id(context)?;
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or_default());
    if transaction.get_database_backend() != DbBackend::Postgres
        || deadline > Duration::from_secs(30)
    {
        return Err(PortError::validation(
            "channel.active_identity_invalid",
            "Channel identity snapshot requires PostgreSQL and a bounded deadline",
        ));
    }
    Ok((tenant, deadline))
}

fn timeout() -> PortError {
    PortError::timeout(
        "channel.active_identity_timeout",
        "Channel identity read timed out",
    )
}

#[async_trait]
impl ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>
    for PostgresActiveChannelIdentity
{
    async fn is_active_identity_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        selector: ChannelSelection,
    ) -> Result<bool, PortError> {
        let (tenant, deadline) = read_scope(transaction, &context)?;
        let (id, slug) = match selector {
            ChannelSelection::Id(id) => (Some(id), None),
            ChannelSelection::Slug(slug) => (None, Some(slug)),
            ChannelSelection::IdAndSlug { id, slug } => (Some(id), Some(slug)),
        };
        if id.is_some_and(|id| id.is_nil()) {
            return Err(PortError::validation(
                "channel.active_identity_invalid",
                "Channel ID must not be nil",
            ));
        }
        let slug = match slug {
            Some(slug) => {
                let canonical = normalize_channel_selection_slug(&slug)?;
                if canonical != slug {
                    return Ok(false);
                }
                Some(canonical)
            }
            None => None,
        };
        let mut query = channel::Entity::find()
            .select_only()
            .column(channel::Column::Id)
            .filter(channel::Column::TenantId.eq(tenant))
            .filter(channel::Column::IsActive.eq(true));
        if let Some(id) = id {
            query = query.filter(channel::Column::Id.eq(id));
        }
        if let Some(slug) = slug {
            query = query.filter(channel::Column::Slug.eq(slug));
        }
        let found = tokio::time::timeout(deadline, query.into_tuple::<Uuid>().one(transaction))
            .await
            .map_err(|_| timeout())?
            .map_err(|err| map_channel_error(err.into()))?;
        Ok(found.is_some())
    }

    async fn current_active_channel_slug_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        channel_id: Uuid,
        minimum_revision: u64,
    ) -> Result<Option<String>, PortError> {
        let (tenant, deadline) = read_scope(transaction, &context)?;
        let invalid = || {
            PortError::validation(
                "channel.active_identity_invalid",
                "Invalid revision-aware Channel identity request",
            )
        };
        let minimum = i64::try_from(minimum_revision).map_err(|_| invalid())?;
        if channel_id.is_nil() || minimum <= 0 {
            return Err(invalid());
        }
        let behind = || {
            PortError::unavailable(
                "channel.active_identity_revision_unavailable",
                "Committed Channel revision is not visible",
            )
        };
        // One snapshot observation of live identity or retained deletion. No
        // policy rows or second read can turn an absent fact into a dismissal.
        tokio::time::timeout(deadline, async {
            let owner = transaction.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT slug, is_active, index_revision AS revision FROM channels WHERE tenant_id = $1 AND id = $2
                 UNION ALL
                 SELECT NULL::text, FALSE, source_version FROM channel_index_tombstones
                 WHERE tenant_id = $1 AND channel_id = $2
                   AND NOT EXISTS (SELECT 1 FROM channels WHERE tenant_id = $1 AND id = $2)",
                [tenant.into(), channel_id.into()],
            )).await.map_err(|err| map_channel_error(err.into()))?.ok_or_else(behind)?;
            let revision: i64 = owner.try_get("", "revision").map_err(|err| map_channel_error(err.into()))?;
            if revision < minimum { return Err(behind()); }
            let active: bool = owner.try_get("", "is_active").map_err(|err| map_channel_error(err.into()))?;
            let slug: Option<String> = owner.try_get("", "slug").map_err(|err| map_channel_error(err.into()))?;
            if !active { return Ok(None); }
            let slug = slug.ok_or_else(behind)?;
            if !normalize_channel_selection_slug(&slug).is_ok_and(|canonical| canonical == slug) {
                return Err(PortError::invariant_violation("channel.active_identity_projection_invalid", "Stored active Channel slug is invalid"));
            }
            Ok(Some(slug))
        }).await.map_err(|_| timeout())?
    }
}

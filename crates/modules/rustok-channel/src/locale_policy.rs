//! Selected Channel-owned locale policy persistence and command admission.
use async_trait::async_trait;
use rustok_api::{PortActorKind, PortContext, PortError};
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_KEY, CHANNEL_LOCALE_POLICY_READ_CLAIM, CHANNEL_LOCALE_POLICY_WRITE_CLAIM,
    ChannelLocaleConfiguration, ChannelLocalePolicyPort, ChannelLocalePolicyTransactionPort,
    ChannelLocaleProjection, ReplaceChannelLocalePolicy, SharedChannelLocalePolicyPort,
    SharedChannelLocalePolicyTransactionPort,
};
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, DbBackend, EntityTrait, QueryFilter, QuerySelect,
};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

use crate::ports::{map_channel_error, parse_tenant_id};
use crate::{ChannelError, ChannelService, SalesChannelIndexEventWriter, entities::channel};

struct NativeLocalePolicies {
    owner: ChannelService,
}

pub fn in_process_channel_locale_policy_port(
    db: DatabaseConnection,
    events: Option<SalesChannelIndexEventWriter>,
) -> SharedChannelLocalePolicyPort {
    Arc::new(NativeLocalePolicies {
        owner: ChannelService::for_mutation(db, events),
    })
}

fn projection(row: channel::Model) -> Result<ChannelLocaleProjection, PortError> {
    let configuration = ChannelLocaleConfiguration::from_settings(&row.settings)?;
    Ok(ChannelLocaleProjection {
        tenant_id: row.tenant_id,
        channel_id: row.id,
        slug: row.slug,
        is_active: row.is_active,
        configuration,
    })
}

fn admit(context: &PortContext, channel: Uuid, write: bool) -> Result<Uuid, PortError> {
    context.require_deadline_semantics()?;
    let claim = if write {
        CHANNEL_LOCALE_POLICY_WRITE_CLAIM
    } else {
        CHANNEL_LOCALE_POLICY_READ_CLAIM
    };
    let actor_ok = if write {
        context.actor.kind == PortActorKind::User
            && context
                .actor
                .id
                .parse::<Uuid>()
                .is_ok_and(|id| !id.is_nil())
    } else {
        context.actor.kind == PortActorKind::Service && !context.actor.id.trim().is_empty()
    };
    if !actor_ok || !context.claims.iter().any(|value| value == claim) {
        return Err(PortError::forbidden(
            "channel.locale_policy_forbidden",
            "Missing Channel language policy grant",
        ));
    }
    if channel.is_nil() || context.deadline_ms.is_none_or(|ms| ms > 30_000) {
        return Err(PortError::validation(
            "channel.locale_policy_scope_invalid",
            "Exact Channel identity and bounded deadline required",
        ));
    }
    parse_tenant_id(context)
}

#[async_trait]
impl ChannelLocalePolicyPort for NativeLocalePolicies {
    async fn read_locale_policy(
        &self,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<ChannelLocaleProjection, PortError> {
        let tenant_id = admit(&context, channel_id, false)?;
        let row = tokio::time::timeout(
            Duration::from_millis(context.deadline_ms.unwrap_or(0)),
            self.owner.ensure_channel_for_tenant(tenant_id, channel_id),
        )
        .await
        .map_err(|_| {
            PortError::timeout(
                "channel.locale_policy_timeout",
                "Channel language policy read timed out",
            )
        })?
        .map_err(map_channel_error)?;
        let result = projection(row)?;
        result.verify_scope(tenant_id, channel_id, None)?;
        Ok(result)
    }

    async fn read_resolved_locale_policy(
        &self,
        context: PortContext,
        channel: &rustok_api::ChannelContext,
    ) -> Result<ChannelLocaleProjection, PortError> {
        let tenant_id = admit(&context, channel.id, false)?;
        if !channel.is_active || channel.tenant_id != tenant_id {
            return Err(PortError::forbidden(
                "channel.locale_policy_unavailable",
                "An active Channel in this tenant is required",
            ));
        }
        let result = ChannelLocaleProjection {
            tenant_id: channel.tenant_id,
            channel_id: channel.id,
            slug: channel.slug.clone(),
            is_active: channel.is_active,
            configuration: ChannelLocaleConfiguration::from_settings(&channel.settings)?,
        };
        result.verify_scope(tenant_id, channel.id, Some(&channel.slug))?;
        Ok(result)
    }

    async fn replace_publication_locale_policy(
        &self,
        context: PortContext,
        channel_id: Uuid,
        request: ReplaceChannelLocalePolicy,
    ) -> Result<ChannelLocaleProjection, PortError> {
        let tenant_id = admit(&context, channel_id, true)?;
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or(0));
        tokio::time::timeout(budget, async {
            if request.expected_revision < 0 {
                return Err(PortError::validation(
                    "channel.locale_revision_invalid",
                    "Invalid expected revision",
                ));
            }
            request.policy.validate()?;
            let txn = self
                .owner
                .begin_write_tx(tenant_id)
                .await
                .map_err(map_channel_error)?;
            let row = ChannelService::load_channel_for_write(&txn, tenant_id, channel_id)
                .await
                .map_err(map_channel_error)?;
            let prior = ChannelLocaleConfiguration::from_settings(&row.settings)?;
            if prior.revision != request.expected_revision {
                return Err(PortError::conflict(
                    "channel.locale_policy_stale",
                    "Reload Channel languages before saving",
                ));
            }
            if prior.policy == request.policy {
                let result = projection(row)?;
                txn.commit()
                    .await
                    .map_err(ChannelError::from)
                    .map_err(map_channel_error)?;
                return Ok(result);
            }
            let next = ChannelLocaleConfiguration {
                revision: prior.revision.checked_add(1).ok_or_else(|| {
                    PortError::invariant_violation(
                        "channel.locale_revision_exhausted",
                        "Channel language revision exhausted",
                    )
                })?,
                policy: request.policy,
            };
            let mut settings = row.settings.clone();
            let value = serde_json::to_value(next).map_err(|_| {
                PortError::invariant_violation(
                    "channel.locale_policy_invalid",
                    "Invalid Channel language policy",
                )
            })?;
            settings
                .as_object_mut()
                .ok_or_else(|| {
                    PortError::invariant_violation(
                        "channel.settings_invalid",
                        "Invalid Channel settings",
                    )
                })?
                .insert(CHANNEL_LOCALE_POLICY_KEY.into(), value);
            let settings = crate::services::channel_service::normalize_channel_settings(settings)
                .map_err(map_channel_error)?;
            let mut active: channel::ActiveModel = row.into();
            active.settings = Set(settings);
            active.updated_at = Set(chrono::Utc::now().into());
            let updated = active
                .update(&txn)
                .await
                .map_err(ChannelError::from)
                .map_err(map_channel_error)?;
            self.owner
                .publish_index_refresh(&txn, tenant_id, channel_id, false)
                .await
                .map_err(map_channel_error)?;
            let result = projection(updated)?;
            result.verify_scope(tenant_id, channel_id, None)?;
            txn.commit()
                .await
                .map_err(ChannelError::from)
                .map_err(map_channel_error)?;
            Ok(result)
        })
        .await
        .map_err(|_| {
            PortError::timeout(
                "channel.locale_policy_timeout",
                "Channel language policy write timed out; read current revision",
            )
        })?
    }
}

/// The owner joins the caller's transaction, never its own database pool.
pub fn in_process_channel_locale_policy_transaction_port()
-> SharedChannelLocalePolicyTransactionPort<DatabaseTransaction> {
    Arc::new(NativeChannelLocaleTransaction)
}

struct NativeChannelLocaleTransaction;

impl NativeChannelLocaleTransaction {
    async fn read_on(
        transaction: &DatabaseTransaction,
        context: PortContext,
        channel_id: Uuid,
        expected_slug: Option<&str>,
        authoring: bool,
    ) -> Result<ChannelLocaleProjection, PortError> {
        let tenant_id = admit(&context, channel_id, false)?;
        if context
            .channel
            .as_deref()
            .zip(expected_slug)
            .is_some_and(|(context_slug, requested)| context_slug != requested)
        {
            return Err(PortError::validation(
                "channel.locale_policy_scope_invalid",
                "Conflicting Channel scope in context",
            ));
        }
        let expected_slug = expected_slug.or(context.channel.as_deref());
        if let Some(slug) = expected_slug {
            if rustok_channel_ports::normalize_channel_selection_slug(slug)? != slug {
                return Err(PortError::validation(
                    "channel.locale_policy_scope_invalid",
                    "Exact canonical Channel slug required",
                ));
            }
        }
        let budget = Duration::from_millis(context.deadline_ms.unwrap_or_default());
        tokio::time::timeout(budget, async {
            if authoring {
                // Parent first. The shared active namespace fence prevents
                // deactivation/deletion; SQLite reserves its writer before reads.
                if !rustok_api::storage_namespace::lock_active_storage_namespace(
                    transaction,
                    tenant_id,
                )
                .await
                .map_err(|error| map_channel_error(error.into()))?
                {
                    return Err(PortError::forbidden(
                        "channel.locale_namespace_unavailable",
                        "Active storage namespace required",
                    ));
                }
            }
            let query = channel::Entity::find_by_id(channel_id)
                .filter(channel::Column::TenantId.eq(tenant_id));
            let query = if authoring {
                query.filter(channel::Column::IsActive.eq(true))
            } else {
                query
            };
            let query = if authoring && transaction.get_database_backend() == DbBackend::Postgres {
                query.lock_shared()
            } else {
                query
            };
            let row = query
                .one(transaction)
                .await
                .map_err(|error| map_channel_error(error.into()))?
                .ok_or_else(|| {
                    PortError::not_found(
                        "channel.locale_policy_unavailable",
                        "Channel not found in the selected scope",
                    )
                })?;
            let result = projection(row)?;
            result.verify_scope(tenant_id, channel_id, expected_slug)?;
            if authoring {
                result.authoring_locale_for(tenant_id, channel_id, expected_slug, None)?;
            }
            Ok(result)
        })
        .await
        .map_err(|_| {
            PortError::timeout(
                "channel.locale_policy_timeout",
                "Channel transaction policy read timed out",
            )
        })?
    }
}

#[async_trait]
impl ChannelLocalePolicyTransactionPort<DatabaseTransaction> for NativeChannelLocaleTransaction {
    async fn read_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        channel_id: Uuid,
        expected_slug: Option<&str>,
    ) -> Result<ChannelLocaleProjection, PortError> {
        Self::read_on(transaction, context, channel_id, expected_slug, false).await
    }

    async fn read_for_authoring_in(
        &self,
        transaction: &DatabaseTransaction,
        context: PortContext,
        channel_id: Uuid,
        expected_slug: Option<&str>,
    ) -> Result<ChannelLocaleProjection, PortError> {
        Self::read_on(transaction, context, channel_id, expected_slug, true).await
    }
}

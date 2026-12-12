//! Selected channel-stock deployment and internal bounded backfill.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use rustok_api::PortContext;
use rustok_core::ModuleRuntimeExtensions;
use rustok_inventory::source_history::InventoryChannelBackfillKey;
use rustok_runtime::ModuleWorkRegistrations;
use sea_orm::{DatabaseConnection, DbBackend};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::backfill_worker::{BackfillRegistration, BackfillTarget};
use super::channel_projection::{ChannelStockRefreshError as E, StockBatch, refresh_batch};

/// Explicit tenant, Index destination and exact channel scopes for changed
/// Inventory facts. Nothing is enrolled unless the composition inserts this extension.
#[derive(Clone, Default)]
pub struct ChannelStockEventScopes(BTreeMap<Uuid, TenantChannelStockScopes>);

#[derive(Clone)]
pub(super) struct TenantChannelStockScopes {
    pub index_storage_id: Uuid,
    pub channels: Vec<(Uuid, String)>,
}

impl ChannelStockEventScopes {
    pub(super) fn for_tenant(&self, tenant: Uuid) -> Option<&TenantChannelStockScopes> {
        self.0.get(&tenant)
    }

    /// Bound the per-event fan-out and reject duplicate or ambiguous selectors.
    pub fn register(
        &mut self,
        tenant_id: Uuid,
        index_storage_id: Uuid,
        mut channels: Vec<(Uuid, String)>,
    ) -> Result<(), E> {
        let mut ids = BTreeSet::new();
        let mut slugs = BTreeSet::new();
        if tenant_id.is_nil()
            || index_storage_id.is_nil()
            || !(1..=16).contains(&channels.len())
            || channels.iter().any(|(id, slug)| {
                id.is_nil()
                    || slug.trim() != slug
                    || slug.is_empty()
                    || slug.len() > 100
                    || !ids.insert(*id)
                    || !slugs.insert(slug)
            })
            || self.0.contains_key(&tenant_id)
        {
            return Err(E::Invalid);
        }
        channels.sort_unstable_by_key(|(id, _)| *id);
        self.0.insert(
            tenant_id,
            TenantChannelStockScopes {
                index_storage_id,
                channels,
            },
        );
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TenantConfig {
    tenant_id: Uuid,
    index_storage_id: Uuid,
    channels: Vec<ChannelConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChannelConfig {
    id: Uuid,
    slug: String,
    backfill_id: Option<Uuid>,
}

/// Install the explicit allowlist before listener construction. No schema
/// creation, serving switch or direct write happens here. The scheduler
/// later runs only scopes carrying an explicit backfill ID.
pub fn configure_channel_stock_events(
    extensions: &mut ModuleRuntimeExtensions,
    db: &DatabaseConnection,
    raw: &str,
) -> Result<(), E> {
    if raw.len() > 64 * 1024 {
        return Err(E::Invalid);
    }
    let entries: Vec<TenantConfig> = serde_json::from_str(raw).map_err(|_| E::Invalid)?;
    if entries.is_empty() {
        return Ok(());
    }
    if entries.len() > 256
        || db.get_database_backend() != DbBackend::Postgres
        || !extensions.contains::<rustok_inventory::InventoryRuntimeSelected>()
        || extensions.contains::<ChannelStockEventScopes>()
    {
        return Err(E::Invalid);
    }
    let mut scopes = ChannelStockEventScopes::default();
    let mut backfills = Vec::new();
    for entry in entries {
        for channel in &entry.channels {
            if let Some(backfill_id) = channel.backfill_id {
                if backfill_id.is_nil() {
                    return Err(E::Invalid);
                }
                backfills.push(BackfillTarget {
                    tenant_id: entry.tenant_id,
                    key: InventoryChannelBackfillKey {
                        index_storage_id: entry.index_storage_id,
                        channel_id: channel.id,
                        channel_slug: channel.slug.clone(),
                        backfill_id,
                    },
                });
            }
        }
        scopes.register(
            entry.tenant_id,
            entry.index_storage_id,
            entry
                .channels
                .into_iter()
                .map(|ch| (ch.id, ch.slug))
                .collect(),
        )?;
    }
    if !backfills.is_empty() {
        extensions
            .get_or_insert_with::<ModuleWorkRegistrations, _>(Default::default)
            .register(Arc::new(BackfillRegistration(backfills)));
    }
    extensions.insert(scopes);
    Ok(())
}

/// A trusted internal checkpoint. Never accept its raw encoding over a public transport.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelStockCheckpoint {
    tenant_id: Uuid,
    baseline_id: Uuid,
    index_storage_id: Uuid,
    channel_id: Uuid,
    channel_slug: String,
    after_variant_id: Uuid,
}

#[derive(Debug)]
pub struct ChannelStockBackfillPage {
    pub scanned: usize,
    pub next: Option<ChannelStockCheckpoint>,
}

impl ChannelStockEventScopes {
    /// Backfill one active configured scope on an authenticated, tenant-bound
    /// Inventory context. Advance the caller-owned checkpoint only after the
    /// destination commits. Concurrent behind-cursor changes still use Events.
    pub async fn backfill_page(
        &self,
        db: &DatabaseConnection,
        context: &PortContext,
        baseline_id: Uuid,
        channel_id: Uuid,
        checkpoint: Option<&ChannelStockCheckpoint>,
        limit: usize,
    ) -> Result<ChannelStockBackfillPage, E> {
        let tenant_id = context.tenant_id.parse().map_err(|_| E::Invalid)?;
        let scope = self.for_tenant(tenant_id).ok_or(E::Invalid)?;
        let slug = scope
            .channels
            .iter()
            .find(|(id, _)| *id == channel_id)
            .map(|(_, slug)| slug.as_str())
            .ok_or(E::Invalid)?;
        if context.channel.as_deref() != Some(slug) {
            return Err(E::Invalid);
        }
        let stamp = |after_variant_id| ChannelStockCheckpoint {
            tenant_id,
            baseline_id,
            index_storage_id: scope.index_storage_id,
            channel_id,
            channel_slug: slug.to_owned(),
            after_variant_id,
        };
        let after = if let Some(checkpoint) = checkpoint {
            let id = checkpoint.after_variant_id;
            if id.is_nil() || *checkpoint != stamp(id) {
                return Err(E::Invalid);
            }
            Some(id)
        } else {
            None
        };
        let page = refresh_batch(
            db,
            context,
            baseline_id,
            StockBatch::Page { after, limit },
            scope.index_storage_id,
            &[(channel_id, slug)],
            false,
        )
        .await?;
        Ok(ChannelStockBackfillPage {
            scanned: page.scanned,
            next: page.next.map(stamp),
        })
    }
}

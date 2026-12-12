use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use rustok_core::{
    ModuleEventListenerContext,
    events::{
        ContractEventEnvelope, ContractEventPayload, DomainEvent, EventEnvelope, EventHandler,
        HandlerResult,
    },
};
use rustok_index::{
    EntityKey, IndexReplayJobEnqueueRequest, IndexSourceRefreshEventDelivery,
    PostgresIndexReplayJobStore, PostgresMutationStore, PostgresSchemaRegistrationStore,
    SharedIndexMutationEventRegistry, SharedIndexSchemaRegistry, SharedIndexSourceRegistry,
    persist_index_source_refresh,
};
use rustok_inventory::source_history::InventorySourceEvent;
use sea_orm::DatabaseConnection;
use uuid::Uuid;

use super::{
    INVENTORY_STOCK_INDEX_SOURCE,
    channel_projection::{ChannelStockRefreshError, refresh_channels},
    schema::{schema_ref, stock_schema},
    source::InventoryStockSource,
};

/// Explicit tenant, Index destination and exact channel scopes for changed
/// Inventory facts. Nothing is enrolled unless the composition inserts this extension.
#[derive(Clone, Default)]
pub struct ChannelStockEventScopes(BTreeMap<Uuid, TenantChannelStockScopes>);

#[derive(Clone)]
struct TenantChannelStockScopes {
    index_storage_id: Uuid,
    channels: Vec<(Uuid, String)>,
}

impl ChannelStockEventScopes {
    /// Bound the per-event fan-out and reject duplicate or ambiguous selectors.
    pub fn register(
        &mut self,
        tenant_id: Uuid,
        index_storage_id: Uuid,
        mut channels: Vec<(Uuid, String)>,
    ) -> Result<(), ChannelStockRefreshError> {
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
            return Err(ChannelStockRefreshError::Invalid);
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

pub(super) struct InventoryStockEventHandler {
    db: DatabaseConnection,
    channel_scopes: Option<ChannelStockEventScopes>,
    source: InventoryStockSource,
    schemas: Option<SharedIndexSchemaRegistry>,
    sources: Option<SharedIndexSourceRegistry>,
    events: Option<SharedIndexMutationEventRegistry>,
}

impl InventoryStockEventHandler {
    pub(super) fn new(context: &ModuleEventListenerContext<'_>) -> Self {
        Self {
            db: context.db.clone(),
            channel_scopes: context.extensions.get::<ChannelStockEventScopes>().cloned(),
            source: InventoryStockSource::new(
                context.db.clone(),
                context
                    .extensions
                    .get::<rustok_auth::WorkerServiceContextRuntime>()
                    .cloned(),
            ),
            schemas: context
                .extensions
                .get::<SharedIndexSchemaRegistry>()
                .cloned(),
            sources: context
                .extensions
                .get::<SharedIndexSourceRegistry>()
                .cloned(),
            events: context
                .extensions
                .get::<SharedIndexMutationEventRegistry>()
                .cloned(),
        }
    }
}

#[async_trait]
impl EventHandler for InventoryStockEventHandler {
    fn name(&self) -> &'static str {
        "inventory_stock_index"
    }
    fn handles(&self, _event: &DomainEvent) -> bool {
        false
    }
    async fn handle(&self, _envelope: &EventEnvelope) -> HandlerResult {
        Err(refusal("inventory.index_sealed_delivery_required"))
    }
    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        matches!(payload, ContractEventPayload::InventorySource(_))
    }

    async fn handle_contract(&self, envelope: &ContractEventEnvelope) -> HandlerResult {
        envelope
            .validate_registered_schema()
            .map_err(|_| refusal("inventory.index_source_contract_invalid"))?;
        let payload = envelope
            .payload()
            .map_err(|_| refusal("inventory.index_source_contract_invalid"))?;
        let ContractEventPayload::InventorySource(fact) = payload else {
            return Err(refusal("inventory.index_source_contract_invalid"));
        };
        let schemas = self
            .schemas
            .as_ref()
            .ok_or_else(|| refusal("inventory.index_schema_capability_unavailable"))?;
        let sources = self
            .sources
            .as_ref()
            .ok_or_else(|| refusal("inventory.index_source_capability_unavailable"))?;
        let events = self
            .events
            .as_ref()
            .ok_or_else(|| refusal("inventory.index_event_capability_unavailable"))?;
        let (baseline_id, changed) = match *fact {
            InventorySourceEvent::Changed {
                baseline_id,
                variant_id,
                source_version,
            } => (
                baseline_id,
                Some((variant_id, source_version, envelope.id())),
            ),
            InventorySourceEvent::BaselineActivated { baseline_id } => {
                if envelope.id() != baseline_id {
                    return Err(refusal("inventory.index_activation_identity_invalid"));
                }
                (baseline_id, None)
            }
        };
        // No envelope actor, creator, receipt or saved job claim participates in this authority.
        let owner_context = self
            .source
            .verify_fact(
                envelope.tenant_id(),
                envelope.correlation_id(),
                baseline_id,
                changed,
            )
            .await
            .map_err(|error| {
                rustok_core::Error::External(format!(
                    "inventory.index_current_owner_read_refused: {}",
                    error.code()
                ))
            })?;
        let schema = stock_schema().map_err(|_| refusal("inventory.index_schema_invalid"))?;
        PostgresSchemaRegistrationStore::new(self.db.clone())
            .register(envelope.tenant_id(), &schema)
            .await
            .map_err(|_| refusal("inventory.index_schema_persistence_unavailable"))?;
        match *fact {
            InventorySourceEvent::Changed {
                variant_id,
                source_version,
                ..
            } => {
                let delivery = IndexSourceRefreshEventDelivery::new(
                    fact.event_type(),
                    envelope.id(),
                    EntityKey {
                        tenant_id: envelope.tenant_id(),
                        schema: schema_ref()
                            .map_err(|_| refusal("inventory.index_schema_invalid"))?,
                        entity_id: variant_id,
                        locale: None,
                    },
                    source_version,
                    (),
                )
                .map_err(|_| refusal("inventory.index_source_contract_invalid"))?;
                let registry = schemas.shared();
                persist_index_source_refresh(
                    &PostgresMutationStore::new(self.db.clone()),
                    registry.as_ref(),
                    sources,
                    events,
                    &delivery,
                )
                .await
                .map_err(|_| refusal("inventory.index_changed_persistence_unavailable"))?;
                if let Some(scope) = self
                    .channel_scopes
                    .as_ref()
                    .and_then(|scopes| scopes.0.get(&envelope.tenant_id()))
                {
                    let channels: Vec<_> = scope
                        .channels
                        .iter()
                        .map(|(id, slug)| (*id, slug.as_str()))
                        .collect();
                    refresh_channels(
                        &self.db,
                        &owner_context,
                        baseline_id,
                        &[variant_id],
                        scope.index_storage_id,
                        &channels,
                        true,
                    )
                    .await
                    .map_err(|error| match error {
                        ChannelStockRefreshError::ChannelNotCurrent => {
                            refusal("inventory.index_channel_scope_not_current")
                        }
                        ChannelStockRefreshError::Deadline => {
                            refusal("inventory.index_channel_refresh_timeout")
                        }
                        _ => refusal("inventory.index_channel_refresh_unavailable"),
                    })?;
                }
                // Global persistence can complete first; a scoped failure
                // withholds ACK and redelivery is idempotent in both stores.
                // The canonical module-delivery gate treats the handler's returned success as ACK.
                // There is no dummy acknowledger; the awaited generic store has already committed.
                Ok(())
            }
            InventorySourceEvent::BaselineActivated { .. } => {
                let request = IndexReplayJobEnqueueRequest::new(
                    envelope.tenant_id(),
                    baseline_id,
                    schema.reference,
                    INVENTORY_STOCK_INDEX_SOURCE,
                )
                .map_err(|_| refusal("inventory.index_replay_request_invalid"))?;
                PostgresIndexReplayJobStore::new(self.db.clone())
                    .enqueue(&request)
                    .await
                    .map_err(|_| refusal("inventory.index_replay_request_unavailable"))?;
                // Initial replay is now durable under the original activation UUID, not complete.
                Ok(())
            }
        }
    }
}

fn refusal(code: &'static str) -> rustok_core::Error {
    rustok_core::Error::External(code.into())
}

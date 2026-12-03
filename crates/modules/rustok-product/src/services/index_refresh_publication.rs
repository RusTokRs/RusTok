use rustok_core::events::{ContractEventWriteOnceError, TransactionalEventBus};
use rustok_events::{ContractEventEnvelope, DomainEvent, EventContract, EventEnvelope};
use rustok_outbox_storage::SysEvents;
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, Statement};
use thiserror::Error;
use uuid::Uuid;

use super::{ProductIndexLocaleRefreshRecord, ProductIndexVariantRefreshRecord};

/// Exact Product-owned target facts that a typed Index refresh event must expose.
///
/// Envelope identity and causation are deliberately absent: they come from the
/// immutable owner ledger and are never reconstructed from event payload data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProductIndexRefreshContractTarget {
    Locale {
        product_id: Uuid,
        locale: String,
        source_version: u64,
    },
    Variant {
        product_id: Uuid,
        variant_id: Uuid,
        source_version: u64,
    },
}

/// Product-specific sealed-contract projection used by the canonical writer.
///
/// `EventContract` itself is sealed by `rustok-events`. Because this trait is
/// owned by `rustok-product`, only this crate can implement it for a future
/// Product refresh event family. Other modules therefore cannot route an
/// unrelated typed event through Product ledger identities.
pub trait ProductIndexRefreshContract: EventContract {
    fn product_index_refresh_target(&self) -> ProductIndexRefreshContractTarget;
}

#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum ProductIndexRefreshPublicationError {
    #[error("Product Index refresh event does not match the immutable owner ledger row")]
    ContractMismatch,
    #[error("Product Index refresh ledger causation does not match a Product root envelope")]
    CausationMismatch,
    #[error("Product Index refresh envelope identity is already bound to different facts")]
    Conflict,
    #[error("Product Index refresh canonical publication is unavailable")]
    Unavailable,
}

/// Canonical write-once handoff from Product refresh ledgers to Events.
#[derive(Clone)]
pub struct ProductIndexRefreshCanonicalWriter {
    events: TransactionalEventBus,
    legacy_outbox_causes: bool,
}

impl ProductIndexRefreshCanonicalWriter {
    pub fn new(events: TransactionalEventBus) -> Self {
        Self {
            events,
            legacy_outbox_causes: false,
        }
    }

    pub(super) fn for_outbox_drain(events: TransactionalEventBus) -> Self {
        Self {
            events,
            legacy_outbox_causes: true,
        }
    }

    #[tracing::instrument(skip(self, transaction, event))]
    pub async fn publish_locale_once_in_transaction<E>(
        &self,
        transaction: &DatabaseTransaction,
        record: &ProductIndexLocaleRefreshRecord,
        event: E,
    ) -> Result<Uuid, ProductIndexRefreshPublicationError>
    where
        E: ProductIndexRefreshContract,
    {
        let expected = ProductIndexRefreshContractTarget::Locale {
            product_id: record.product_id(),
            locale: record.locale().to_owned(),
            source_version: record.source_version(),
        };
        if event.product_index_refresh_target() != expected {
            return Err(ProductIndexRefreshPublicationError::ContractMismatch);
        }

        self.publish_once(
            transaction,
            record.refresh_id(),
            record.root_event_id(),
            record.tenant_id(),
            record.product_id(),
            None,
            event,
        )
        .await
    }

    #[tracing::instrument(skip(self, transaction, event))]
    pub async fn publish_variant_once_in_transaction<E>(
        &self,
        transaction: &DatabaseTransaction,
        record: &ProductIndexVariantRefreshRecord,
        event: E,
    ) -> Result<Uuid, ProductIndexRefreshPublicationError>
    where
        E: ProductIndexRefreshContract,
    {
        let expected = ProductIndexRefreshContractTarget::Variant {
            product_id: record.product_id(),
            variant_id: record.variant_id(),
            source_version: record.source_version(),
        };
        if event.product_index_refresh_target() != expected {
            return Err(ProductIndexRefreshPublicationError::ContractMismatch);
        }

        self.publish_once(
            transaction,
            record.refresh_id(),
            record.root_event_id(),
            record.tenant_id(),
            record.product_id(),
            Some(record.variant_id()),
            event,
        )
        .await
    }

    async fn publish_once<E>(
        &self,
        transaction: &DatabaseTransaction,
        refresh_id: Uuid,
        root_event_id: Uuid,
        tenant_id: Uuid,
        product_id: Uuid,
        variant_id: Option<Uuid>,
        event: E,
    ) -> Result<Uuid, ProductIndexRefreshPublicationError>
    where
        E: ProductIndexRefreshContract,
    {
        let actor_id = match load_refresh_cause_actor(
            transaction,
            root_event_id,
            tenant_id,
            product_id,
            variant_id,
        )
        .await?
        {
            Some(actor_id) => actor_id,
            None if self.legacy_outbox_causes => {
                load_legacy_product_root_actor(
                    transaction,
                    root_event_id,
                    tenant_id,
                    product_id,
                    variant_id,
                )
                .await?
            }
            None => return Err(ProductIndexRefreshPublicationError::CausationMismatch),
        };
        let envelope = ContractEventEnvelope::new_with_envelope_id_and_causation(
            refresh_id,
            tenant_id,
            actor_id,
            root_event_id,
            event,
        )
        .map_err(|_| ProductIndexRefreshPublicationError::Unavailable)?;
        self.events
            .publish_contract_once_in_tx(transaction, envelope)
            .await
            .map_err(map_write_once_error)
    }
}

/// A present cause with a null actor records a system event.
async fn load_refresh_cause_actor(
    transaction: &DatabaseTransaction,
    root_event_id: Uuid,
    tenant_id: Uuid,
    product_id: Uuid,
    variant_id: Option<Uuid>,
) -> Result<Option<Option<Uuid>>, ProductIndexRefreshPublicationError> {
    use ProductIndexRefreshPublicationError::{CausationMismatch, Unavailable};
    let Some(row) = transaction
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT tenant_id, product_id, variant_id, actor_id
             FROM product_index_refresh_causes WHERE root_event_id = $1",
            [root_event_id.into()],
        ))
        .await
        .map_err(|_| Unavailable)?
    else {
        return Ok(None);
    };
    let cause_tenant: Uuid = row.try_get("", "tenant_id").map_err(|_| Unavailable)?;
    let cause_product: Uuid = row.try_get("", "product_id").map_err(|_| Unavailable)?;
    let cause_variant: Option<Uuid> = row.try_get("", "variant_id").map_err(|_| Unavailable)?;
    if cause_tenant != tenant_id
        || cause_product != product_id
        || cause_variant.is_some_and(|cause| variant_id != Some(cause))
    {
        return Err(CausationMismatch);
    }
    row.try_get("", "actor_id")
        .map(Some)
        .map_err(|_| Unavailable)
}

async fn load_legacy_product_root_actor(
    transaction: &DatabaseTransaction,
    root_event_id: Uuid,
    tenant_id: Uuid,
    product_id: Uuid,
    variant_id: Option<Uuid>,
) -> Result<Option<Uuid>, ProductIndexRefreshPublicationError> {
    let stored = SysEvents::find_by_id(root_event_id)
        .one(transaction)
        .await
        .map_err(|_| ProductIndexRefreshPublicationError::Unavailable)?
        .ok_or(ProductIndexRefreshPublicationError::CausationMismatch)?;
    if !stored.matches_envelope_identity(root_event_id, tenant_id) {
        return Err(ProductIndexRefreshPublicationError::CausationMismatch);
    }
    let envelope: EventEnvelope = serde_json::from_value(stored.payload)
        .map_err(|_| ProductIndexRefreshPublicationError::CausationMismatch)?;
    envelope
        .validate_registered_schema()
        .map_err(|_| ProductIndexRefreshPublicationError::CausationMismatch)?;

    let envelope_schema_version = i16::try_from(envelope.schema_version)
        .map_err(|_| ProductIndexRefreshPublicationError::CausationMismatch)?;
    if envelope.id != stored.id
        || envelope.id != root_event_id
        || envelope.event_type != stored.event_type
        || envelope_schema_version != stored.schema_version
        || envelope.tenant_id != tenant_id
    {
        return Err(ProductIndexRefreshPublicationError::CausationMismatch);
    }

    let root_product_id = match &envelope.event {
        DomainEvent::ProductCreated { product_id }
        | DomainEvent::ProductUpdated { product_id }
        | DomainEvent::ProductPublished { product_id }
        | DomainEvent::ProductUnpublished { product_id }
        | DomainEvent::ProductArchived { product_id }
        | DomainEvent::ProductDeleted { product_id }
        | DomainEvent::VariantCreated { product_id, .. }
        | DomainEvent::VariantUpdated { product_id, .. }
        | DomainEvent::VariantDeleted { product_id, .. } => *product_id,
        DomainEvent::ProductAttributeValuesChanged { product_id } if variant_id.is_none() => {
            *product_id
        }
        // Pricing is a valid cause only for the exact SKU whose catalog
        // predecessor advanced, never for a locale or sibling SKU.
        DomainEvent::PriceUpdated {
            product_id,
            variant_id: priced_variant,
            ..
        } if variant_id == Some(*priced_variant) => *product_id,
        _ => return Err(ProductIndexRefreshPublicationError::CausationMismatch),
    };
    if root_product_id != product_id {
        return Err(ProductIndexRefreshPublicationError::CausationMismatch);
    }

    Ok(envelope.actor_id)
}

const fn map_write_once_error(
    error: ContractEventWriteOnceError,
) -> ProductIndexRefreshPublicationError {
    match error {
        ContractEventWriteOnceError::Conflict => ProductIndexRefreshPublicationError::Conflict,
        ContractEventWriteOnceError::Unavailable => {
            ProductIndexRefreshPublicationError::Unavailable
        }
    }
}

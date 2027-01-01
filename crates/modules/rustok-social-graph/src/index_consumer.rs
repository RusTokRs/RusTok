use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rustok_events::{ContractEventEnvelope, ContractEventPayload, EventContractEnvelopeError};
use rustok_events_embedded::{ContractDecodeFailure, ContractEventDelivery, ContractPoison};
use rustok_iggy_connector_ports::{
    SharedConsumerPoisonClaimGuard, SharedConsumerPoisonSourceFencePort,
    SharedNeutralGroupReceiptPort,
};
use rustok_index_ports::{
    IndexMutationProjectionFactory, IndexMutationProjectionPort, IndexProjectionFactoryError,
    MutationApplyOutcome, MutationDelivery, MutationStorageError, SchemaRegistrationError,
    SchemaRegistryError,
};
use rustok_outbox_storage::OutboxConsumer;
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};
use thiserror::Error;
use uuid::Uuid;

use crate::index::{
    SocialGraphIndexError, social_graph_relation_index_mutation, social_graph_relation_index_schema,
};
use crate::index_dlq_message_id::social_graph_index_dlq_broker_message_id;
use crate::index_dlq_receipt::{
    PhysicalOwnerDlqReceipt, SocialGraphIndexDlqIdentity, SocialGraphIndexDlqPublishClaim,
    SocialGraphIndexDlqReceipt, SocialGraphIndexDlqReceiptError, SocialGraphIndexDlqReceiptState,
    SocialGraphIndexDlqReceiptStore,
};

/// The existing shared domain topic currently carries sealed Social Graph relation facts.
pub const SOCIAL_GRAPH_INDEX_TOPIC: &str = "domain";
/// Original physical broker group, retained for the first source namespace.
pub const SOCIAL_GRAPH_INDEX_CONSUMER_GROUP: &str = "rustok-social-graph-index";
/// Stable logical Outbox retention obligation, independent of broker namespace.
pub const SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY: &str = "rustok-social-graph-index";
/// Canonical source event type whose retention is protected by this consumer.
pub const SOCIAL_GRAPH_INDEX_EVENT_TYPE: &str = "social_graph.relation.state_changed";
/// Stable Index inbox source identity for relation-event deliveries.
pub const SOCIAL_GRAPH_INDEX_SOURCE: &str = "social_graph.relation.state_changed.v1";
/// Stable bounded outcome code used when a durable DLQ receipt is recovered on redelivery.
pub const SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE: &str =
    "social_graph.index.dlq_receipt_recovered";
/// The lease bounds publisher observation; expiry requires reconciliation, never replay.
pub const SOCIAL_GRAPH_INDEX_DLQ_PUBLISH_LEASE: Duration = Duration::from_secs(30);
const OUTBOX_BACKFILL_PAGE_SIZE: usize = 500;

/// Proof that this process observed a successful physical DLQ send.
///
/// Only `publish_consumed_to_dlq` can construct the token. It is intentionally
/// in-memory: after a process restart, an unresolved publishing receipt requires
/// operator reconciliation instead of replay.
#[must_use = "a confirmed DLQ publication must be durably settled before source acknowledgement"]
#[derive(Debug, Clone)]
pub struct SocialGraphIndexDlqPublicationConfirmation {
    identity: SocialGraphIndexDlqIdentity,
    consumed: ContractEventDelivery,
    publisher_id: Uuid,
}

#[derive(Debug, Error)]
pub enum SocialGraphIndexConsumerError {
    #[error("Social Graph Index transport operation failed: {0}")]
    Transport(String),
    #[error("Social Graph Index DLQ publication is owned by another live publisher")]
    DlqPublishInProgress,
    #[error(
        "Reserved Social Graph Index DLQ receipt requires a compatible envelope decoder before publication"
    )]
    DlqRecoveryRequiresCompatibleDecoder,
    #[error(
        "Social Graph Index DLQ publication outcome is ambiguous and requires operator reconciliation"
    )]
    DlqPublishReconciliationRequired,
    #[error(
        "Social Graph Index DLQ publication was confirmed but durable receipt settlement failed"
    )]
    DlqPublicationConfirmed {
        #[source]
        error: SocialGraphIndexDlqReceiptError,
        confirmation: SocialGraphIndexDlqPublicationConfirmation,
    },
    #[error(transparent)]
    DlqReceipt(#[from] SocialGraphIndexDlqReceiptError),
    #[error(transparent)]
    Envelope(#[from] EventContractEnvelopeError),
    #[error(transparent)]
    Projection(#[from] SocialGraphIndexError),
    #[error(transparent)]
    Registry(#[from] SchemaRegistryError),
    #[error(transparent)]
    SchemaPersistence(#[from] SchemaRegistrationError),
    #[error(transparent)]
    Storage(#[from] MutationStorageError),
    #[error("Social Graph Index requires a terminal owner receipt before acknowledging delivery")]
    MissingTerminalReceipt,
    #[error("Social Graph Index Outbox retention operation failed")]
    Outbox(String),
}

impl SocialGraphIndexConsumerError {
    /// Stable bounded code suitable for retry/DLQ telemetry without storage details.
    pub const fn stable_code(&self) -> &'static str {
        match self {
            Self::Transport(_) => "social_graph.index.transport_unavailable",
            Self::DlqPublishInProgress => "social_graph.index.dlq_publish_in_progress",
            Self::DlqRecoveryRequiresCompatibleDecoder => {
                "social_graph.index.dlq_recovery_decoder_required"
            }
            Self::DlqPublishReconciliationRequired => {
                "social_graph.index.dlq_reconciliation_required"
            }
            Self::DlqPublicationConfirmed { error, .. } | Self::DlqReceipt(error) => {
                error.stable_code()
            }
            Self::Envelope(_) => "social_graph.index.envelope_invalid",
            Self::Projection(_) => "social_graph.index.projection_invalid",
            Self::Registry(_) => "social_graph.index.registry_invalid",
            Self::SchemaPersistence(_) => "social_graph.index.schema_persistence_failed",
            Self::Storage(_) => "social_graph.index.mutation_persistence_failed",
            Self::MissingTerminalReceipt => "social_graph.index.terminal_receipt_missing",
            Self::Outbox(_) => "social_graph.index.outbox_retention_ack_failed",
        }
    }

    /// Only transient transport/storage ownership failures are retried in-process.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_)
            | Self::DlqPublishInProgress
            | Self::MissingTerminalReceipt
            | Self::Outbox(_) => true,
            Self::DlqPublicationConfirmed { error, .. } | Self::DlqReceipt(error) => {
                error.is_retryable()
            }
            Self::DlqPublishReconciliationRequired
            | Self::DlqRecoveryRequiresCompatibleDecoder
            | Self::Envelope(_)
            | Self::Projection(_)
            | Self::Registry(_) => false,
            Self::SchemaPersistence(error) => {
                matches!(error, SchemaRegistrationError::Storage(_))
            }
            Self::Storage(error) => matches!(
                error,
                MutationStorageError::DeliveryInProgress { .. }
                    | MutationStorageError::Storage(_)
                    | MutationStorageError::ConcurrentMutationConflict
                    | MutationStorageError::InboxCompletionLost
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocialGraphIndexProcessOutcome {
    Projected(MutationApplyOutcome),
    IgnoredUnrelated { event_type: String },
    DeadLettered { error_code: &'static str },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocialGraphIndexDlqPublishOutcome {
    Published,
    PreviouslyPublished,
}

/// Converts a validated sealed envelope into one durable Index inbox delivery.
pub fn social_graph_index_delivery_from_envelope(
    envelope: &ContractEventEnvelope,
) -> Result<Option<MutationDelivery>, SocialGraphIndexConsumerError> {
    let payload = envelope.payload()?;
    let ContractEventPayload::SocialGraphRelation(event) = payload else {
        return Ok(None);
    };
    let mutation =
        social_graph_relation_index_mutation(envelope.tenant_id(), envelope.id(), event.clone())?;
    Ok(Some(MutationDelivery::from_event(
        SOCIAL_GRAPH_INDEX_SOURCE,
        mutation,
    )?))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SourceRetention {
    Iggy,
    Outbox,
}

/// Selected Index provider; the host owns its runtime composition.
pub type SocialGraphIndexProjectionFactory =
    IndexMutationProjectionFactory<DatabaseConnection, DatabaseTransaction>;

/// Durable projector used by live and replay-oriented consumers.
pub struct SocialGraphIndexProjector {
    db: DatabaseConnection,
    projection: Arc<dyn IndexMutationProjectionPort<DatabaseTransaction>>,
    source_retention: SourceRetention,
}

impl SocialGraphIndexProjector {
    pub fn new(
        db: DatabaseConnection,
        factory: SocialGraphIndexProjectionFactory,
    ) -> Result<Self, SocialGraphIndexConsumerError> {
        Self::with_source_retention(db, SourceRetention::Outbox, factory)
    }

    fn with_source_retention(
        db: DatabaseConnection,
        source_retention: SourceRetention,
        factory: SocialGraphIndexProjectionFactory,
    ) -> Result<Self, SocialGraphIndexConsumerError> {
        let projection = (factory.0)(
            db.clone(),
            social_graph_relation_index_schema()?,
            SOCIAL_GRAPH_INDEX_SOURCE.to_owned(),
        )
        .map_err(|error| match error {
            IndexProjectionFactoryError::Registry(error) => {
                SocialGraphIndexConsumerError::Registry(error)
            }
            IndexProjectionFactoryError::Storage(error) => {
                SocialGraphIndexConsumerError::Storage(error)
            }
        })?;
        Ok(Self {
            db,
            projection,
            source_retention,
        })
    }

    /// Backfill Outbox receipts from already-terminal Index inbox rows before
    /// the broker group opens and before the host starts Outbox retention.
    async fn backfill_outbox_acknowledgements(
        &self,
        outbox: &OutboxConsumer,
    ) -> Result<u64, SocialGraphIndexConsumerError> {
        let mut cursor: Option<(Uuid, String)> = None;
        let mut inserted = 0_u64;
        loop {
            let page = self
                .projection
                .terminal_delivery_identities_after(cursor.clone(), OUTBOX_BACKFILL_PAGE_SIZE)
                .await?;
            if page.is_empty() {
                break;
            }
            for (tenant_id, delivery_id) in &page {
                let event_id = Uuid::parse_str(delivery_id).map_err(|error| {
                    SocialGraphIndexConsumerError::Outbox(format!(
                        "terminal Index inbox delivery ID is not a UUID: {error}"
                    ))
                })?;
                if outbox
                    .backfill_contract_acknowledgement(
                        SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                        event_id,
                        *tenant_id,
                        SOCIAL_GRAPH_INDEX_EVENT_TYPE,
                    )
                    .await
                    .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?
                {
                    inserted = inserted.saturating_add(1);
                }
            }
            cursor = page.last().cloned();
            if page.len() < OUTBOX_BACKFILL_PAGE_SIZE {
                break;
            }
        }
        Ok(inserted)
    }

    pub async fn apply_envelope(
        &self,
        envelope: &ContractEventEnvelope,
    ) -> Result<SocialGraphIndexProcessOutcome, SocialGraphIndexConsumerError> {
        let Some(delivery) = social_graph_index_delivery_from_envelope(envelope)? else {
            return Ok(SocialGraphIndexProcessOutcome::IgnoredUnrelated {
                event_type: envelope.event_type().to_string(),
            });
        };
        self.projection
            .register_tenant_schema(envelope.tenant_id())
            .await?;
        if self.source_retention == SourceRetention::Iggy {
            let outcome = self.projection.apply(&delivery).await?;
            return Ok(SocialGraphIndexProcessOutcome::Projected(outcome));
        }
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
        let outcome = match self.projection.apply_on(&transaction, &delivery).await {
            Ok(outcome) => outcome,
            Err(error) => {
                transaction.rollback().await.map_err(|rollback_error| {
                    SocialGraphIndexConsumerError::Outbox(rollback_error.to_string())
                })?;
                return Err(error.into());
            }
        };
        if let Err(error) =
            Self::acknowledge_outbox_envelope_in_transaction(&transaction, envelope).await
        {
            let terminal_duplicate = matches!(&outcome, MutationApplyOutcome::Duplicate { .. })
                && matches!(&error, sea_orm::DbErr::RecordNotFound(_));
            transaction.rollback().await.map_err(|rollback_error| {
                SocialGraphIndexConsumerError::Outbox(rollback_error.to_string())
            })?;
            if terminal_duplicate {
                // A duplicate outcome proves the exact owner inbox receipt was
                // already durable before this delivery. Backfill its terminal ACK
                // after releasing the failed source-row transaction.
                self.acknowledge_outbox_event(envelope).await?;
                return Ok(SocialGraphIndexProcessOutcome::Projected(outcome));
            }
            return Err(SocialGraphIndexConsumerError::Outbox(error.to_string()));
        }
        transaction
            .commit()
            .await
            .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
        Ok(SocialGraphIndexProcessOutcome::Projected(outcome))
    }

    async fn acknowledge_outbox_envelope_in_transaction(
        transaction: &DatabaseTransaction,
        envelope: &ContractEventEnvelope,
    ) -> std::result::Result<(), sea_orm::DbErr> {
        if envelope.event_type() != SOCIAL_GRAPH_INDEX_EVENT_TYPE {
            return Ok(());
        }
        OutboxConsumer::acknowledge_contract_envelope_in_transaction(
            transaction,
            SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
            envelope,
        )
        .await
    }

    /// Checks the exact durable Index inbox receipt before broker acknowledgement.
    async fn has_terminal_receipt(
        &self,
        envelope: &ContractEventEnvelope,
    ) -> Result<bool, SocialGraphIndexConsumerError> {
        let Some(delivery) = social_graph_index_delivery_from_envelope(envelope)? else {
            return Ok(false);
        };
        self.projection
            .has_terminal_delivery(&delivery)
            .await
            .map_err(Into::into)
    }

    /// Backfills the Outbox receipt only after a durable terminal owner receipt exists.
    async fn acknowledge_outbox_event(
        &self,
        envelope: &ContractEventEnvelope,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        if envelope.event_type() != SOCIAL_GRAPH_INDEX_EVENT_TYPE {
            return Ok(());
        }
        OutboxConsumer::new(self.db.clone())
            .backfill_contract_envelope_acknowledgement(
                SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                envelope,
            )
            .await
            .map(|_| ())
            .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))
    }

    /// Backfills a schema-validation poison ACK after the neutral poison receipt is durable.
    async fn acknowledge_outbox_payload(
        &self,
        event_id: Uuid,
        tenant_id: Uuid,
        event_type: &str,
        payload: &serde_json::Value,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        if event_type != SOCIAL_GRAPH_INDEX_EVENT_TYPE {
            return Ok(());
        }
        OutboxConsumer::new(self.db.clone())
            .backfill_payload_acknowledgement(
                SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                event_id,
                tenant_id,
                event_type,
                payload,
            )
            .await
            .map(|_| ())
            .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))
    }
}

/// Result-first durable consumer for `social_graph.relation.state_changed`.
///
/// The consumer owns one persistent broker cursor, one transport-neutral projector,
/// and one owner-side DLQ receipt store. A durable DLQ receipt is checked before
/// projection so a redelivery cannot cross from an already chosen DLQ terminal result
/// back into Index mutation work.
async fn backfill_terminal_dlq_outbox_acknowledgements(
    receipts: &SocialGraphIndexDlqReceiptStore,
    outbox: &OutboxConsumer,
    physical_group: &str,
) -> Result<u64, SocialGraphIndexConsumerError> {
    let mut cursor: Option<(Uuid, Uuid)> = None;
    let mut inserted = 0_u64;
    loop {
        let page = receipts
            .terminal_identities_after(physical_group, cursor, OUTBOX_BACKFILL_PAGE_SIZE)
            .await?;
        if page.is_empty() {
            break;
        }
        for (tenant_id, event_id) in &page {
            if outbox
                .backfill_contract_acknowledgement(
                    SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                    *event_id,
                    *tenant_id,
                    SOCIAL_GRAPH_INDEX_EVENT_TYPE,
                )
                .await
                .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?
            {
                inserted = inserted.saturating_add(1);
            }
        }
        cursor = page.last().copied();
        if page.len() < OUTBOX_BACKFILL_PAGE_SIZE {
            break;
        }
    }
    Ok(inserted)
}

/// Opaque owner decision bound to the exact undecodable source delivery.
/// Only a terminal receipt can authorize the recovery ACK.
pub struct SocialGraphIndexRawOwnerRecovery(PhysicalOwnerDlqReceipt);

pub struct SocialGraphIndexConsumer {
    physical_group: String,
    projector: SocialGraphIndexProjector,
    dlq_receipts: SocialGraphIndexDlqReceiptStore,
    dlq_publisher_id: Uuid,
}

/// Owner-specific retention preparation is completed before the host opens
/// the broker cursor. This keeps source registration/backfill ahead of intake.
pub struct SocialGraphIndexConsumerPreparation {
    physical_group: String,
    projector: SocialGraphIndexProjector,
    dlq_receipts: SocialGraphIndexDlqReceiptStore,
    dlq_publisher_id: Uuid,
}

impl SocialGraphIndexConsumerPreparation {
    pub fn into_consumer(self) -> SocialGraphIndexConsumer {
        SocialGraphIndexConsumer {
            physical_group: self.physical_group,
            projector: self.projector,
            dlq_receipts: self.dlq_receipts,
            dlq_publisher_id: self.dlq_publisher_id,
        }
    }
}

impl SocialGraphIndexConsumer {
    /// Admit the shared physical receipt namespace before retention preparation
    /// or opening the Events cursor. The host supplies its verified route.
    pub async fn bind_physical_source_route(
        db: DatabaseConnection,
        route: &str,
        neutral_group: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> Result<i64, SocialGraphIndexConsumerError> {
        Ok(SocialGraphIndexDlqReceiptStore::new(db, neutral_group)
            .bind_physical_route(SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, route)
            .await?)
    }

    pub async fn check_physical_source_admission(
        &self,
        route: &str,
        generation: i64,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        self.dlq_receipts
            .check_physical_route_admission(&self.physical_group, route, generation)
            .await?;
        Ok(())
    }

    /// Prepare the legacy Outbox-to-Iggy route before the host opens its cursor.
    pub async fn prepare(
        db: DatabaseConnection,
        factory: SocialGraphIndexProjectionFactory,
        source_fence: SharedConsumerPoisonSourceFencePort<DatabaseTransaction>,
        neutral_group: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> Result<SocialGraphIndexConsumerPreparation, SocialGraphIndexConsumerError> {
        Self::prepare_with_source_retention(
            db,
            SourceRetention::Outbox,
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
            factory,
            source_fence,
            neutral_group,
        )
        .await
    }

    /// Resolve and admit the selected standalone physical namespace before
    /// preparing the processor. Carry the exact group and admission epoch
    /// together; do not resolve the group again during cursor startup.
    pub async fn prepare_admitted_standalone(
        db: DatabaseConnection,
        route: &str,
        factory: SocialGraphIndexProjectionFactory,
        source_fence: SharedConsumerPoisonSourceFencePort<DatabaseTransaction>,
        neutral_group: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> Result<(SocialGraphIndexConsumerPreparation, i64), SocialGraphIndexConsumerError> {
        let (group, generation) =
            SocialGraphIndexDlqReceiptStore::new(db.clone(), neutral_group.clone())
                .bind_selected_physical_route(route)
                .await?;
        let preparation = Self::prepare_with_source_retention(
            db,
            SourceRetention::Iggy,
            &group,
            factory,
            source_fence,
            neutral_group,
        )
        .await?;
        Ok((preparation, generation))
    }

    /// Prepare the original standalone group without route admission.
    /// Production startup uses prepare_admitted_standalone instead.
    pub async fn prepare_standalone(
        db: DatabaseConnection,
        factory: SocialGraphIndexProjectionFactory,
        source_fence: SharedConsumerPoisonSourceFencePort<DatabaseTransaction>,
        neutral_group: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> Result<SocialGraphIndexConsumerPreparation, SocialGraphIndexConsumerError> {
        Self::prepare_with_source_retention(
            db,
            SourceRetention::Iggy,
            SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
            factory,
            source_fence,
            neutral_group,
        )
        .await
    }

    async fn prepare_with_source_retention(
        db: DatabaseConnection,
        source_retention: SourceRetention,
        physical_group: &str,
        factory: SocialGraphIndexProjectionFactory,
        source_fence: SharedConsumerPoisonSourceFencePort<DatabaseTransaction>,
        neutral_group: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> Result<SocialGraphIndexConsumerPreparation, SocialGraphIndexConsumerError> {
        let projector = SocialGraphIndexProjector::with_source_retention(
            db.clone(),
            source_retention,
            factory,
        )?;
        let dlq_receipts = SocialGraphIndexDlqReceiptStore::new(db.clone(), neutral_group)
            .with_source_fence(source_fence);
        if source_retention == SourceRetention::Outbox {
            let event_types = [SOCIAL_GRAPH_INDEX_EVENT_TYPE.to_string()];
            let outbox = OutboxConsumer::new(db);
            outbox
                .register_required_event_types(SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY, &event_types)
                .await
                .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
            let index_backfilled = projector.backfill_outbox_acknowledgements(&outbox).await?;
            let dlq_backfilled = backfill_terminal_dlq_outbox_acknowledgements(
                &dlq_receipts,
                &outbox,
                physical_group,
            )
            .await?;
            tracing::info!(
                index_receipts_backfilled = index_backfilled,
                dlq_receipts_backfilled = dlq_backfilled,
                "Social Graph Index terminal Outbox receipts backfilled before retention startup"
            );
        }

        Ok(SocialGraphIndexConsumerPreparation {
            physical_group: physical_group.to_owned(),
            projector,
            dlq_receipts,
            dlq_publisher_id: Uuid::new_v4(),
        })
    }

    /// Select this owner's read guard; the host composes the connector store.
    /// The physical choice check and reservation commit share one transaction.
    pub fn neutral_poison_claim_guard(
        &self,
    ) -> SharedConsumerPoisonClaimGuard<DatabaseTransaction> {
        Arc::new(self.dlq_receipts.clone())
    }

    /// The host must open the Events cursor with this exact physical group.
    pub fn physical_group(&self) -> &str {
        &self.physical_group
    }

    pub fn projector(&self) -> &SocialGraphIndexProjector {
        &self.projector
    }

    /// Persists or recognizes the terminal owner result without acknowledging.
    ///
    /// Any existing DLQ receipt wins before projection. `published` and `acknowledged`
    /// are terminal; `reserved` and `publishing` remain retryable DLQ work and must not
    /// re-enter Index mutation processing.
    pub async fn project_consumed(
        &self,
        consumed: &ContractEventDelivery,
    ) -> Result<SocialGraphIndexProcessOutcome, SocialGraphIndexConsumerError> {
        if let Some(receipt) = self.consumed_dlq_receipt(consumed).await? {
            return match receipt.state {
                SocialGraphIndexDlqReceiptState::Published
                | SocialGraphIndexDlqReceiptState::Acknowledged => {
                    Ok(SocialGraphIndexProcessOutcome::DeadLettered {
                        error_code: SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE,
                    })
                }
                SocialGraphIndexDlqReceiptState::Reserved
                | SocialGraphIndexDlqReceiptState::Publishing => {
                    Err(SocialGraphIndexConsumerError::DlqPublishInProgress)
                }
            };
        }
        let envelope = consumed.envelope();
        let Some(delivery) = social_graph_index_delivery_from_envelope(envelope)? else {
            return Ok(SocialGraphIndexProcessOutcome::IgnoredUnrelated {
                event_type: envelope.event_type().to_string(),
            });
        };
        let identity = self.dlq_identity(consumed)?;
        // Schema registration is not an Index delivery result and takes place
        // before the physical admission transaction.
        self.projector
            .projection
            .register_tenant_schema(envelope.tenant_id())
            .await?;
        let transaction = self
            .projector
            .db
            .begin()
            .await
            .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
        let result = async {
            if let Some(receipt) = self
                .dlq_receipts
                .admit_projection(&transaction, &identity)
                .await?
            {
                return match receipt.state {
                    SocialGraphIndexDlqReceiptState::Published
                    | SocialGraphIndexDlqReceiptState::Acknowledged => {
                        Ok(SocialGraphIndexProcessOutcome::DeadLettered {
                            error_code: SOCIAL_GRAPH_INDEX_DLQ_RECEIPT_RECOVERED_CODE,
                        })
                    }
                    SocialGraphIndexDlqReceiptState::Reserved
                    | SocialGraphIndexDlqReceiptState::Publishing => {
                        Err(SocialGraphIndexConsumerError::DlqPublishInProgress)
                    }
                };
            }

            // The physical completion cannot authorize a different decoded
            // mutation after a schema upgrade. Index owns the exact hash check.
            if SocialGraphIndexDlqReceiptStore::projection_completed_on(&transaction, &identity)
                .await?
                && !self
                    .projector
                    .projection
                    .has_terminal_delivery_on(&transaction, &delivery)
                    .await?
            {
                return Err(SocialGraphIndexDlqReceiptError::IdentityConflict.into());
            }
            let outcome = self
                .projector
                .projection
                .apply_on(&transaction, &delivery)
                .await?;
            if self.projector.source_retention == SourceRetention::Outbox {
                if matches!(&outcome, MutationApplyOutcome::Duplicate { .. }) {
                    // Only the exact terminal Index duplicate authorizes a
                    // missing-source backfill inside this transaction.
                    OutboxConsumer::backfill_contract_envelope_acknowledgement_in_transaction(
                        &transaction,
                        SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                        envelope,
                    )
                    .await
                    .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
                } else {
                    SocialGraphIndexProjector::acknowledge_outbox_envelope_in_transaction(
                        &transaction,
                        envelope,
                    )
                    .await
                    .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
                }
            }
            SocialGraphIndexDlqReceiptStore::record_projection_completion(&transaction, &identity)
                .await?;
            Ok(SocialGraphIndexProcessOutcome::Projected(outcome))
        }
        .await;
        match result {
            Ok(outcome) => {
                transaction
                    .commit()
                    .await
                    .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
                Ok(outcome)
            }
            Err(error) => {
                transaction.rollback().await.map_err(|rollback| {
                    SocialGraphIndexConsumerError::Outbox(rollback.to_string())
                })?;
                Err(error)
            }
        }
    }

    /// Commits the exact broker offset after a durable decoded-event result exists.
    ///
    /// The owner verifies its terminal receipt and commits any source-retention
    /// obligation before invoking the Events-owned acknowledgement capability.
    /// Post-ACK receipt bookkeeping is best-effort and cannot reverse a broker commit.
    pub async fn acknowledge_consumed<F, Fut>(
        &self,
        consumed: &ContractEventDelivery,
        acknowledge: F,
    ) -> Result<(), SocialGraphIndexConsumerError>
    where
        F: FnOnce(ContractEventDelivery) -> Fut,
        Fut: Future<Output = rustok_core::Result<()>>,
    {
        let dlq_identity = if consumed.envelope().event_type() == SOCIAL_GRAPH_INDEX_EVENT_TYPE {
            Some(self.dlq_identity(consumed)?)
        } else {
            None
        };
        let dlq_receipt = match dlq_identity.as_ref() {
            Some(identity) => self.dlq_receipts.find(identity).await?,
            None => None,
        };
        let dlq_terminal = match dlq_receipt.as_ref().map(|receipt| &receipt.state) {
            Some(
                SocialGraphIndexDlqReceiptState::Published
                | SocialGraphIndexDlqReceiptState::Acknowledged,
            ) => true,
            Some(
                SocialGraphIndexDlqReceiptState::Reserved
                | SocialGraphIndexDlqReceiptState::Publishing,
            ) => return Err(SocialGraphIndexConsumerError::DlqPublishInProgress),
            None => false,
        };
        let index_terminal =
            if !dlq_terminal && consumed.envelope().event_type() == SOCIAL_GRAPH_INDEX_EVENT_TYPE {
                self.projector
                    .has_terminal_receipt(consumed.envelope())
                    .await?
            } else {
                false
            };
        if consumed.envelope().event_type() == SOCIAL_GRAPH_INDEX_EVENT_TYPE
            && !dlq_terminal
            && !index_terminal
        {
            return Err(SocialGraphIndexConsumerError::MissingTerminalReceipt);
        }
        if self.projector.source_retention == SourceRetention::Outbox
            && (dlq_terminal || index_terminal)
        {
            self.projector
                .acknowledge_outbox_event(consumed.envelope())
                .await?;
        }
        acknowledge(consumed.clone())
            .await
            .map_err(|error| SocialGraphIndexConsumerError::Transport(error.to_string()))?;
        if dlq_terminal
            && let Some(identity) = dlq_identity.as_ref()
            && let Err(error) = self.dlq_receipts.mark_acknowledged(identity).await
        {
            tracing::warn!(
                event_id = %consumed.envelope().id(),
                error_code = error.stable_code(),
                "Source offset committed but DLQ receipt acknowledgement bookkeeping failed"
            );
        }
        Ok(())
    }

    /// Prepare ACK recovery for a previously committed physical projection.
    /// The stored coordinates and raw digest, not the current decoder, establish
    /// the terminal owner result. The host must exclude neutral poison before
    /// committing the broker offset. No projection or publication is performed.
    pub async fn prepare_raw_projection_acknowledgement(
        &self,
        failure: &ContractDecodeFailure,
    ) -> Result<bool, SocialGraphIndexConsumerError> {
        let Some(identity) = self
            .dlq_receipts
            .find_raw_projection_completion(
                &self.physical_group,
                failure.stream(),
                failure.topic(),
                failure.partition(),
                failure.offset(),
                failure.raw_payload(),
            )
            .await?
        else {
            return Ok(false);
        };
        let candidate = failure.candidate_envelope_identity();
        if let Some((event_id, tenant_id, event_type, _)) = candidate
            && (event_id != identity.event_id
                || tenant_id != identity.tenant_id
                || event_type != SOCIAL_GRAPH_INDEX_EVENT_TYPE)
        {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict.into());
        }
        if self.projector.source_retention == SourceRetention::Outbox {
            if let Some((event_id, tenant_id, event_type, payload)) = candidate {
                self.projector
                    .acknowledge_outbox_payload(event_id, tenant_id, event_type, payload)
                    .await?;
            } else {
                OutboxConsumer::new(self.projector.db.clone())
                    .backfill_contract_acknowledgement(
                        SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                        identity.event_id,
                        identity.tenant_id,
                        SOCIAL_GRAPH_INDEX_EVENT_TYPE,
                    )
                    .await
                    .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
            }
        }
        Ok(true)
    }

    /// Look for an owner DLQ decision before the host may choose neutral poison.
    pub async fn find_raw_owner_dlq_recovery(
        &self,
        failure: &ContractDecodeFailure,
    ) -> Result<Option<SocialGraphIndexRawOwnerRecovery>, SocialGraphIndexConsumerError> {
        let receipt = self
            .dlq_receipts
            .find_by_physical_source(
                &self.physical_group,
                failure.stream(),
                failure.topic(),
                failure.partition(),
                failure.offset(),
                failure.raw_payload(),
            )
            .await?;
        let Some(receipt) = receipt else {
            return Ok(None);
        };
        if let Some((event_id, tenant_id, _, _)) = failure.candidate_envelope_identity()
            && (event_id != receipt.identity.event_id || tenant_id != receipt.identity.tenant_id)
        {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict.into());
        }
        match receipt.receipt.state {
            SocialGraphIndexDlqReceiptState::Published
            | SocialGraphIndexDlqReceiptState::Acknowledged => {
                Ok(Some(SocialGraphIndexRawOwnerRecovery(receipt)))
            }
            SocialGraphIndexDlqReceiptState::Reserved => {
                Err(SocialGraphIndexConsumerError::DlqRecoveryRequiresCompatibleDecoder)
            }
            SocialGraphIndexDlqReceiptState::Publishing if receipt.publishing_expired => {
                Err(SocialGraphIndexConsumerError::DlqPublishReconciliationRequired)
            }
            SocialGraphIndexDlqReceiptState::Publishing => {
                Err(SocialGraphIndexConsumerError::DlqPublishInProgress)
            }
        }
    }

    /// ACK a previously published owner result without another projection or
    /// neutral receipt. Exact bytes were checked against the owner receipt.
    pub async fn acknowledge_raw_owner_dlq<F, Fut>(
        &self,
        failure: &ContractDecodeFailure,
        recovery: SocialGraphIndexRawOwnerRecovery,
        acknowledge: F,
    ) -> Result<(), SocialGraphIndexConsumerError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = rustok_core::Result<()>>,
    {
        let identity = recovery.0.identity;
        if identity.consumer_group != self.physical_group
            || identity.source_stream != failure.stream()
            || identity.source_topic != failure.topic()
            || identity.source_partition != failure.partition()
            || identity.source_offset != failure.offset()
            || identity.payload.as_slice() != failure.raw_payload()
        {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict.into());
        }
        if self.projector.source_retention == SourceRetention::Outbox {
            if let Some((event_id, tenant_id, event_type, payload)) =
                failure.candidate_envelope_identity()
            {
                if event_id != identity.event_id || tenant_id != identity.tenant_id {
                    return Err(SocialGraphIndexDlqReceiptError::IdentityConflict.into());
                }
                self.projector
                    .acknowledge_outbox_payload(event_id, tenant_id, event_type, payload)
                    .await?;
            } else {
                // Same trusted owner-receipt authority as startup backfill:
                // no tenant or event identity is fabricated from raw bytes.
                OutboxConsumer::new(self.projector.db.clone())
                    .backfill_contract_acknowledgement(
                        SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                        identity.event_id,
                        identity.tenant_id,
                        SOCIAL_GRAPH_INDEX_EVENT_TYPE,
                    )
                    .await
                    .map_err(|error| SocialGraphIndexConsumerError::Outbox(error.to_string()))?;
            }
        }
        acknowledge()
            .await
            .map_err(|error| SocialGraphIndexConsumerError::Transport(error.to_string()))?;
        if let Err(error) = self.dlq_receipts.mark_acknowledged(&identity).await {
            tracing::warn!(
                error_code = error.stable_code(),
                "Recovered owner DLQ offset committed but receipt acknowledgement bookkeeping failed"
            );
        }
        Ok(())
    }

    /// Commits the Outbox retention obligation for an undecodable delivery after
    /// the neutral poison receipt has been durably published. The Events-owned
    /// cursor is acknowledged separately by the server worker.
    pub async fn prepare_decode_failure_acknowledgement(
        &self,
        consumed: &ContractDecodeFailure,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        if self.projector.source_retention == SourceRetention::Outbox
            && let Some((event_id, tenant_id, event_type, payload)) =
                consumed.candidate_envelope_identity()
        {
            self.projector
                .acknowledge_outbox_payload(event_id, tenant_id, event_type, payload)
                .await?;
        }
        Ok(())
    }

    /// A neutral receipt and an owner DLQ receipt cannot both authorize the
    /// same physical delivery. Check the indexed source, not the logical event
    /// key alone, before recovering a neutral choice from a decoded envelope.
    pub async fn ensure_no_owner_dlq_for_neutral_event(
        &self,
        consumed: &ContractEventDelivery,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        consumed
            .validate_connector_metadata()
            .map_err(|error| SocialGraphIndexConsumerError::Transport(error.to_string()))?;
        let offset = consumed
            .offset()
            .ok_or(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "source_offset",
                reason: "connector metadata did not provide an offset",
            })?;
        if self
            .dlq_receipts
            .find_by_physical_source(
                &self.physical_group,
                consumed.stream(),
                consumed.topic(),
                consumed.partition(),
                offset,
                consumed.raw_payload(),
            )
            .await?
            .is_some()
        {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict.into());
        }
        Ok(())
    }

    /// Called only after Events verifies a durable neutral terminal receipt.
    /// A previously undecodable delivery may now be a valid envelope; its
    /// Outbox obligation must be backfilled without applying an Index mutation.
    pub async fn prepare_neutral_event_acknowledgement(
        &self,
        consumed: &ContractEventDelivery,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        if self.projector.source_retention == SourceRetention::Outbox {
            self.projector
                .acknowledge_outbox_event(consumed.envelope())
                .await?;
        }
        Ok(())
    }

    pub async fn consumed_dlq_receipt(
        &self,
        consumed: &ContractEventDelivery,
    ) -> Result<Option<SocialGraphIndexDlqReceipt>, SocialGraphIndexConsumerError> {
        let identity = self.dlq_identity(consumed)?;
        self.dlq_receipts.find(&identity).await.map_err(Into::into)
    }

    /// Selects a terminal DLQ outcome when policy enables new poison work or
    /// an owner receipt already records work that must be completed.
    pub async fn should_terminalize_to_dlq(
        &self,
        consumed: &ContractEventDelivery,
        dlq_enabled: bool,
    ) -> Result<bool, SocialGraphIndexConsumerError> {
        if self.consumed_dlq_receipt(consumed).await?.is_some() {
            return Ok(true);
        }
        Ok(dlq_enabled)
    }

    /// Persists the owner receipt around an Events-owned physical publication.
    ///
    /// A successful broker send is followed by durable receipt settlement. If
    /// that settlement fails, the error records that publication was confirmed
    /// so the caller retries only the receipt/Outbox transaction, never the send.
    /// An ambiguous send retains its publishing claim and requires reconciliation
    /// after lease expiry; the optional broker deduplication window is not authority.
    pub async fn publish_consumed_to_dlq<F, Fut>(
        &self,
        consumed: &ContractEventDelivery,
        stable_error_code: &str,
        retry_count: u32,
        publish: F,
    ) -> Result<SocialGraphIndexDlqPublishOutcome, SocialGraphIndexConsumerError>
    where
        F: FnOnce(ContractPoison) -> Fut,
        Fut: Future<Output = rustok_core::Result<()>>,
    {
        let identity = self.dlq_identity(consumed)?;
        let existing = self.dlq_receipts.find(&identity).await?;
        let effective_error_code = existing.as_ref().map_or(stable_error_code, |receipt| {
            receipt.stable_error_code.as_str()
        });
        let effective_retry_count = existing
            .as_ref()
            .map_or(retry_count, |receipt| receipt.projection_attempt_count);

        // Validate and construct the exact poison before reserving the durable
        // publication claim. A deterministic construction error must not strand
        // a receipt in publishing.
        let broker_message_id = social_graph_index_dlq_broker_message_id(&identity);
        let poison = consumed
            .semantic_poison(effective_error_code, effective_retry_count)
            .map_err(|error| SocialGraphIndexConsumerError::Transport(error.to_string()))?
            .with_event_id(consumed.envelope().id())
            .with_broker_message_id(broker_message_id);

        match self
            .dlq_receipts
            .reserve_and_claim(
                &identity,
                effective_error_code,
                effective_retry_count,
                self.dlq_publisher_id,
                SOCIAL_GRAPH_INDEX_DLQ_PUBLISH_LEASE,
            )
            .await?
        {
            SocialGraphIndexDlqPublishClaim::AlreadyPublished
            | SocialGraphIndexDlqPublishClaim::AlreadyAcknowledged => {
                return Ok(SocialGraphIndexDlqPublishOutcome::PreviouslyPublished);
            }
            SocialGraphIndexDlqPublishClaim::Busy => {
                return Err(SocialGraphIndexConsumerError::DlqPublishInProgress);
            }
            SocialGraphIndexDlqPublishClaim::ReconciliationRequired => {
                return Err(SocialGraphIndexConsumerError::DlqPublishReconciliationRequired);
            }
            SocialGraphIndexDlqPublishClaim::Claimed => {}
        }

        // A send error is ambiguous: the broker may have accepted the message
        // before the response was lost. Keep the claim; never release or replay it.
        publish(poison)
            .await
            .map_err(|error| SocialGraphIndexConsumerError::Transport(error.to_string()))?;

        if let Err(error) = self.mark_dlq_published(&identity, consumed).await {
            return Err(SocialGraphIndexConsumerError::DlqPublicationConfirmed {
                error,
                confirmation: SocialGraphIndexDlqPublicationConfirmation {
                    identity,
                    consumed: consumed.clone(),
                    publisher_id: self.dlq_publisher_id,
                },
            });
        }
        Ok(SocialGraphIndexDlqPublishOutcome::Published)
    }

    /// Retries only durable settlement after the caller observed a successful
    /// physical send. The publisher identity fences this to the original claim.
    pub async fn mark_consumed_dlq_published(
        &self,
        confirmation: &SocialGraphIndexDlqPublicationConfirmation,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        if confirmation.publisher_id != self.dlq_publisher_id
            || confirmation.identity.consumer_group != self.physical_group
        {
            return Err(SocialGraphIndexDlqReceiptError::ClaimLost.into());
        }
        self.mark_dlq_published(&confirmation.identity, &confirmation.consumed)
            .await?;
        Ok(())
    }

    async fn mark_dlq_published(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
        consumed: &ContractEventDelivery,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        match self.projector.source_retention {
            SourceRetention::Iggy => {
                self.dlq_receipts
                    .mark_published(identity, self.dlq_publisher_id)
                    .await
            }
            SourceRetention::Outbox => {
                self.dlq_receipts
                    .mark_published_and_acknowledge_outbox(
                        identity,
                        self.dlq_publisher_id,
                        consumed.envelope(),
                        &self.physical_group,
                    )
                    .await
            }
        }
    }

    pub async fn mark_consumed_dlq_acknowledged(
        &self,
        consumed: &ContractEventDelivery,
    ) -> Result<(), SocialGraphIndexConsumerError> {
        let identity = self.dlq_identity(consumed)?;
        self.dlq_receipts
            .mark_acknowledged(&identity)
            .await
            .map_err(Into::into)
    }

    fn dlq_identity(
        &self,
        consumed: &ContractEventDelivery,
    ) -> Result<SocialGraphIndexDlqIdentity, SocialGraphIndexConsumerError> {
        consumed
            .validate_connector_metadata()
            .map_err(|error| SocialGraphIndexConsumerError::Transport(error.to_string()))?;
        let source_offset =
            consumed
                .offset()
                .ok_or(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                    field: "source_offset",
                    reason: "connector metadata did not provide an offset",
                })?;
        SocialGraphIndexDlqIdentity::new(
            consumed.envelope().tenant_id(),
            consumed.envelope().id(),
            &self.physical_group,
            consumed.stream().to_owned(),
            consumed.topic().to_owned(),
            consumed.partition(),
            source_offset,
            consumed.raw_payload().to_vec(),
        )
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use rustok_core::{MigrationSource, ModuleRuntimeExtensions, RusToKModule};
    use rustok_events::{ContractEventEnvelope, DomainEvent, SocialGraphRelationEvent};
    use rustok_index::IndexModule;
    use rustok_index_ports::IndexMutation;
    use rustok_outbox_storage::{OutboxConsumer, OutboxTransport, SysEventsMigration};
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement, TransactionTrait};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use uuid::Uuid;

    use super::*;

    fn test_projection_factory() -> SocialGraphIndexProjectionFactory {
        let mut extensions = ModuleRuntimeExtensions::default();
        IndexModule
            .register_runtime_extensions(&mut extensions)
            .unwrap();
        *extensions
            .get::<SocialGraphIndexProjectionFactory>()
            .unwrap()
    }

    fn relation_event(
        tenant_id: Uuid,
        relation_id: Uuid,
        active: bool,
        revision: i64,
    ) -> ContractEventEnvelope {
        ContractEventEnvelope::new(
            tenant_id,
            None,
            SocialGraphRelationEvent::RelationStateChanged {
                relation_id,
                source_user_id: Uuid::from_u128(3),
                target_user_id: Uuid::from_u128(4),
                relation_kind: "follow".to_string(),
                active,
                revision,
            },
        )
        .unwrap()
    }

    async fn projector_fixture(
        register_consumer: bool,
    ) -> (DatabaseConnection, SocialGraphIndexProjector, Uuid) {
        let (db, tenant_id) = index_database().await;
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        if register_consumer {
            OutboxConsumer::new(db.clone())
                .register_required_event_types(
                    SOCIAL_GRAPH_INDEX_CONSUMER_GROUP,
                    &[SOCIAL_GRAPH_INDEX_EVENT_TYPE.to_string()],
                )
                .await
                .unwrap();
        }
        let projector =
            SocialGraphIndexProjector::new(db.clone(), test_projection_factory()).unwrap();
        (db, projector, tenant_id)
    }

    async fn index_database() -> (DatabaseConnection, Uuid) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared("PRAGMA foreign_keys = ON")
            .await
            .unwrap();
        db.execute_unprepared("CREATE TABLE tenants (id TEXT PRIMARY KEY)")
            .await
            .unwrap();
        let tenant_id = Uuid::from_u128(1);
        db.execute_unprepared(&format!("INSERT INTO tenants (id) VALUES ('{tenant_id}')"))
            .await
            .unwrap();
        let manager = SchemaManager::new(&db);
        for migration in IndexModule.migrations() {
            migration.up(&manager).await.unwrap();
        }
        (db, tenant_id)
    }

    async fn publish_outbox_event(db: &DatabaseConnection, envelope: &ContractEventEnvelope) {
        let transaction = db.begin().await.unwrap();
        OutboxTransport::new(db.clone())
            .write_contract_to_outbox(&transaction, envelope.clone())
            .await
            .unwrap();
        transaction.commit().await.unwrap();
    }

    async fn scalar_i64(db: &DatabaseConnection, sql: &str) -> i64 {
        db.query_one_raw(Statement::from_string(DbBackend::Sqlite, sql.to_owned()))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "value")
            .unwrap()
    }

    #[test]
    fn relation_envelope_becomes_stable_index_delivery() {
        let tenant_id = Uuid::from_u128(1);
        let envelope = relation_event(tenant_id, Uuid::from_u128(2), true, 9);
        let delivery = social_graph_index_delivery_from_envelope(&envelope)
            .unwrap()
            .expect("relation event must produce an Index delivery");
        assert_eq!(delivery.source_name(), SOCIAL_GRAPH_INDEX_SOURCE);
        assert_eq!(delivery.delivery_id(), envelope.id().to_string());
        let IndexMutation::Upsert { record, .. } = delivery.mutation() else {
            panic!("active relation must produce an upsert");
        };
        assert_eq!(record.key.tenant_id, tenant_id);
        assert_eq!(record.key.entity_id, Uuid::from_u128(2));
        assert_eq!(record.source_version, 9);
    }

    #[test]
    fn unrelated_domain_event_is_ignored_without_projection() {
        let envelope = ContractEventEnvelope::new(
            Uuid::from_u128(1),
            None,
            DomainEvent::NodeCreated {
                node_id: Uuid::from_u128(2),
                kind: "post".to_string(),
                author_id: None,
            },
        )
        .unwrap();
        assert!(
            social_graph_index_delivery_from_envelope(&envelope)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn retry_classification_is_fail_closed() {
        assert!(SocialGraphIndexConsumerError::Transport("down".to_string()).is_retryable());
        assert!(SocialGraphIndexConsumerError::DlqPublishInProgress.is_retryable());
        assert!(
            SocialGraphIndexConsumerError::SchemaPersistence(SchemaRegistrationError::Storage(
                "down".to_string()
            ))
            .is_retryable()
        );
        assert!(
            !SocialGraphIndexConsumerError::SchemaPersistence(SchemaRegistrationError::NilTenantId)
                .is_retryable()
        );
        assert!(
            !SocialGraphIndexConsumerError::Storage(MutationStorageError::DeliveryConflict)
                .is_retryable()
        );
    }

    #[tokio::test]
    async fn selected_projection_rejects_other_source_and_schema_before_storage() {
        let (db, tenant_id) = index_database().await;
        let factory = test_projection_factory();
        let schema = social_graph_relation_index_schema().unwrap();
        assert!(matches!(
            (factory.0)(db.clone(), schema.clone(), " invalid".into()),
            Err(IndexProjectionFactoryError::Storage(
                MutationStorageError::InvalidDelivery { .. }
            ))
        ));
        let projection = (factory.0)(db.clone(), schema, SOCIAL_GRAPH_INDEX_SOURCE.into()).unwrap();
        let envelope = relation_event(tenant_id, Uuid::from_u128(2), true, 1);
        let delivery = social_graph_index_delivery_from_envelope(&envelope)
            .unwrap()
            .unwrap();
        let other_source =
            MutationDelivery::from_event("other", delivery.mutation().clone()).unwrap();
        let mut other_mutation = delivery.mutation().clone();
        if let IndexMutation::Upsert { record, .. } = &mut other_mutation {
            record.key.schema.version = rustok_index_ports::SchemaVersion::new(2);
        }
        let other_schema =
            MutationDelivery::from_event(SOCIAL_GRAPH_INDEX_SOURCE, other_mutation).unwrap();
        let tx = db.begin().await.unwrap();
        for wrong in [other_source, other_schema] {
            assert!(matches!(
                projection.apply_on(&tx, &wrong).await,
                Err(MutationStorageError::InvalidDelivery { .. })
            ));
            assert!(matches!(
                projection.has_terminal_delivery_on(&tx, &wrong).await,
                Err(MutationStorageError::InvalidDelivery { .. })
            ));
        }
        tx.rollback().await.unwrap();
        assert_eq!(
            scalar_i64(&db, "SELECT COUNT(*) AS value FROM index_inbox").await,
            0
        );
    }

    #[tokio::test]
    async fn standalone_projection_recovers_terminal_result_without_outbox() {
        let (db, tenant_id) = index_database().await;
        let projector = SocialGraphIndexProjector::with_source_retention(
            db.clone(),
            SourceRetention::Iggy,
            test_projection_factory(),
        )
        .unwrap();
        let envelope = relation_event(tenant_id, Uuid::from_u128(2), true, 1);
        assert!(!projector.has_terminal_receipt(&envelope).await.unwrap());
        assert_eq!(
            projector.apply_envelope(&envelope).await.unwrap(),
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Applied {
                source_version: 1,
            })
        );
        drop(projector);

        let restarted = SocialGraphIndexProjector::with_source_retention(
            db.clone(),
            SourceRetention::Iggy,
            test_projection_factory(),
        )
        .unwrap();
        assert!(restarted.has_terminal_receipt(&envelope).await.unwrap());
        assert_eq!(
            restarted.apply_envelope(&envelope).await.unwrap(),
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Duplicate {
                source_version: 1,
            })
        );
        assert!(
            !SchemaManager::new(&db)
                .has_table("sys_events")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn projector_persists_schema_before_result_first_mutation_apply() {
        let (db, projector, tenant_id) = projector_fixture(true).await;
        let relation_id = Uuid::from_u128(2);
        let first = relation_event(tenant_id, relation_id, true, 1);
        publish_outbox_event(&db, &first).await;
        assert_eq!(
            projector.apply_envelope(&first).await.unwrap(),
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Applied {
                source_version: 1
            })
        );
        assert_eq!(
            projector.apply_envelope(&first).await.unwrap(),
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Duplicate {
                source_version: 1
            })
        );
        let second = relation_event(tenant_id, relation_id, false, 2);
        publish_outbox_event(&db, &second).await;
        assert_eq!(
            projector.apply_envelope(&second).await.unwrap(),
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Applied {
                source_version: 2
            })
        );
        assert_eq!(
            scalar_i64(&db, "SELECT COUNT(*) AS value FROM index_schemas").await,
            1
        );
        assert_eq!(
            scalar_i64(
                &db,
                "SELECT COUNT(*) AS value FROM index_entities WHERE is_deleted = TRUE AND source_version = 2"
            )
            .await,
            1
        );
        assert_eq!(
            scalar_i64(
                &db,
                "SELECT COUNT(*) AS value FROM sys_event_consumer_receipts"
            )
            .await,
            2,
            "each exact source event has one terminal retention receipt"
        );
    }

    #[tokio::test]
    async fn duplicate_terminal_index_receipt_allows_missing_source_backfill() {
        let (db, projector, tenant_id) = projector_fixture(true).await;
        let envelope = relation_event(tenant_id, Uuid::from_u128(889), true, 1);
        let existing_index = SocialGraphIndexProjector::with_source_retention(
            db,
            SourceRetention::Iggy,
            test_projection_factory(),
        )
        .unwrap();
        assert!(matches!(
            existing_index.apply_envelope(&envelope).await.unwrap(),
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Applied { .. })
        ));

        let outcome = projector.apply_envelope(&envelope).await.unwrap();
        assert!(matches!(
            outcome,
            SocialGraphIndexProcessOutcome::Projected(MutationApplyOutcome::Duplicate { .. })
        ));
        assert!(
            projector.has_terminal_receipt(&envelope).await.unwrap(),
            "the exact terminal Index inbox receipt authorizes a missing-source ACK backfill"
        );
    }

    #[tokio::test]
    async fn startup_backfill_reconciles_terminal_index_inbox_receipts_before_retention() {
        let (db, projector, tenant_id) = projector_fixture(true).await;
        let first = relation_event(tenant_id, Uuid::from_u128(890), true, 1);
        let second = relation_event(tenant_id, Uuid::from_u128(891), true, 1);
        publish_outbox_event(&db, &first).await;
        publish_outbox_event(&db, &second).await;
        let existing_index = SocialGraphIndexProjector::with_source_retention(
            db.clone(),
            SourceRetention::Iggy,
            test_projection_factory(),
        )
        .unwrap();
        existing_index.apply_envelope(&first).await.unwrap();
        projector.apply_envelope(&second).await.unwrap();

        let inserted = projector
            .backfill_outbox_acknowledgements(&OutboxConsumer::new(db.clone()))
            .await
            .unwrap();
        assert_eq!(inserted, 1);
        assert_eq!(
            scalar_i64(
                &db,
                &format!(
                    "SELECT COUNT(*) AS value FROM sys_event_consumer_receipts WHERE consumer_key = '{}'",
                    SOCIAL_GRAPH_INDEX_CONSUMER_GROUP
                )
            )
            .await,
            2,
            "the durable Index inbox receipt must backfill its missing Outbox ACK"
        );
    }

    #[tokio::test]
    async fn startup_backfill_reconciles_terminal_dlq_receipts_before_retention() {
        let physical_group = "fixture-successor-namespace";
        let (db, _projector, tenant_id) = projector_fixture(true).await;
        let envelope = relation_event(tenant_id, Uuid::from_u128(892), true, 1);
        publish_outbox_event(&db, &envelope).await;
        db.execute_unprepared(
            "CREATE TABLE social_graph_index_dlq_receipts (tenant_id TEXT NOT NULL, event_id TEXT NOT NULL, consumer_group TEXT NOT NULL, state TEXT NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(&format!(
            "INSERT INTO social_graph_index_dlq_receipts (tenant_id, event_id, consumer_group, state) VALUES ('{}', '{}', '{}', 'published')",
            tenant_id,
            envelope.id(),
            physical_group
        ))
        .await
        .unwrap();

        let inserted = backfill_terminal_dlq_outbox_acknowledgements(
            &SocialGraphIndexDlqReceiptStore::new(
                db.clone(),
                std::sync::Arc::new(
                    rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
                ),
            ),
            &OutboxConsumer::new(db.clone()),
            physical_group,
        )
        .await
        .unwrap();
        assert_eq!(inserted, 1);
        assert_eq!(
            scalar_i64(
                &db,
                &format!(
                    "SELECT COUNT(*) AS value FROM sys_event_consumer_receipts WHERE consumer_key = '{}'",
                    SOCIAL_GRAPH_INDEX_CONSUMER_GROUP
                )
            )
            .await,
            1,
            "a published owner DLQ receipt must backfill its stable logical Outbox retention ACK"
        );
        assert_eq!(
            scalar_i64(&db, &format!(
                "SELECT COUNT(*) AS value FROM sys_event_consumer_receipts WHERE consumer_key = '{physical_group}'"
            )).await,
            0,
            "a successor physical namespace must not create a logical Outbox obligation",
        );
    }

    #[tokio::test]
    async fn missing_outbox_ack_authority_rolls_back_index_effect() {
        let (db, projector, tenant_id) = projector_fixture(false).await;
        let envelope = relation_event(tenant_id, Uuid::from_u128(90), true, 1);
        publish_outbox_event(&db, &envelope).await;

        assert!(
            matches!(
                projector.apply_envelope(&envelope).await,
                Err(SocialGraphIndexConsumerError::Outbox(_))
            ),
            "projection must fail closed if the Outbox consumer is not registered"
        );
        assert_eq!(
            scalar_i64(&db, "SELECT COUNT(*) AS value FROM index_inbox").await,
            0,
            "Index inbox and projection must roll back with a failed source ACK"
        );
        assert_eq!(
            scalar_i64(&db, "SELECT COUNT(*) AS value FROM index_entities").await,
            0
        );
    }
}

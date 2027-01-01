//! Contract delivery boundary for specialized host consumers.
//! The broker cursor, exact acknowledgement token and DLQ packet stay here.
//! The caller still chooses terminal results and settles durable receipts.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use rustok_iggy_connector_ports::{
    ConsumerPoisonIdentity, ConsumerPoisonPublishClaim, ConsumerPoisonReceipt,
    ConsumerPoisonReceiptPort, ConsumerPoisonReceiptState, consumer_poison_publication_id,
};
use rustok_runtime::wait_for_worker_retry_or_stop;
use rustok_telemetry::runtime_consumer_metrics;
use tokio::sync::watch;
use uuid::Uuid;

use crate::ConsumerRetryPolicy;

use rustok_core::{Error, Result};
use rustok_events::ContractEventEnvelope;
use rustok_iggy::postgres_journal::PostgresJournalTransport;
use rustok_iggy::{
    ConsumedContractDecodeFailure, ConsumedContractEvent, ContractDecodeFailureKind, IggyTransport,
    PersistentContractConsumerGroup, PersistentContractDelivery,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, TransactionTrait};

/// A received event with its original cursor authority. No public constructor
/// or mutable access to the broker metadata is provided.
#[derive(Clone)]
pub struct ContractEventDelivery(Arc<ConsumedContractEvent>);

impl std::fmt::Debug for ContractEventDelivery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContractEventDelivery")
            .field("event_id", &self.envelope().id())
            .finish_non_exhaustive()
    }
}

impl ContractEventDelivery {
    pub fn envelope(&self) -> &ContractEventEnvelope {
        &self.0.envelope
    }

    pub fn stream(&self) -> &str {
        &self.0.stream
    }

    pub fn topic(&self) -> &str {
        &self.0.topic
    }

    pub fn partition(&self) -> u32 {
        self.0.partition
    }

    pub fn offset(&self) -> Option<u64> {
        self.0.offset()
    }

    pub fn raw_payload(&self) -> &[u8] {
        self.0.raw_payload()
    }

    pub fn validate_connector_metadata(&self) -> Result<()> {
        self.0.validate_connector_metadata()
    }

    /// Prepare a physical delivery identity for a domain-rejected envelope.
    /// Its UUID is not the logical event ID. Keep the existing identity
    /// namespace and use the exact bytes, never a reserialized envelope.
    pub fn semantic_poison(
        &self,
        stable_error_code: &str,
        attempts: u32,
    ) -> Result<ContractPoison> {
        Ok(ContractPoison {
            source: self.poison_source()?,
            stable_error_code: stable_error_code.to_owned(),
            attempts,
            event_id: None,
            broker_message_id: None,
        })
    }

    /// Physical identity is independent of classification and is needed to
    /// recover an existing poison result before invoking an owner handler.
    pub fn physical_delivery_id(&self) -> Result<uuid::Uuid> {
        Ok(self.poison_source()?.delivery_id())
    }

    fn poison_source(&self) -> Result<ConsumedContractDecodeFailure> {
        let consumed = &self.0;
        consumed.validate_connector_metadata()?;
        ConsumedContractDecodeFailure::new(
            consumed.stream.clone(),
            consumed.topic.clone(),
            consumed.connector_metadata.clone(),
            consumed.raw_payload().to_vec(),
            ContractDecodeFailureKind::SchemaValidation,
        )
    }
}

/// Raw decode rejection. Its exact bytes and ACK authority remain private.
pub struct ContractDecodeFailure(ConsumedContractDecodeFailure);

impl ContractDecodeFailure {
    pub fn stable_error_code(&self) -> &'static str {
        self.0.stable_error_code()
    }

    pub fn delivery_id(&self) -> uuid::Uuid {
        self.0.delivery_id()
    }

    pub fn stream(&self) -> &str {
        self.0.stream()
    }

    pub fn topic(&self) -> &str {
        self.0.topic()
    }

    pub fn partition(&self) -> u32 {
        self.0.partition()
    }

    pub fn offset(&self) -> u64 {
        self.0.offset()
    }

    pub fn raw_payload(&self) -> &[u8] {
        self.0.raw_payload()
    }

    pub fn candidate_envelope_identity(
        &self,
    ) -> Option<(uuid::Uuid, uuid::Uuid, &str, &serde_json::Value)> {
        self.0.candidate_envelope_identity()
    }

    pub fn poison(&self) -> ContractPoison {
        ContractPoison {
            source: self.0.clone(),
            stable_error_code: self.stable_error_code().to_owned(),
            attempts: 1,
            event_id: None,
            broker_message_id: None,
        }
    }
}

/// Immutable poison publication descriptor. The receipt owner can read the
/// exact physical identity but cannot mutate the packet or its ACK metadata.
#[derive(Clone)]
pub struct ContractPoison {
    source: ConsumedContractDecodeFailure,
    stable_error_code: String,
    attempts: u32,
    event_id: Option<uuid::Uuid>,
    broker_message_id: Option<uuid::Uuid>,
}

impl ContractPoison {
    pub fn with_event_id(mut self, event_id: uuid::Uuid) -> Self {
        self.event_id = Some(event_id);
        self
    }

    pub fn with_broker_message_id(mut self, broker_message_id: uuid::Uuid) -> Self {
        self.broker_message_id = Some(broker_message_id);
        self
    }

    pub fn delivery_id(&self) -> uuid::Uuid {
        self.source.delivery_id()
    }

    pub fn stream(&self) -> &str {
        self.source.stream()
    }

    pub fn topic(&self) -> &str {
        self.source.topic()
    }

    pub fn partition(&self) -> u32 {
        self.source.partition()
    }

    pub fn offset(&self) -> u64 {
        self.source.offset()
    }

    pub fn raw_payload(&self) -> &[u8] {
        self.source.raw_payload()
    }

    fn entry(&self, consumer_group: &str) -> rustok_iggy::DlqEntry {
        let mut entry = self.source.to_dlq_entry(self.attempts);
        entry.error = self.stable_error_code.clone();
        if let Some(event_id) = self.event_id {
            entry.event_id = event_id;
        }
        let publication_id = self
            .broker_message_id
            .unwrap_or_else(|| consumer_poison_publication_id(self.delivery_id(), consumer_group));
        entry = entry.with_broker_message_id(publication_id);
        entry
    }
}

pub enum ContractDelivery {
    Event(ContractEventDelivery),
    DecodeFailure(Box<ContractDecodeFailure>),
}

/// One admitted consumer cursor. No operation synthesizes a new ACK token,
/// opens a replacement cursor, retries a DLQ send, or auto-acknowledges.
pub struct ContractConsumer {
    group: PersistentContractConsumerGroup,
    transport: Arc<IggyTransport>,
    consumer_group: String,
    journal: Option<JournalConsumerScope>,
}

/// Captured at cursor admission; never infer a new generation for an old
/// cursor. The non-journal (legacy Outbox/Iggy) path has no journal scope.
struct JournalConsumerScope {
    db: DatabaseConnection,
    route: String,
    generation: i64,
}

impl ContractConsumer {
    pub(crate) fn new(
        group: PersistentContractConsumerGroup,
        transport: Arc<IggyTransport>,
        consumer_group: String,
        journal: Option<(DatabaseConnection, i64)>,
    ) -> Self {
        let journal = journal.map(|(db, generation)| JournalConsumerScope {
            db,
            route: transport.admitted_route_fingerprint().to_owned(),
            generation,
        });
        Self {
            group,
            transport,
            consumer_group,
            journal,
        }
    }

    async fn verify_journal_cursor(&self) -> Result<()> {
        if let Some(scope) = &self.journal
            && PostgresJournalTransport::consumer_generation(&scope.db, &scope.route).await?
                != scope.generation
        {
            return Err(Error::Validation(
                "Iggy contract cursor generation changed".into(),
            ));
        }
        Ok(())
    }

    async fn fence_journal_operation(&self) -> Result<Option<DatabaseTransaction>> {
        let Some(scope) = &self.journal else {
            return Ok(None);
        };
        let txn = scope.db.begin().await?;
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        PostgresJournalTransport::fence_consumer_operation_on(&txn, &scope.route, scope.generation)
            .await?;
        Ok(Some(txn))
    }

    pub async fn receive_delivery(&self) -> Result<Option<ContractDelivery>> {
        // Polling may wait indefinitely. Check both sides, but never hold a
        // maintenance transaction across an idle broker receive or caller work.
        self.verify_journal_cursor().await?;
        let delivery = self.group.receive_delivery().await?;
        self.verify_journal_cursor().await?;
        Ok(delivery.map(|delivery| match delivery {
            PersistentContractDelivery::Event(event) => {
                ContractDelivery::Event(ContractEventDelivery(Arc::from(event)))
            }
            PersistentContractDelivery::DecodeFailure(failure) => {
                ContractDelivery::DecodeFailure(Box::new(ContractDecodeFailure(*failure)))
            }
        }))
    }

    // A strict decoded-delivery consumer (for example Module Build) requires
    // exact journal publication evidence before owner effects and again at ACK.
    // Keep this separate from neutral poison recovery, which may use raw
    // physical evidence rather than a successfully decoded envelope.
    async fn fence_published_delivery(
        &self,
        delivery: &ContractEventDelivery,
    ) -> Result<Option<DatabaseTransaction>> {
        delivery.validate_connector_metadata()?;
        let Some(scope) = &self.journal else {
            return Ok(None);
        };
        let txn = scope.db.begin().await?;
        txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await?;
        if let Err(error) = PostgresJournalTransport::verify_consumer_publication_on(
            &txn,
            &scope.route,
            scope.generation,
            delivery.envelope(),
        )
        .await
        {
            if let Err(rollback) = txn.rollback().await {
                return Err(Error::External(format!(
                    "{error}; journal publication fence rollback failed: {rollback}"
                )));
            }
            return Err(error);
        }
        Ok(Some(txn))
    }

    /// Admit a decoded publication before invoking the owner. Never retain
    /// a maintenance transaction during owner work or an idle poll.
    pub async fn verify_published_delivery(&self, delivery: &ContractEventDelivery) -> Result<()> {
        if let Some(txn) = self.fence_published_delivery(delivery).await? {
            txn.commit().await?;
        }
        Ok(())
    }

    /// The owner must already have committed its terminal result. Retain the
    /// exact publication fence through the broker ACK; stop the cursor on
    /// any error, including a confirmed ACK followed by SQL cleanup failure.
    pub async fn acknowledge_published_delivery(
        &self,
        delivery: &ContractEventDelivery,
    ) -> Result<()> {
        let fence = self.fence_published_delivery(delivery).await?;
        if let Err(error) = self.group.acknowledge(&delivery.0).await {
            if let Some(txn) = fence
                && let Err(rollback) = txn.rollback().await
            {
                return Err(Error::External(format!(
                    "{error}; journal publication fence rollback failed: {rollback}"
                )));
            }
            return Err(error);
        }
        if let Some(txn) = fence {
            txn.commit().await.map_err(|error| {
                Error::External(format!(
                    "Events broker ACK succeeded; journal publication fence commit failed: {error}"
                ))
            })?;
        }
        Ok(())
    }

    pub async fn acknowledge(&self, delivery: &ContractEventDelivery) -> Result<()> {
        let fence = self.fence_journal_operation().await?;
        self.group.acknowledge(&delivery.0).await?;
        if let Some(txn) = fence {
            txn.commit().await?;
        }
        Ok(())
    }

    pub async fn acknowledge_decode_failure(&self, failure: &ContractDecodeFailure) -> Result<()> {
        let fence = self.fence_journal_operation().await?;
        self.group.acknowledge_decode_failure(&failure.0).await?;
        if let Some(txn) = fence {
            txn.commit().await?;
        }
        Ok(())
    }

    /// Construct a receipt identity using the admitted cursor's actual group.
    pub fn neutral_event_identity(
        &self,
        delivery: &ContractEventDelivery,
    ) -> std::result::Result<ConsumerPoisonIdentity, NeutralPoisonError> {
        let source = delivery
            .poison_source()
            .map_err(|_| NeutralPoisonError::Identity)?;
        neutral_identity_from_source(&self.consumer_group, &source)
    }

    pub fn neutral_poison_identity(
        &self,
        poison: &ContractPoison,
    ) -> std::result::Result<ConsumerPoisonIdentity, NeutralPoisonError> {
        neutral_identity_from_source(&self.consumer_group, &poison.source)
    }

    /// Recover a neutral terminal result, never a new owner effect.
    pub async fn acknowledge_neutral_event(
        &self,
        store: &dyn ConsumerPoisonReceiptPort,
        policy: NeutralPoisonPolicy,
        stop: &mut watch::Receiver<bool>,
        delivery: &ContractEventDelivery,
    ) -> std::result::Result<(), NeutralPoisonError> {
        self.acknowledge_neutral_event_with_preparation(
            store,
            policy,
            stop,
            delivery,
            "iggy.connector.poison_ack_failed",
            || std::future::ready(Ok(())),
        )
        .await
    }

    /// Recover a formerly undecodable delivery using its current validated
    /// envelope. The existing neutral result, not a new projection, authorizes
    /// owner preparation and the physical ACK.
    pub async fn acknowledge_neutral_event_with_preparation<Prepare, Fut>(
        &self,
        store: &dyn ConsumerPoisonReceiptPort,
        policy: NeutralPoisonPolicy,
        stop: &mut watch::Receiver<bool>,
        delivery: &ContractEventDelivery,
        transport_error_code: &'static str,
        mut prepare: Prepare,
    ) -> std::result::Result<(), NeutralPoisonError>
    where
        Prepare: FnMut() -> Fut,
        Fut: Future<Output = std::result::Result<(), (&'static str, bool)>>,
    {
        let identity = self.neutral_event_identity(delivery)?;
        acknowledge_neutral_result(store, &identity, policy, stop, || {
            let preparation = prepare();
            async move {
                preparation.await?;
                self.acknowledge(delivery)
                    .await
                    .map_err(|_| (transport_error_code, true))
            }
        })
        .await
    }

    /// The owner preparation must succeed before the physical ACK. A retry
    /// repeats only preparation and ACK, not projection or DLQ publication.
    pub async fn acknowledge_neutral_decode_failure<Prepare, Fut>(
        &self,
        store: &dyn ConsumerPoisonReceiptPort,
        policy: NeutralPoisonPolicy,
        stop: &mut watch::Receiver<bool>,
        failure: &ContractDecodeFailure,
        transport_error_code: &'static str,
        mut prepare: Prepare,
    ) -> std::result::Result<(), NeutralPoisonError>
    where
        Prepare: FnMut() -> Fut,
        Fut: Future<Output = std::result::Result<(), (&'static str, bool)>>,
    {
        let identity = neutral_identity_from_source(&self.consumer_group, &failure.0)?;
        acknowledge_neutral_result(store, &identity, policy, stop, || {
            let preparation = prepare();
            async move {
                preparation.await?;
                self.acknowledge_decode_failure(failure)
                    .await
                    .map_err(|_| (transport_error_code, true))
            }
        })
        .await
    }

    /// One physical send. The caller must establish its durable publishing
    /// claim first and treat an uncertain result as requiring reconciliation.
    pub async fn publish_poison(&self, poison: &ContractPoison) -> Result<()> {
        let fence = self.fence_journal_operation().await?;
        self.transport
            .move_to_dlq(poison.entry(&self.consumer_group))
            .await?;
        if let Some(txn) = fence {
            txn.commit().await?;
        }
        Ok(())
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.group.shutdown().await
    }
}

/// Policy for neutral poison only. Domain owners still decide whether a
/// delivery is poison and satisfy their owner-specific obligations before ACK.
#[derive(Clone, Copy)]
pub struct NeutralPoisonPolicy {
    pub retry: ConsumerRetryPolicy,
    pub dlq_enabled: bool,
    pub metrics_consumer: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeutralPoisonError {
    Stopped,
    Identity,
    Lookup,
    Disabled,
    Claim,
    ReconciliationRequired,
    PublicationAmbiguous,
    Settlement,
    MissingTerminalReceipt,
    Acknowledgement { code: &'static str, attempts: u32 },
}

impl NeutralPoisonPolicy {
    fn failure(self, stage: &'static str, code: &str) {
        if let Some(consumer) = self.metrics_consumer {
            runtime_consumer_metrics::record_failure(consumer, stage, code);
        }
    }

    fn dlq(self, result: &'static str) {
        if let Some(consumer) = self.metrics_consumer {
            runtime_consumer_metrics::record_dlq(consumer, result);
        }
    }

    async fn retry_receipt(
        self,
        code: &'static str,
        attempt: u32,
        stop: &mut watch::Receiver<bool>,
    ) -> std::result::Result<(), NeutralPoisonError> {
        let delay_ms = self.retry.retry_delay_ms(attempt);
        if let Some(consumer) = self.metrics_consumer {
            runtime_consumer_metrics::record_retry(consumer, "poison_receipt");
        }
        tracing::warn!(
            error_code = code,
            attempt,
            retry_delay_ms = delay_ms,
            "Neutral poison receipt operation failed; source offset remains uncommitted"
        );
        if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop).await {
            return Err(NeutralPoisonError::Stopped);
        }
        Ok(())
    }
}

/// Read an exact receipt before a new owner effect or terminalization.
pub async fn lookup_neutral_poison_receipt(
    store: &dyn ConsumerPoisonReceiptPort,
    identity: &ConsumerPoisonIdentity,
    policy: NeutralPoisonPolicy,
    stop: &mut watch::Receiver<bool>,
) -> std::result::Result<Option<ConsumerPoisonReceipt>, NeutralPoisonError> {
    let mut attempt = 1;
    loop {
        match store.find(identity).await {
            Ok(projection) => {
                return projection.into_selected(identity).map_err(|error| {
                    policy.failure("poison_receipt", error.stable_code());
                    NeutralPoisonError::Lookup
                });
            }
            Err(error) => {
                policy.failure("poison_receipt", error.stable_code());
                if !error.is_retryable() || !policy.retry.can_retry(attempt) {
                    tracing::error!(
                        error_code = error.stable_code(),
                        attempt,
                        "Neutral poison receipt lookup failed"
                    );
                    return Err(NeutralPoisonError::Lookup);
                }
                policy
                    .retry_receipt(error.stable_code(), attempt, stop)
                    .await?;
                attempt += 1;
            }
        }
    }
}

fn neutral_identity_from_source(
    consumer_group: &str,
    source: &ConsumedContractDecodeFailure,
) -> std::result::Result<ConsumerPoisonIdentity, NeutralPoisonError> {
    ConsumerPoisonIdentity::new(
        source.delivery_id(),
        consumer_group,
        source.stream(),
        source.topic(),
        source.partition(),
        source.offset(),
        source.raw_payload().to_vec(),
    )
    .map_err(|_| NeutralPoisonError::Identity)
}

async fn acknowledge_neutral_result<Ack, Fut>(
    store: &dyn ConsumerPoisonReceiptPort,
    identity: &ConsumerPoisonIdentity,
    policy: NeutralPoisonPolicy,
    stop: &mut watch::Receiver<bool>,
    acknowledge: Ack,
) -> std::result::Result<(), NeutralPoisonError>
where
    Ack: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<(), (&'static str, bool)>>,
{
    let existing = lookup_neutral_poison_receipt(store, identity, policy, stop).await?;
    if !matches!(
        existing.map(|receipt| receipt.state),
        Some(ConsumerPoisonReceiptState::Published | ConsumerPoisonReceiptState::Acknowledged)
    ) {
        policy.failure(
            "poison_receipt",
            "iggy.connector.poison_terminal_receipt_missing",
        );
        return Err(NeutralPoisonError::MissingTerminalReceipt);
    }
    retry_neutral_acknowledgement(policy, stop, acknowledge).await?;
    // A committed broker offset cannot be undone by a bookkeeping failure.
    if let Err(error) = store.mark_acknowledged(identity).await {
        policy.failure("poison_receipt", error.stable_code());
        tracing::warn!(
            error_code = error.stable_code(),
            "Neutral poison offset committed but receipt acknowledgement bookkeeping failed"
        );
    }
    Ok(())
}

async fn retry_neutral_acknowledgement<Ack, Fut>(
    policy: NeutralPoisonPolicy,
    stop: &mut watch::Receiver<bool>,
    mut acknowledge: Ack,
) -> std::result::Result<(), NeutralPoisonError>
where
    Ack: FnMut() -> Fut,
    Fut: Future<Output = std::result::Result<(), (&'static str, bool)>>,
{
    let mut attempt = 1;
    loop {
        match acknowledge().await {
            Ok(()) => return Ok(()),
            Err((code, retryable)) => {
                policy.failure("acknowledgement", code);
                if !retryable || !policy.retry.can_retry(attempt) {
                    tracing::error!(
                        error_code = code,
                        attempt,
                        "Neutral poison acknowledgement failed; durable receipt retained"
                    );
                    return Err(NeutralPoisonError::Acknowledgement {
                        code,
                        attempts: attempt,
                    });
                }
                let delay_ms = policy.retry.retry_delay_ms(attempt);
                if let Some(consumer) = policy.metrics_consumer {
                    runtime_consumer_metrics::record_retry(consumer, "acknowledgement");
                }
                tracing::warn!(
                    error_code = code,
                    attempt,
                    retry_delay_ms = delay_ms,
                    "Neutral poison result is durable; retrying acknowledgement only"
                );
                if wait_for_worker_retry_or_stop(Duration::from_millis(delay_ms), stop).await {
                    return Err(NeutralPoisonError::Stopped);
                }
                attempt += 1;
            }
        }
    }
}

fn neutral_identity_matches(
    consumer_group: &str,
    identity: &ConsumerPoisonIdentity,
    poison: &ContractPoison,
) -> bool {
    identity.consumer_group() == consumer_group
        && identity.delivery_id() == poison.delivery_id()
        && identity.source_stream() == poison.stream()
        && identity.source_topic() == poison.topic()
        && identity.source_partition() == poison.partition()
        && identity.source_offset() == poison.offset()
        && identity.payload() == poison.raw_payload()
        && poison.event_id.is_none()
        && poison.broker_message_id.is_none()
}

/// Returns true for an already published result, false for a newly settled
/// publication. No ACK is performed here: the owner must first satisfy its
/// own retention and terminal-result obligations.
pub async fn establish_neutral_poison_result(
    group: &ContractConsumer,
    store: &dyn ConsumerPoisonReceiptPort,
    publisher: Uuid,
    policy: NeutralPoisonPolicy,
    stop: &mut watch::Receiver<bool>,
    identity: &ConsumerPoisonIdentity,
    poison: &ContractPoison,
) -> std::result::Result<bool, NeutralPoisonError> {
    // Never claim one group's receipt and send with another group's identity.
    // Explicit semantic owner publication overrides belong to the owner path,
    // not to the neutral receipt protocol.
    if !neutral_identity_matches(&group.consumer_group, identity, poison) {
        return Err(NeutralPoisonError::Identity);
    }

    let existing = lookup_neutral_poison_receipt(store, identity, policy, stop).await?;
    if !policy.dlq_enabled && existing.is_none() {
        policy.failure("dlq_publish", &poison.stable_error_code);
        return Err(NeutralPoisonError::Disabled);
    }

    // A resumed reservation keeps the original diagnostic, even if decoder
    // classification changed between deliveries.
    let mut poison = poison.clone();
    if let Some(receipt) = existing {
        poison.stable_error_code = receipt.stable_error_code;
        poison.attempts = receipt.first_delivery_attempt_count;
    }
    let mut attempt = 1;
    loop {
        let result = store
            .reserve_and_claim(
                identity,
                &poison.stable_error_code,
                poison.attempts.max(1),
                publisher,
                Duration::from_secs(30),
            )
            .await;
        let code = match result {
            Ok(proof) => {
                proof.validate(identity, publisher).map_err(|error| {
                    policy.failure("poison_receipt", error.stable_code());
                    NeutralPoisonError::Claim
                })?;
                match proof.claim {
                    ConsumerPoisonPublishClaim::AlreadyPublished
                    | ConsumerPoisonPublishClaim::AlreadyAcknowledged => {
                        policy.dlq("already_published");
                        return Ok(true);
                    }
                    ConsumerPoisonPublishClaim::Claimed => {
                        poison.stable_error_code = proof.receipt.stable_error_code;
                        poison.attempts = proof.receipt.first_delivery_attempt_count;
                        if group.publish_poison(&poison).await.is_err() {
                            // The broker may have accepted the send. Never release or
                            // replay this claim based on an ambiguous response.
                            policy.dlq("uncertain");
                            tracing::error!(
                                "Neutral poison publication outcome uncertain; reconciliation required"
                            );
                            return Err(NeutralPoisonError::PublicationAmbiguous);
                        }
                        policy.dlq("published");
                        settle_neutral_poison_publication(store, identity, publisher, policy, stop)
                            .await?;
                        return Ok(false);
                    }
                    ConsumerPoisonPublishClaim::ReconciliationRequired => {
                        return Err(NeutralPoisonError::ReconciliationRequired);
                    }
                    ConsumerPoisonPublishClaim::Busy => "iggy.connector.poison_claim_busy",
                }
            }
            Err(error) => {
                if !error.is_retryable() {
                    policy.failure("poison_receipt", error.stable_code());
                    tracing::error!(
                        error_code = error.stable_code(),
                        "Neutral poison claim rejected"
                    );
                    return Err(NeutralPoisonError::Claim);
                }
                error.stable_code()
            }
        };
        policy.failure("poison_receipt", code);
        if !policy.retry.can_retry(attempt) {
            return Err(NeutralPoisonError::Claim);
        }
        policy.retry_receipt(code, attempt, stop).await?;
        attempt += 1;
    }
}

// After a confirmed external send, retry persistence only. Shutdown or a
// permanent receipt error leaves the source offset uncommitted.
async fn settle_neutral_poison_publication(
    store: &dyn ConsumerPoisonReceiptPort,
    identity: &ConsumerPoisonIdentity,
    publisher: Uuid,
    policy: NeutralPoisonPolicy,
    stop: &mut watch::Receiver<bool>,
) -> std::result::Result<(), NeutralPoisonError> {
    let mut attempt = 1;
    loop {
        match store.mark_published(identity, publisher).await {
            Ok(()) => return Ok(()),
            Err(error) => {
                policy.failure("poison_receipt", error.stable_code());
                if !error.is_retryable() || !policy.retry.can_retry(attempt) {
                    tracing::error!(
                        error_code = error.stable_code(),
                        attempt,
                        "Confirmed poison publication could not settle its durable receipt"
                    );
                    return Err(NeutralPoisonError::Settlement);
                }
                policy
                    .retry_receipt(error.stable_code(), attempt, stop)
                    .await?;
                attempt += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_events::ProductIndexRefreshEvent;

    struct ForeignReceipt(rustok_iggy_connector_ports::ConsumerPoisonReceipt);

    #[async_trait::async_trait]
    impl ConsumerPoisonReceiptPort for ForeignReceipt {
        async fn find(
            &self,
            _: &ConsumerPoisonIdentity,
        ) -> std::result::Result<
            rustok_iggy_connector_ports::ConsumerPoisonLookupProjection,
            rustok_iggy_connector_ports::ConsumerPoisonReceiptError,
        > {
            Ok(
                rustok_iggy_connector_ports::ConsumerPoisonLookupProjection {
                    identity: self.0.identity.clone(),
                    receipt: Some(self.0.clone()),
                },
            )
        }
        async fn reserve_and_claim(
            &self,
            _: &ConsumerPoisonIdentity,
            _: &str,
            _: u32,
            _: Uuid,
            _: Duration,
        ) -> std::result::Result<
            rustok_iggy_connector_ports::ConsumerPoisonClaimProjection,
            rustok_iggy_connector_ports::ConsumerPoisonReceiptError,
        > {
            panic!("foreign receipt must not claim")
        }
        async fn mark_published(
            &self,
            _: &ConsumerPoisonIdentity,
            _: Uuid,
        ) -> std::result::Result<(), rustok_iggy_connector_ports::ConsumerPoisonReceiptError>
        {
            panic!("foreign receipt must not publish")
        }
        async fn mark_acknowledged(
            &self,
            _: &ConsumerPoisonIdentity,
        ) -> std::result::Result<(), rustok_iggy_connector_ports::ConsumerPoisonReceiptError>
        {
            panic!("foreign receipt must not settle")
        }
    }

    #[tokio::test]
    async fn substituted_terminal_receipt_cannot_authorize_source_ack() {
        let identity = ConsumerPoisonIdentity::new(
            Uuid::from_u128(7),
            "group",
            "stream",
            "topic",
            1,
            42,
            vec![7],
        )
        .unwrap();
        let foreign = ConsumerPoisonIdentity::new(
            identity.delivery_id(),
            "other-group",
            "stream",
            "topic",
            1,
            42,
            vec![7],
        )
        .unwrap();
        let provider = ForeignReceipt(ConsumerPoisonReceipt {
            publication_id: foreign.publication_id(),
            identity: foreign,
            state: ConsumerPoisonReceiptState::Published,
            stable_error_code: "fixture.decode".into(),
            first_delivery_attempt_count: 1,
        });
        let policy = NeutralPoisonPolicy {
            retry: ConsumerRetryPolicy::new(
                &crate::RelayRetryPolicy {
                    max_attempts: 2,
                    base_backoff_ms: 100,
                    max_backoff_ms: 100,
                },
                None,
            )
            .unwrap(),
            dlq_enabled: true,
            metrics_consumer: None,
        };
        let (_stop_tx, mut stop) = watch::channel(false);
        let result = acknowledge_neutral_result(&provider, &identity, policy, &mut stop, || {
            panic!("foreign receipt must not ACK");
            #[allow(unreachable_code)]
            std::future::ready(Ok(()))
        })
        .await;
        assert_eq!(result, Err(NeutralPoisonError::Lookup));
    }

    #[tokio::test]
    async fn shutdown_during_neutral_poison_settlement_retry_is_cooperative() {
        // The connector rejects this unsupported production backend as a
        // retryable storage failure; no broker or database effect is attempted.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let store = rustok_iggy_connector::migrations::ConsumerPoisonReceiptStore::new(db);
        let identity = ConsumerPoisonIdentity::new(
            Uuid::from_u128(1),
            "fixture-group",
            "rustok",
            "domain",
            1,
            42,
            vec![0xff],
        )
        .unwrap();
        let policy = NeutralPoisonPolicy {
            retry: ConsumerRetryPolicy::new(
                &crate::RelayRetryPolicy {
                    max_attempts: 2,
                    base_backoff_ms: 100,
                    max_backoff_ms: 100,
                },
                None,
            )
            .unwrap(),
            dlq_enabled: true,
            metrics_consumer: None,
        };
        let (_stop_tx, mut stop_rx) = watch::channel(true);
        assert_eq!(
            settle_neutral_poison_publication(
                &store,
                &identity,
                Uuid::from_u128(2),
                policy,
                &mut stop_rx
            )
            .await,
            Err(NeutralPoisonError::Stopped),
        );
    }

    fn fixture() -> ConsumedContractEvent {
        // Use the existing serialized connector metadata contract, without
        // linking the connector directly into this crate's public API.
        let connector_metadata = serde_json::from_value(serde_json::json!({
            "stream": "rustok",
            "topic": "domain",
            "partition": 2,
            "offset": 42,
            "message_id": null,
            "delivery_attempt": null,
            "ack_token": "opaque-fixture-token"
        }))
        .unwrap();
        ConsumedContractEvent {
            stream: "rustok".into(),
            topic: "domain".into(),
            partition: 2,
            envelope: ContractEventEnvelope::new_with_envelope_id(
                Uuid::from_u128(1),
                Uuid::from_u128(2),
                None,
                ProductIndexRefreshEvent::LocaleRefreshRequested {
                    product_id: Uuid::from_u128(3),
                    locale: "en-US".into(),
                    source_version: 7,
                },
            )
            .unwrap(),
            connector_metadata,
            raw_payload: vec![0xff, 0x00, 0x7f],
        }
    }

    #[tokio::test]
    async fn neutral_ack_retry_respects_permanent_failure_and_cooperative_stop() {
        let policy = NeutralPoisonPolicy {
            retry: ConsumerRetryPolicy::new(
                &crate::RelayRetryPolicy {
                    max_attempts: 3,
                    base_backoff_ms: 1,
                    max_backoff_ms: 1,
                },
                None,
            )
            .unwrap(),
            dlq_enabled: true,
            metrics_consumer: None,
        };
        let (_tx, mut stop) = watch::channel(false);
        let calls = std::cell::Cell::new(0);
        let result = retry_neutral_acknowledgement(policy, &mut stop, || {
            calls.set(calls.get() + 1);
            std::future::ready(Err(("fixture.permanent", false)))
        })
        .await;
        assert_eq!(
            result,
            Err(NeutralPoisonError::Acknowledgement {
                code: "fixture.permanent",
                attempts: 1,
            })
        );
        assert_eq!(calls.get(), 1);

        let (_tx, mut stop) = watch::channel(true);
        calls.set(0);
        let result = retry_neutral_acknowledgement(policy, &mut stop, || {
            calls.set(calls.get() + 1);
            std::future::ready(Err(("fixture.retryable", true)))
        })
        .await;
        assert_eq!(result, Err(NeutralPoisonError::Stopped));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn neutral_claim_rejects_foreign_group_bytes_and_owner_publication_override() {
        let event = ContractEventDelivery(Arc::new(fixture()));
        let poison = event.semantic_poison("fixture.semantic", 1).unwrap();
        let identity = ConsumerPoisonIdentity::new(
            poison.delivery_id(),
            "fixture-group",
            poison.stream(),
            poison.topic(),
            poison.partition(),
            poison.offset(),
            poison.raw_payload().to_vec(),
        )
        .unwrap();
        assert!(neutral_identity_matches(
            "fixture-group",
            &identity,
            &poison
        ));
        assert!(!neutral_identity_matches("other-group", &identity, &poison));
        let conflicting = ConsumerPoisonIdentity::new(
            poison.delivery_id(),
            "fixture-group",
            poison.stream(),
            poison.topic(),
            poison.partition(),
            poison.offset(),
            vec![0xff],
        )
        .unwrap();
        assert!(!neutral_identity_matches(
            "fixture-group",
            &conflicting,
            &poison
        ));
        assert!(!neutral_identity_matches(
            "fixture-group",
            &identity,
            &poison.with_broker_message_id(Uuid::from_u128(9)),
        ));
    }

    #[test]
    fn semantic_and_raw_poison_keep_the_same_physical_identity_and_exact_bytes() {
        let consumed = fixture();
        let raw = ConsumedContractDecodeFailure::new(
            consumed.stream.clone(),
            consumed.topic.clone(),
            consumed.connector_metadata.clone(),
            consumed.raw_payload.clone(),
            ContractDecodeFailureKind::Deserialize,
        )
        .unwrap();
        let raw_poison = ContractDecodeFailure(raw).poison();
        let event = ContractEventDelivery(Arc::new(consumed));
        let semantic = event.semantic_poison("fixture.semantic", 3).unwrap();
        let custom_event_id = Uuid::from_u128(9);
        let custom_broker_message_id = Uuid::from_u128(10);
        let custom_semantic = event
            .semantic_poison("fixture.semantic", 3)
            .unwrap()
            .with_event_id(custom_event_id)
            .with_broker_message_id(custom_broker_message_id);
        assert_eq!(
            custom_semantic.entry("fixture-group").event_id,
            custom_event_id
        );
        assert_eq!(
            custom_semantic.entry("fixture-group").broker_message_id(),
            Some(custom_broker_message_id)
        );
        assert_eq!(event.envelope().id(), Uuid::from_u128(1));
        assert_eq!(semantic.delivery_id(), raw_poison.delivery_id());
        assert_eq!(
            event.physical_delivery_id().unwrap(),
            raw_poison.delivery_id()
        );
        assert_ne!(semantic.delivery_id(), event.envelope().id());
        assert_eq!(semantic.stream(), "rustok");
        assert_eq!(semantic.topic(), "domain");
        assert_eq!(semantic.partition(), 2);
        assert_eq!(semantic.offset(), 42);
        for poison in [&raw_poison, &semantic] {
            let entry = poison.entry("fixture-group");
            assert_eq!(entry.payload.as_slice(), &[0xff, 0x00, 0x7f]);
            assert_eq!(
                entry.broker_message_id(),
                Some(consumer_poison_publication_id(
                    poison.delivery_id(),
                    "fixture-group"
                ))
            );
            assert_ne!(
                entry.broker_message_id(),
                poison.entry("other-group").broker_message_id()
            );
            assert_eq!(entry.event_id, poison.delivery_id());
            assert_eq!(entry.source_offset(), Some(42));
            assert_eq!(entry.ack_token(), Some("opaque-fixture-token"));
        }
        assert_eq!(semantic.entry("fixture-group").error, "fixture.semantic");
        assert_eq!(semantic.entry("fixture-group").retry_count, 3);
        assert_eq!(
            raw_poison.entry("fixture-group").error,
            "iggy.contract.decode_invalid"
        );
        assert_eq!(raw_poison.entry("fixture-group").retry_count, 1);
        assert!(Arc::ptr_eq(&event.0, &event.clone().0));
        assert!(!format!("{event:?}").contains("opaque-fixture-token"));
    }

    #[test]
    fn semantic_poison_rejects_mismatched_or_missing_source_coordinates() {
        let mut consumed = fixture();
        consumed.partition = 3;
        assert!(
            ContractEventDelivery(Arc::new(consumed))
                .semantic_poison("fixture.semantic", 1)
                .is_err()
        );

        let mut consumed = fixture();
        consumed.connector_metadata.offset = None;
        assert!(
            ContractEventDelivery(Arc::new(consumed))
                .semantic_poison("fixture.semantic", 1)
                .is_err()
        );
    }
}

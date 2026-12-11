//! Contract delivery boundary for specialized host consumers.
//! The broker cursor, exact acknowledgement token and DLQ packet stay here.
//! The caller still chooses terminal results and settles durable receipts.

use std::sync::Arc;

use rustok_core::Result;
use rustok_events::ContractEventEnvelope;
use rustok_iggy::{
    ConsumedContractDecodeFailure, ConsumedContractEvent, ContractDecodeFailureKind, IggyTransport,
    PersistentContractConsumerGroup, PersistentContractDelivery,
};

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
        let publication_id = self.broker_message_id.unwrap_or_else(|| {
            rustok_iggy::consumer_poison_publication_id(self.delivery_id(), consumer_group)
        });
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
}

impl ContractConsumer {
    pub(crate) fn new(
        group: PersistentContractConsumerGroup,
        transport: Arc<IggyTransport>,
        consumer_group: String,
    ) -> Self {
        Self { group, transport, consumer_group }
    }

    pub async fn receive_delivery(&self) -> Result<Option<ContractDelivery>> {
        Ok(self.group.receive_delivery().await?.map(|delivery| match delivery {
            PersistentContractDelivery::Event(event) => {
                ContractDelivery::Event(ContractEventDelivery(Arc::from(event)))
            }
            PersistentContractDelivery::DecodeFailure(failure) => {
                ContractDelivery::DecodeFailure(Box::new(ContractDecodeFailure(*failure)))
            }
        }))
    }

    pub async fn acknowledge(&self, delivery: &ContractEventDelivery) -> Result<()> {
        self.group.acknowledge(&delivery.0).await
    }

    pub async fn acknowledge_decode_failure(&self, failure: &ContractDecodeFailure) -> Result<()> {
        self.group.acknowledge_decode_failure(&failure.0).await
    }

    /// One physical send. The caller must establish its durable publishing
    /// claim first and treat an uncertain result as requiring reconciliation.
    pub async fn publish_poison(&self, poison: &ContractPoison) -> Result<()> {
        self.transport.move_to_dlq(poison.entry(&self.consumer_group)).await
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.group.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_events::ProductIndexRefreshEvent;
    use uuid::Uuid;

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
        assert_eq!(custom_semantic.entry("fixture-group").event_id, custom_event_id);
        assert_eq!(
            custom_semantic.entry("fixture-group").broker_message_id(),
            Some(custom_broker_message_id)
        );
        assert_eq!(event.envelope().id(), Uuid::from_u128(1));
        assert_eq!(semantic.delivery_id(), raw_poison.delivery_id());
        assert_eq!(event.physical_delivery_id().unwrap(), raw_poison.delivery_id());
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
                Some(rustok_iggy::consumer_poison_publication_id(poison.delivery_id(), "fixture-group"))
            );
            assert_ne!(entry.broker_message_id(), poison.entry("other-group").broker_message_id());
            assert_eq!(entry.event_id, poison.delivery_id());
            assert_eq!(entry.source_offset(), Some(42));
            assert_eq!(entry.ack_token(), Some("opaque-fixture-token"));
        }
        assert_eq!(semantic.entry("fixture-group").error, "fixture.semantic");
        assert_eq!(semantic.entry("fixture-group").retry_count, 3);
        assert_eq!(raw_poison.entry("fixture-group").error, "iggy.contract.decode_invalid");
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

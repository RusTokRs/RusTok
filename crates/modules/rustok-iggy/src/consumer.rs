use std::sync::Arc;

use rustok_core::Result;
use rustok_events::{ContractEventPayload, EventEnvelope};
use rustok_iggy_connector::{ConsumerCursor, SubscriberMessageMetadata};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::dlq::DlqEntry;
use crate::serialization::EventSerializer;

/// Stable classification for a root-only cursor delivery that cannot become
/// a validated root event. Exact source bytes and cursor coordinates are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootDecodeFailureKind {
    Deserialize,
    SchemaValidation,
}

impl RootDecodeFailureKind {
    pub const fn stable_code(self) -> &'static str {
        match self {
            Self::Deserialize => "iggy.root.decode_invalid",
            Self::SchemaValidation => "iggy.root.schema_invalid",
        }
    }
}

/// Exact broker delivery retained when a root event cannot be decoded or
/// validated. Its derived UUID is a connector delivery identity, not a domain
/// event ID or tenant identity.
#[derive(Debug, Clone)]
pub struct ConsumedEventDecodeFailure {
    stream: String,
    topic: String,
    partition: u32,
    source_offset: u64,
    connector_metadata: SubscriberMessageMetadata,
    raw_payload: Vec<u8>,
    kind: RootDecodeFailureKind,
}

impl ConsumedEventDecodeFailure {
    pub fn new(
        stream: String,
        topic: String,
        connector_metadata: SubscriberMessageMetadata,
        raw_payload: Vec<u8>,
        kind: RootDecodeFailureKind,
    ) -> Result<Self> {
        let source_offset = connector_metadata.offset.ok_or_else(|| {
            rustok_core::Error::External(
                "Undecodable root delivery has no connector offset".to_string(),
            )
        })?;
        let failure = Self {
            partition: connector_metadata.partition,
            source_offset,
            stream,
            topic,
            connector_metadata,
            raw_payload,
            kind,
        };
        failure.validate_connector_metadata()?;
        Ok(failure)
    }

    pub fn stream(&self) -> &str {
        &self.stream
    }

    pub fn topic(&self) -> &str {
        &self.topic
    }

    pub const fn partition(&self) -> u32 {
        self.partition
    }

    pub const fn offset(&self) -> u64 {
        self.source_offset
    }

    pub const fn kind(&self) -> RootDecodeFailureKind {
        self.kind
    }

    pub const fn stable_error_code(&self) -> &'static str {
        self.kind.stable_code()
    }

    pub fn connector_metadata(&self) -> &SubscriberMessageMetadata {
        &self.connector_metadata
    }

    pub fn ack_token(&self) -> Option<&str> {
        self.connector_metadata.ack_token.as_deref()
    }

    pub fn raw_payload(&self) -> &[u8] {
        &self.raw_payload
    }

    pub fn validate_connector_metadata(&self) -> Result<()> {
        if self.connector_metadata.stream != self.stream
            || self.connector_metadata.topic != self.topic
            || self.connector_metadata.partition != self.partition
            || self.connector_metadata.offset != Some(self.source_offset)
        {
            return Err(rustok_core::Error::External(format!(
                "Undecodable root delivery connector metadata mismatch: expected {}/{}/{}/{} got {}/{}/{}/{:?}",
                self.stream,
                self.topic,
                self.partition,
                self.source_offset,
                self.connector_metadata.stream,
                self.connector_metadata.topic,
                self.connector_metadata.partition,
                self.connector_metadata.offset
            )));
        }
        Ok(())
    }

    /// Stable RFC 9562 UUIDv8 derived only from immutable source coordinates
    /// and exact bytes. Classification, retry count, time and process identity
    /// do not change the delivery identity.
    pub fn delivery_id(&self) -> Uuid {
        let mut hasher = Sha256::new();
        hash_part(
            &mut hasher,
            crate::contract_decode_failure::CONTRACT_DECODE_FAILURE_ID_DOMAIN,
        );
        hash_part(&mut hasher, self.stream.as_bytes());
        hash_part(&mut hasher, self.topic.as_bytes());
        hash_part(&mut hasher, &self.partition.to_be_bytes());
        hash_part(&mut hasher, &self.source_offset.to_be_bytes());
        hash_part(&mut hasher, &self.raw_payload);
        let digest = hasher.finalize();
        let mut bytes = [0_u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x80;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Uuid::from_bytes(bytes)
    }

    /// Builds a lossless DLQ entry without inventing decoded event facts.
    pub fn to_dlq_entry(&self, retry_count: u32) -> DlqEntry {
        let delivery_id = self.delivery_id();
        DlqEntry::new(
            delivery_id,
            self.topic.clone(),
            self.raw_payload.clone(),
            self.stable_error_code(),
            retry_count,
        )
        .with_connector_metadata(self.connector_metadata.clone())
        .with_broker_message_id(delivery_id)
    }
}

fn hash_part(hasher: &mut Sha256, bytes: &[u8]) {
    let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    hasher.update(length.to_be_bytes());
    hasher.update(bytes);
}

/// Typed result of a persistent root cursor read. Decode failures retain the
/// exact source delivery and are never acknowledged automatically.
#[derive(Debug, Clone)]
pub enum PersistentEventDelivery {
    Event(Box<ConsumedEvent>),
    DecodeFailure(Box<ConsumedEventDecodeFailure>),
}

#[derive(Debug, Clone)]
pub struct ConsumedEvent {
    pub stream: String,
    pub topic: String,
    pub partition: u32,
    pub envelope: EventEnvelope,
    pub connector_metadata: SubscriberMessageMetadata,
}

/// One persistent external consumer-group cursor.
///
/// The broker cursor is retained across receive and acknowledgement. This is
/// the only root-event transport API suitable for result-first processing: an
/// event is not acknowledged until its owner has durably persisted the terminal
/// result. Per-partition subscribers that opened a different cursor to
/// acknowledge a delivery are intentionally not supported.
pub struct PersistentConsumerGroup {
    stream: String,
    topic: String,
    serializer: Arc<dyn EventSerializer>,
    cursor: Mutex<Box<dyn ConsumerCursor>>,
}

impl PersistentConsumerGroup {
    pub(crate) fn new(
        stream: String,
        topic: String,
        serializer: Arc<dyn EventSerializer>,
        cursor: Box<dyn ConsumerCursor>,
    ) -> Self {
        Self {
            stream,
            topic,
            serializer,
            cursor: Mutex::new(cursor),
        }
    }

    /// Leaves the broker group without acknowledging the outstanding delivery.
    pub async fn shutdown(&self) -> Result<()> {
        self.cursor
            .lock()
            .await
            .shutdown()
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }

    /// Receives one root event without committing the broker offset.
    ///
    /// This compatibility path returns a bounded error for poison messages.
    /// Use [`Self::receive_delivery`] from the first read when the owner must
    /// retain exact bytes and route an undecodable delivery to a durable result.
    pub async fn receive(&self) -> Result<Option<ConsumedEvent>> {
        match self.receive_delivery().await? {
            Some(PersistentEventDelivery::Event(consumed)) => Ok(Some(*consumed)),
            Some(PersistentEventDelivery::DecodeFailure(failure)) => {
                Err(rustok_core::Error::Validation(format!(
                    "Persistent root event delivery rejected [{}]",
                    failure.stable_error_code()
                )))
            }
            None => Ok(None),
        }
    }

    /// Receives a validated root event or an exact-byte decode failure without
    /// committing the source offset. A valid sealed contract is refused and
    /// must be consumed through [`PersistentContractConsumerGroup`].
    pub async fn receive_delivery(&self) -> Result<Option<PersistentEventDelivery>> {
        let message = self
            .cursor
            .lock()
            .await
            .receive()
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))?;
        let Some(message) = message else {
            return Ok(None);
        };
        self.validate_cursor_metadata(&message.metadata)?;

        let raw_payload = message.payload;
        let connector_metadata = message.metadata;
        let envelope = match self.serializer.deserialize(&raw_payload) {
            Ok(envelope) => envelope,
            Err(error) => {
                // A root-only cursor must not classify a valid sealed family as
                // poison. Detect that wire contract before returning a raw
                // decode failure; its owner must use the contract cursor.
                if let Ok(contract) = self.serializer.deserialize_contract(&raw_payload) {
                    if contract.validate_registered_schema().is_ok()
                        && !matches!(contract.payload(), Ok(ContractEventPayload::Root(_)))
                    {
                        return Err(rustok_core::Error::Validation(
                            "sealed contract events require PersistentContractConsumerGroup"
                                .to_string(),
                        ));
                    }
                }
                let kind = if matches!(error, rustok_core::Error::Validation(_)) {
                    RootDecodeFailureKind::SchemaValidation
                } else {
                    RootDecodeFailureKind::Deserialize
                };
                return Ok(Some(PersistentEventDelivery::DecodeFailure(Box::new(
                    ConsumedEventDecodeFailure::new(
                        self.stream.clone(),
                        self.topic.clone(),
                        connector_metadata,
                        raw_payload,
                        kind,
                    )?,
                ))));
            }
        };
        Ok(Some(PersistentEventDelivery::Event(Box::new(
            ConsumedEvent {
                stream: self.stream.clone(),
                topic: self.topic.clone(),
                partition: connector_metadata.partition,
                envelope,
                connector_metadata,
            },
        ))))
    }

    /// Commits the offset for the exact validated event returned by [`Self::receive`].
    pub async fn acknowledge(&self, consumed: &ConsumedEvent) -> Result<()> {
        consumed.validate_connector_metadata()?;
        self.acknowledge_metadata(
            &consumed.stream,
            &consumed.topic,
            consumed.partition,
            &consumed.connector_metadata,
            "Consumed root event",
        )
        .await
    }

    /// Commits an undecodable delivery only after owner code has established
    /// its terminal durable result. This method never publishes or chooses DLQ policy.
    pub async fn acknowledge_decode_failure(
        &self,
        consumed: &ConsumedEventDecodeFailure,
    ) -> Result<()> {
        consumed.validate_connector_metadata()?;
        self.acknowledge_metadata(
            consumed.stream(),
            consumed.topic(),
            consumed.partition(),
            consumed.connector_metadata(),
            "Undecodable root event",
        )
        .await
    }

    fn validate_cursor_metadata(&self, metadata: &SubscriberMessageMetadata) -> Result<()> {
        if metadata.stream != self.stream || metadata.topic != self.topic {
            return Err(rustok_core::Error::External(format!(
                "Persistent consumer cursor returned metadata for {}/{} instead of {}/{}",
                metadata.stream, metadata.topic, self.stream, self.topic
            )));
        }
        Ok(())
    }

    async fn acknowledge_metadata(
        &self,
        stream: &str,
        topic: &str,
        partition: u32,
        metadata: &SubscriberMessageMetadata,
        subject: &str,
    ) -> Result<()> {
        if stream != self.stream
            || topic != self.topic
            || metadata.stream != stream
            || metadata.topic != topic
            || metadata.partition != partition
        {
            return Err(rustok_core::Error::External(format!(
                "{subject} does not belong to this persistent consumer group"
            )));
        }
        let ack_token = metadata.ack_token.as_deref().ok_or_else(|| {
            rustok_core::Error::External(format!("{subject} has no connector ack token"))
        })?;
        self.cursor
            .lock()
            .await
            .acknowledge(ack_token)
            .await
            .map_err(|error| rustok_core::Error::External(error.to_string()))
    }
}

impl ConsumedEvent {
    /// Returns the connector-owned offset when the backend exposed one.
    pub fn offset(&self) -> Option<u64> {
        self.connector_metadata.offset
    }

    /// Validates that connector metadata belongs to the consumed stream/topic/partition.
    ///
    /// Real SDK ack implementations commit offsets by opaque connector token. This
    /// guard prevents transport code from acknowledging a token captured from a
    /// different backend cursor after DLQ/replay movement or manual tests mutate
    /// metadata.
    pub fn validate_connector_metadata(&self) -> Result<()> {
        if self.connector_metadata.stream != self.stream
            || self.connector_metadata.topic != self.topic
            || self.connector_metadata.partition != self.partition
        {
            return Err(rustok_core::Error::External(format!(
                "Consumed event {} connector metadata mismatch: expected {}/{}/{} got {}/{}/{}",
                self.envelope.id,
                self.stream,
                self.topic,
                self.partition,
                self.connector_metadata.stream,
                self.connector_metadata.topic,
                self.connector_metadata.partition
            )));
        }
        Ok(())
    }

    /// Returns the opaque connector acknowledgement token when one is available.
    pub fn ack_token(&self) -> Option<&str> {
        self.connector_metadata.ack_token.as_deref()
    }

    /// Builds a DLQ entry preserving the connector metadata observed at consume time.
    pub fn into_dlq_entry(
        self,
        payload: Vec<u8>,
        error: impl Into<String>,
        retry_count: u32,
    ) -> crate::dlq::DlqEntry {
        crate::dlq::DlqEntry::new(self.envelope.id, self.topic, payload, error, retry_count)
            .with_connector_metadata(self.connector_metadata)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex as StdMutex};

    use async_trait::async_trait;
    use rustok_events::DomainEvent;
    use rustok_iggy_connector::{ConnectorError, SubscriberMessage};
    use uuid::Uuid;

    use super::*;
    use crate::serialization::JsonSerializer;

    #[tokio::test]
    async fn persistent_consumer_uses_one_cursor_for_receive_and_acknowledgement() {
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            Some(Uuid::new_v4()),
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: "post".to_string(),
                author_id: None,
            },
        );
        let serializer = JsonSerializer;
        let payload = serializer.serialize(&envelope).expect("serialize event");
        let acknowledged = Arc::new(StdMutex::new(Vec::new()));
        let cursor = FakeCursor {
            messages: VecDeque::from([SubscriberMessage::new(
                payload,
                SubscriberMessageMetadata::new("rustok", "domain", 1)
                    .with_offset(42)
                    .with_ack_token("ack-42"),
            )]),
            acknowledged: Arc::clone(&acknowledged),
            pending: None,
        };
        let consumer = PersistentConsumerGroup::new(
            "rustok".to_string(),
            "domain".to_string(),
            Arc::new(serializer),
            Box::new(cursor),
        );

        let consumed = consumer
            .receive()
            .await
            .expect("receive event")
            .expect("one event");
        assert_eq!(consumed.envelope.id, envelope.id);
        assert_eq!(consumed.offset(), Some(42));
        consumer
            .acknowledge(&consumed)
            .await
            .expect("acknowledge exact delivery");

        assert_eq!(
            acknowledged.lock().expect("ack lock").as_slice(),
            ["ack-42"]
        );
    }

    #[tokio::test]
    async fn persistent_root_consumer_retains_exact_poison_bytes_until_terminal_ack() {
        let raw_payload = vec![0xff, 0x00, 0x7f];
        let acknowledged = Arc::new(StdMutex::new(Vec::new()));
        let cursor = FakeCursor {
            messages: VecDeque::from([SubscriberMessage::new(
                raw_payload.clone(),
                SubscriberMessageMetadata::new("rustok", "domain", 2)
                    .with_offset(42)
                    .with_ack_token("ack-42"),
            )]),
            acknowledged: Arc::clone(&acknowledged),
            pending: None,
        };
        let consumer = PersistentConsumerGroup::new(
            "rustok".to_string(),
            "domain".to_string(),
            Arc::new(JsonSerializer),
            Box::new(cursor),
        );

        let delivery = consumer
            .receive_delivery()
            .await
            .expect("receive raw root delivery")
            .expect("one delivery");
        let PersistentEventDelivery::DecodeFailure(failure) = delivery else {
            panic!("invalid bytes must remain a typed decode failure");
        };
        assert_eq!(failure.kind(), RootDecodeFailureKind::Deserialize);
        assert_eq!(failure.offset(), 42);
        assert_eq!(failure.raw_payload(), raw_payload);
        assert_eq!(failure.delivery_id().as_bytes()[6] >> 4, 8);
        let contract_failure = crate::contract_decode_failure::ConsumedContractDecodeFailure::new(
            "rustok".to_string(),
            "domain".to_string(),
            SubscriberMessageMetadata::new("rustok", "domain", 2)
                .with_offset(42)
                .with_ack_token("ack-42"),
            raw_payload.clone(),
            crate::contract_decode_failure::ContractDecodeFailureKind::Deserialize,
        )
        .expect("construct equivalent contract failure");
        assert_eq!(
            failure.delivery_id(),
            contract_failure.delivery_id(),
            "root and contract readers must share one identity for the same broker delivery"
        );

        let dlq = failure.to_dlq_entry(0);
        assert_eq!(dlq.payload, raw_payload);
        assert_eq!(dlq.broker_message_id(), Some(failure.delivery_id()));
        assert_eq!(dlq.error, "iggy.root.decode_invalid");

        consumer
            .acknowledge_decode_failure(&failure)
            .await
            .expect("ack exact cursor only after owner terminal result");
        assert_eq!(
            acknowledged.lock().expect("ack lock").as_slice(),
            ["ack-42"]
        );
        assert!(
            consumer.receive_delivery().await.unwrap().is_none(),
            "acknowledged poison delivery must release the cursor"
        );
    }

    #[tokio::test]
    async fn persistent_root_consumer_classifies_registered_schema_failures_separately() {
        let mut envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: "post".to_string(),
                author_id: None,
            },
        );
        envelope.event_type = "unregistered.root.event".to_string();
        let raw_payload = serde_json::to_vec(&envelope).expect("serialize invalid root envelope");
        let cursor = FakeCursor {
            messages: VecDeque::from([SubscriberMessage::new(
                raw_payload.clone(),
                SubscriberMessageMetadata::new("rustok", "domain", 2)
                    .with_offset(44)
                    .with_ack_token("ack-44"),
            )]),
            acknowledged: Arc::new(StdMutex::new(Vec::new())),
            pending: None,
        };
        let consumer = PersistentConsumerGroup::new(
            "rustok".to_string(),
            "domain".to_string(),
            Arc::new(JsonSerializer),
            Box::new(cursor),
        );

        let Some(PersistentEventDelivery::DecodeFailure(failure)) = consumer
            .receive_delivery()
            .await
            .expect("schema-invalid root delivery remains typed")
        else {
            panic!("invalid registered schema must be a decode failure");
        };
        assert_eq!(failure.kind(), RootDecodeFailureKind::SchemaValidation);
        assert_eq!(failure.stable_error_code(), "iggy.root.schema_invalid");
        assert_eq!(failure.raw_payload(), raw_payload);
    }

    #[tokio::test]
    async fn persistent_root_consumer_refuses_valid_sealed_contracts_without_poison_classification()
    {
        use rustok_events::{ContractEventEnvelope, InventoryReservationEvent};

        let envelope = ContractEventEnvelope::new(
            Uuid::new_v4(),
            None,
            InventoryReservationEvent::Changed {
                product_id: Uuid::new_v4(),
                variant_id: Uuid::new_v4(),
            },
        )
        .unwrap();
        let payload = JsonSerializer
            .serialize_contract(&envelope)
            .expect("serialize sealed contract");
        let acknowledged = Arc::new(StdMutex::new(Vec::new()));
        let cursor = FakeCursor {
            messages: VecDeque::from([SubscriberMessage::new(
                payload,
                SubscriberMessageMetadata::new("rustok", "domain", 2)
                    .with_offset(43)
                    .with_ack_token("ack-43"),
            )]),
            acknowledged: Arc::clone(&acknowledged),
            pending: None,
        };
        let consumer = PersistentConsumerGroup::new(
            "rustok".to_string(),
            "domain".to_string(),
            Arc::new(JsonSerializer),
            Box::new(cursor),
        );

        let error = consumer
            .receive_delivery()
            .await
            .expect_err("root-only consumer must refuse a sealed family");
        assert!(
            error
                .to_string()
                .contains("PersistentContractConsumerGroup")
        );
        assert!(acknowledged.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn persistent_consumer_rejects_metadata_from_another_cursor() {
        let envelope = EventEnvelope::new(
            Uuid::new_v4(),
            None,
            DomainEvent::NodeCreated {
                node_id: Uuid::new_v4(),
                kind: "post".to_string(),
                author_id: None,
            },
        );
        let serializer = JsonSerializer;
        let payload = serializer.serialize(&envelope).expect("serialize event");
        let cursor = FakeCursor {
            messages: VecDeque::from([SubscriberMessage::new(
                payload,
                SubscriberMessageMetadata::new("rustok", "other", 1)
                    .with_offset(42)
                    .with_ack_token("ack-42"),
            )]),
            acknowledged: Arc::new(StdMutex::new(Vec::new())),
            pending: None,
        };
        let consumer = PersistentConsumerGroup::new(
            "rustok".to_string(),
            "domain".to_string(),
            Arc::new(serializer),
            Box::new(cursor),
        );

        assert!(consumer.receive().await.is_err());
    }

    struct FakeCursor {
        messages: VecDeque<SubscriberMessage>,
        acknowledged: Arc<StdMutex<Vec<String>>>,
        pending: Option<String>,
    }

    #[async_trait]
    impl ConsumerCursor for FakeCursor {
        async fn shutdown(&mut self) -> std::result::Result<(), ConnectorError> {
            self.pending = None;
            self.messages.clear();
            Ok(())
        }

        async fn receive(
            &mut self,
        ) -> std::result::Result<Option<SubscriberMessage>, ConnectorError> {
            if self.pending.is_some() {
                return Err(ConnectorError::Receive(
                    "acknowledge the outstanding delivery before receiving another".to_string(),
                ));
            }
            let message = self.messages.pop_front();
            if let Some(message) = &message {
                self.pending = message.metadata.ack_token.clone();
            }
            Ok(message)
        }

        async fn acknowledge(
            &mut self,
            ack_token: &str,
        ) -> std::result::Result<(), ConnectorError> {
            if self.pending.as_deref() != Some(ack_token) {
                return Err(ConnectorError::Config(
                    "ack token does not match the outstanding delivery".to_string(),
                ));
            }
            self.pending = None;
            self.acknowledged
                .lock()
                .expect("ack lock")
                .push(ack_token.to_string());
            Ok(())
        }
    }
}

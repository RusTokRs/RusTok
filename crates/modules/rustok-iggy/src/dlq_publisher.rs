use rustok_iggy_connector::{BrokerSession, ConnectorError};
use thiserror::Error;
use uuid::Uuid;

use crate::config::IggyConfig;
use crate::dlq::DlqEntry;

#[derive(Debug, Error)]
pub(crate) enum DlqPublisherError {
    #[error("Iggy DLQ publisher configuration is invalid: {0}")]
    Configuration(String),
    #[error("Iggy DLQ publisher could not connect: {0}")]
    Connection(String),
    #[error("Iggy DLQ publication failed: {0}")]
    Publish(String),
}

impl DlqPublisherError {
    pub(crate) const fn stable_code(&self) -> &'static str {
        match self {
            Self::Configuration(_) => "iggy.dlq_publisher.configuration_invalid",
            Self::Connection(_) => "iggy.dlq_publisher.connection_unavailable",
            Self::Publish(_) => "iggy.dlq_publisher.publish_failed",
        }
    }
}

/// Lazily connected SDK publisher for DLQ entries that carry an explicit broker message ID.
///
/// It is owned by `IggyTransport`, connects to the same configured broker process, and does
/// not create or supervise another transport. Keep the existing dedicated path
/// for its deployed poison-receipt partition routing and message identity.
pub(crate) struct IggyDlqPublisher {
    session: BrokerSession,
    stream: String,
    partitions: u32,
}

impl IggyDlqPublisher {
    pub(crate) async fn connect(config: &IggyConfig) -> Result<Self, DlqPublisherError> {
        if config.topology.domain_partitions == 0 {
            return Err(DlqPublisherError::Configuration(
                "topic partition count must be positive".to_string(),
            ));
        }
        if config.topology.replication_factor == 0 {
            return Err(DlqPublisherError::Configuration(
                "topic replication factor must be positive".to_string(),
            ));
        }

        let session =
            BrokerSession::connect(&config.into())
                .await
                .map_err(|error| match error {
                    ConnectorError::Config(detail) => DlqPublisherError::Configuration(detail),
                    other => DlqPublisherError::Connection(other.to_string()),
                })?;
        Ok(Self {
            session,
            stream: config.topology.stream_name.clone(),
            partitions: config.topology.domain_partitions,
        })
    }

    pub(crate) async fn publish(&self, entry: &DlqEntry) -> Result<(), DlqPublisherError> {
        let message_id = entry.broker_message_id().ok_or_else(|| {
            DlqPublisherError::Configuration(
                "deterministic DLQ broker message ID is required".to_string(),
            )
        })?;
        if message_id.is_nil() {
            return Err(DlqPublisherError::Configuration(
                "deterministic DLQ broker message ID must not be nil".to_string(),
            ));
        }
        if entry.payload.is_empty() {
            return Err(DlqPublisherError::Configuration(
                "DLQ payload must not be empty".to_string(),
            ));
        }

        let partition = partition_for_message_id(message_id, self.partitions).ok_or_else(|| {
            DlqPublisherError::Configuration("DLQ partition count must be positive".into())
        })?;
        self.session
            .publish_to_partition(
                &self.stream,
                "dlq",
                partition,
                self.partitions,
                message_id,
                entry.payload.clone(),
            )
            .await
            .map_err(|error| DlqPublisherError::Publish(error.to_string()))?;

        tracing::warn!(
            event_id = %entry.event_id,
            broker_message_id = %message_id,
            original_topic = %entry.original_topic,
            error = %entry.error,
            retry_count = entry.retry_count,
            source_offset = ?entry.source_offset(),
            dlq_stream = %self.stream,
            dlq_topic = "dlq",
            partition,
            "Published event to the dead letter queue with a deterministic Iggy message ID"
        );
        Ok(())
    }
}

// Separate deployed poison-DLQ routing contract: UUID numeric modulo,
// one-based connector number. Do not replace with tenant-key hashing.
fn partition_for_message_id(message_id: Uuid, partitions: u32) -> Option<u32> {
    if partitions == 0 {
        return None;
    }
    Some((message_id.as_u128() % u128::from(partitions)) as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_partition_is_stable_and_one_based() {
        let message_id = Uuid::from_u128(42);
        let first = partition_for_message_id(message_id, 8);
        let second = partition_for_message_id(message_id, 8);
        assert_eq!(first, second);
        assert_eq!(first, Some(3));
        assert_eq!(partition_for_message_id(Uuid::from_u128(42), 7), Some(1));
        assert_eq!(
            partition_for_message_id(Uuid::from_u128(u128::MAX), 8),
            Some(8)
        );
        assert_eq!(partition_for_message_id(message_id, 0), None);
    }

    #[test]
    fn deterministic_partition_changes_only_with_id_or_partition_count() {
        let first = partition_for_message_id(Uuid::from_u128(42), 8);
        let different_id = partition_for_message_id(Uuid::from_u128(43), 8);
        let different_count = partition_for_message_id(Uuid::from_u128(42), 7);
        assert_ne!(first, different_id);
        assert_ne!(first, different_count);
    }
}

use iggy::prelude::{
    CommitPolicy, Consumer, ConsumerKind, ConsumerOffsetClient, DirectConfig, Identifier,
    IggyClient, IggyMessage, MessageClient, Partitioning, PollOptions, PollingStrategy,
    TopicClient,
};
use uuid::Uuid;

use super::{
    BundledConnector, ConnectorConfig, ConnectorError, ConnectorMode, ExternalConnector,
    broker_partition_id, connector_partition_number,
};

/// A dedicated connection to an already-running broker.
pub struct BrokerSession {
    client: IggyClient,
}

impl BrokerSession {
    pub async fn connect(config: &ConnectorConfig) -> Result<Self, ConnectorError> {
        let mut external = config.external.clone();
        if config.mode == ConnectorMode::Bundled {
            external.addresses = vec![BundledConnector::bundled_address(config)?];
        }
        let client = ExternalConnector::create_and_connect(&external).await?;
        Ok(Self { client })
    }

    pub fn topic_reader(
        &self,
        stream: &str,
        topic: &str,
        consumer: &str,
    ) -> Result<BrokerTopicReader<'_>, ConnectorError> {
        Ok(BrokerTopicReader {
            client: &self.client,
            stream: identifier(stream)?,
            topic: identifier(topic)?,
            consumer: identifier(consumer)?,
        })
    }

    /// Sends a single caller-identified message to an explicit connector partition.
    pub async fn publish_to_partition(
        &self,
        stream: &str,
        topic: &str,
        partition: u32,
        partitions: u32,
        message_id: Uuid,
        payload: Vec<u8>,
    ) -> Result<(), ConnectorError> {
        let broker_partition = broker_partition_id(partition)
            .filter(|index| *index < partitions)
            .ok_or_else(|| ConnectorError::Config("invalid publication partition".into()))?;
        if message_id.is_nil() || payload.is_empty() {
            return Err(ConnectorError::Config(
                "publication requires a non-nil message ID and payload".into(),
            ));
        }

        let producer = self
            .client
            .producer(stream, topic)?
            .direct(DirectConfig::builder().batch_length(1).build())
            .partitioning(Partitioning::partition_id(broker_partition))
            .do_not_create_stream_if_not_exists()
            .do_not_create_topic_if_not_exists()
            .build();
        producer.init().await?;
        let message = IggyMessage::builder()
            .id(message_id.as_u128())
            .payload(payload.into())
            .build()?;
        producer.send(vec![message]).await?;
        Ok(())
    }
}

pub struct BrokerTopicReader<'a> {
    client: &'a IggyClient,
    stream: Identifier,
    topic: Identifier,
    consumer: Identifier,
}

impl BrokerTopicReader<'_> {
    /// Reads an existing group checkpoint for each partition without joining the group.
    pub async fn group_positions(
        &self,
    ) -> Result<Option<Vec<BrokerPartitionPosition>>, ConnectorError> {
        let Some(topic) = self.client.get_topic(&self.stream, &self.topic).await? else {
            return Ok(None);
        };
        let consumer = Consumer {
            kind: ConsumerKind::ConsumerGroup,
            id: self.consumer.clone(),
        };
        let mut positions = Vec::with_capacity(topic.partitions.len());
        for partition in topic.partitions {
            let number = connector_partition_number(partition.id).ok_or_else(|| {
                ConnectorError::Receive("invalid Iggy broker partition ID".into())
            })?;
            let offset = self
                .client
                .get_consumer_offset(&consumer, &self.stream, &self.topic, Some(partition.id))
                .await?;
            let high_watermark = offset
                .as_ref()
                .map_or(partition.current_offset, |position| {
                    position.current_offset.max(partition.current_offset)
                });
            positions.push(BrokerPartitionPosition {
                partition: number,
                stored_offset: offset.map(|position| position.stored_offset),
                high_watermark,
                messages_count: partition.messages_count,
            });
        }
        positions.sort_by_key(|position| position.partition);
        Ok(Some(positions))
    }

    /// Polls from an explicit offset with auto_commit = false.
    pub async fn poll_at(
        &self,
        partition: u32,
        offset: u64,
        count: u32,
    ) -> Result<Vec<BrokerMessage>, ConnectorError> {
        let partition = broker_partition_id(partition)
            .ok_or_else(|| ConnectorError::Receive("invalid connector partition number".into()))?;
        let consumer = Consumer {
            kind: ConsumerKind::Consumer,
            id: self.consumer.clone(),
        };
        let polled = self
            .client
            .poll_messages(
                &self.stream,
                &self.topic,
                partition,
                &consumer,
                &PollingStrategy::offset(offset),
                PollOptions {
                    count,
                    commit: CommitPolicy::Manual,
                    ..Default::default()
                },
            )
            .await?;
        if polled.partition_id != partition
            || polled.count as usize != polled.messages.len()
            || polled.count > count
        {
            return Err(ConnectorError::Receive("invalid Iggy poll response".into()));
        }
        Ok(polled
            .messages
            .into_iter()
            .map(|message| BrokerMessage {
                offset: message.header.offset,
                id: Uuid::from_u128(message.header.id),
                payload: message.payload.to_vec(),
            })
            .collect())
    }
}

pub struct BrokerPartitionPosition {
    pub partition: u32,
    pub stored_offset: Option<u64>,
    pub high_watermark: u64,
    pub messages_count: u64,
}

pub struct BrokerMessage {
    pub offset: u64,
    pub id: Uuid,
    pub payload: Vec<u8>,
}

fn identifier(value: &str) -> Result<Identifier, ConnectorError> {
    value
        .to_owned()
        .try_into()
        .map_err(|error| ConnectorError::Config(format!("invalid Iggy identifier: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bundled_read_only_session_rejects_mismatched_address_before_connection() {
        let config = ConnectorConfig {
            mode: ConnectorMode::Bundled,
            bundled: crate::BundledConnectorConfig {
                tcp_port: 18090,
                ..Default::default()
            },
            external: crate::ExternalConnectorConfig {
                addresses: vec!["127.0.0.1:18091".into()],
                ..Default::default()
            },
            ..Default::default()
        };
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            BrokerSession::connect(&config),
        )
        .await
        .expect("configuration must fail before opening a broker connection");
        assert!(matches!(result, Err(ConnectorError::Config(_))));
    }
}

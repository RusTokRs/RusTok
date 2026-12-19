use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::TopicIncarnation;
#[cfg(feature = "iggy")]
pub(super) use sdk::stored_offset;

/// Saved high-water boundary for one paused consumer group. Partition numbers
/// are one-based. A partition with no messages has no offset to initialize.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsumerGroupBoundary {
    stream: String,
    topic: String,
    group: String,
    group_id: u32,
    incarnation: TopicIncarnation,
    offsets: BTreeMap<u32, Option<u64>>,
    partition_incarnations: BTreeMap<u32, u64>,
}

impl ConsumerGroupBoundary {
    pub fn stream(&self) -> &str {
        &self.stream
    }

    pub fn topic(&self) -> &str {
        &self.topic
    }

    pub fn group_name(&self) -> &str {
        &self.group
    }

    pub fn group_id(&self) -> u32 {
        self.group_id
    }

    pub fn offsets(&self) -> &BTreeMap<u32, Option<u64>> {
        &self.offsets
    }

    /// Compare physical identity independently of advancing group offsets.
    pub fn same_incarnation(&self, other: &Self) -> bool {
        self.stream == other.stream
            && self.topic == other.topic
            && self.group == other.group
            && self.group_id == other.group_id
            && self.incarnation == other.incarnation
            && self.partition_incarnations == other.partition_incarnations
            && self.offsets.keys().eq(other.offsets.keys())
    }
}

#[cfg(feature = "iggy")]
mod sdk {
    use std::{collections::BTreeMap, time::Duration};

    use iggy::prelude::{
        CommitPolicy, Consumer, ConsumerGroupClient, ConsumerKind, ConsumerOffsetClient,
        Identifier, IggyClient, MessageClient, PollOptions, PollingStrategy,
    };

    use super::ConsumerGroupBoundary;
    use crate::{
        ConnectorError, ExternalConnector, broker_partition_id, connector_partition_number,
    };

    #[derive(Clone, Copy)]
    enum Observation {
        Paused,
        Running,
        Drain,
        PausedDrain,
    }

    impl ExternalConnector {
        pub(crate) async fn list_admitted_groups(
            &self,
            stream: &str,
            topic: &str,
        ) -> Result<BTreeMap<String, u32>, ConnectorError> {
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            let expected = self
                .admitted_topics
                .read()
                .await
                .get(&(stream.to_owned(), topic.to_owned()))
                .cloned()
                .ok_or_else(|| {
                    ConnectorError::Topology("Iggy drain topic has not been admitted".into())
                })?;
            let partitions = *self.partitions.read().await;
            if Self::observe_topic(client, stream, topic, partitions).await? != expected {
                return Err(ConnectorError::Topology(
                    "Iggy drain topic incarnation changed".into(),
                ));
            }
            let topic_id = Identifier::numeric(expected.id)
                .map_err(|error| ConnectorError::Config(error.to_string()))?;
            let groups = client
                .get_consumer_groups(&identifier(stream)?, &topic_id)
                .await
                .map_err(|error| ConnectorError::Receive(error.to_string()))?;
            let expected_count = groups.len();
            let inventory: BTreeMap<_, _> = groups
                .into_iter()
                .map(|group| (group.name, group.id))
                .collect();
            if inventory.len() != expected_count
                || Self::observe_topic(client, stream, topic, partitions).await? != expected
            {
                return Err(ConnectorError::Topology(
                    "Iggy drain inventory changed during observation".into(),
                ));
            }
            Ok(inventory)
        }

        /// Installation-only observation: the dedicated topic must have
        /// never advanced and every existing group must be pristine and idle.
        /// In particular an empty group list is not evidence of an empty topic.
        pub async fn inspect_pristine_group_inventory(
            &self,
            stream: &str,
            topic: &str,
        ) -> Result<BTreeMap<String, u32>, ConnectorError> {
            self.verify_pristine_topic(stream, topic).await?;
            let inventory = self.list_admitted_groups(stream, topic).await?;
            for (group, &id) in &inventory {
                let boundary = self
                    .verify_paused_drain_boundary(stream, topic, group)
                    .await?;
                if boundary.group_id != id
                    || boundary.offsets.is_empty()
                    || boundary.offsets.values().any(Option::is_some)
                {
                    return Err(ConnectorError::Topology(
                        "Iggy installation group is not pristine".into(),
                    ));
                }
            }
            self.verify_pristine_topic(stream, topic).await?;
            if self.list_admitted_groups(stream, topic).await? != inventory {
                return Err(ConnectorError::Topology(
                    "Iggy installation group inventory changed".into(),
                ));
            }
            Ok(inventory)
        }

        async fn verify_pristine_topic(
            &self,
            stream: &str,
            topic: &str,
        ) -> Result<(), ConnectorError> {
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            let expected = self
                .admitted_topics
                .read()
                .await
                .get(&(stream.to_owned(), topic.to_owned()))
                .cloned()
                .ok_or_else(|| {
                    ConnectorError::Topology("Iggy installation topic not admitted".into())
                })?;
            let partitions = *self.partitions.read().await;
            let (observed, details) =
                Self::observe_topic_details(client, stream, topic, partitions).await?;
            if observed != expected
                || details.partitions.is_empty()
                || details
                    .partitions
                    .iter()
                    .any(|p| p.messages_count != 0 || p.current_offset != 0)
            {
                return Err(ConnectorError::Topology(
                    "Iggy installation requires an unchanged empty topic".into(),
                ));
            }
            Ok(())
        }

        /// Create one missing pristine group on an already admitted empty
        /// topic. This is a provisioning operation, never runtime recovery.
        /// Caller must retain exclusive offline installation authority and
        /// forbid broker administration. No join, polling or offset writes.
        pub async fn create_pristine_consumer_group(
            &self,
            stream: &str,
            topic: &str,
            group: &str,
            before: &BTreeMap<String, u32>,
        ) -> Result<u32, ConnectorError> {
            if group.trim().is_empty()
                || before.contains_key(group)
                || self.inspect_pristine_group_inventory(stream, topic).await? != *before
            {
                return Err(ConnectorError::Topology(
                    "Iggy installation group creation precondition changed".into(),
                ));
            }
            let id = {
                let client = self.client.read().await;
                let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
                let expected = self
                    .admitted_topics
                    .read()
                    .await
                    .get(&(stream.to_owned(), topic.to_owned()))
                    .cloned()
                    .ok_or_else(|| {
                        ConnectorError::Topology("Iggy installation topic not admitted".into())
                    })?;
                let partitions = *self.partitions.read().await;
                if Self::observe_topic(client, stream, topic, partitions).await? != expected {
                    return Err(ConnectorError::Topology(
                        "Iggy installation topic changed".into(),
                    ));
                }
                let created = client
                    .create_consumer_group(
                        &identifier(stream)?,
                        &Identifier::numeric(expected.id)
                            .map_err(|error| ConnectorError::Config(error.to_string()))?,
                        group,
                    )
                    .await
                    .map_err(|error| ConnectorError::Subscribe(error.to_string()))?;
                if created.name != group
                    || created.partitions_count != partitions
                    || created.members_count != 0
                    || !created.members.is_empty()
                {
                    return Err(ConnectorError::Topology(
                        "Iggy installation group creation returned unexpected identity".into(),
                    ));
                }
                created.id
            };
            let mut expected = before.clone();
            expected.insert(group.to_owned(), id);
            if self.inspect_pristine_group_inventory(stream, topic).await? != expected {
                return Err(ConnectorError::Topology(
                    "Iggy installation group creation readback mismatch".into(),
                ));
            }
            Ok(id)
        }

        pub(crate) async fn capture_boundary(
            &self,
            stream: &str,
            topic: &str,
            group: &str,
        ) -> Result<ConsumerGroupBoundary, ConnectorError> {
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            let boundary = self
                .observe_boundary(client, stream, topic, group, Observation::Paused)
                .await?;
            self.verify_boundary(client, &boundary).await?;
            Ok(boundary)
        }

        pub(crate) async fn observe_drain_boundary(
            &self,
            stream: &str,
            topic: &str,
            group: &str,
        ) -> Result<ConsumerGroupBoundary, ConnectorError> {
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            self.observe_boundary(client, stream, topic, group, Observation::Drain)
                .await
        }

        /// A stricter retirement observation than cutover initialization:
        /// no members, complete history and exact persisted tail ACKs.
        pub(crate) async fn verify_paused_drain_boundary(
            &self,
            stream: &str,
            topic: &str,
            group: &str,
        ) -> Result<ConsumerGroupBoundary, ConnectorError> {
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            let boundary = self
                .observe_boundary(client, stream, topic, group, Observation::PausedDrain)
                .await?;
            let stream_id = identifier(stream)?;
            let topic_id = Identifier::numeric(boundary.incarnation.id)
                .map_err(|error| ConnectorError::Config(error.to_string()))?;
            let consumer = Consumer {
                kind: ConsumerKind::ConsumerGroup,
                id: Identifier::numeric(boundary.group_id)
                    .map_err(|error| ConnectorError::Config(error.to_string()))?,
            };
            for (&number, &tail) in &boundary.offsets {
                let partition = broker_partition_id(number).ok_or_else(|| {
                    ConnectorError::Receive("invalid Iggy drain partition".into())
                })?;
                let offset =
                    stored_offset(client, &consumer, &stream_id, &topic_id, partition).await?;
                require_exact_drain_offset(number, tail, offset)?;
            }
            if self
                .observe_boundary(client, stream, topic, group, Observation::PausedDrain)
                .await?
                != boundary
            {
                return Err(ConnectorError::Topology(
                    "Iggy paused drain boundary changed during observation".into(),
                ));
            }
            // Check committed positions again: a reset during observation must
            // not be mistaken for a stable drained group.
            for (&number, &tail) in &boundary.offsets {
                let partition = broker_partition_id(number).ok_or_else(|| {
                    ConnectorError::Receive("invalid Iggy drain partition".into())
                })?;
                require_exact_drain_offset(
                    number,
                    tail,
                    stored_offset(client, &consumer, &stream_id, &topic_id, partition).await?,
                )?;
            }
            if self
                .observe_boundary(client, stream, topic, group, Observation::PausedDrain)
                .await?
                != boundary
            {
                return Err(ConnectorError::Topology(
                    "Iggy paused drain boundary changed during final observation".into(),
                ));
            }
            Ok(boundary)
        }

        pub(crate) async fn verify_initialized_boundary(
            &self,
            boundary: &ConsumerGroupBoundary,
        ) -> Result<(), ConnectorError> {
            let client = self.client.read().await;
            let client = client.as_ref().ok_or(ConnectorError::NotConnected)?;
            let observed = self
                .observe_boundary(
                    client,
                    &boundary.stream,
                    &boundary.topic,
                    &boundary.group,
                    Observation::Running,
                )
                .await?;
            require_initialized_incarnation(boundary, &observed)?;
            let stream = identifier(&boundary.stream)?;
            // Read offsets from the admitted physical topic, not a name
            // that could resolve to a replacement during observation.
            let topic = Identifier::numeric(boundary.incarnation.id)
                .map_err(|error| ConnectorError::Config(error.to_string()))?;
            let consumer = Consumer {
                kind: ConsumerKind::ConsumerGroup,
                id: Identifier::numeric(boundary.group_id)
                    .map_err(|error| ConnectorError::Config(error.to_string()))?,
            };
            for (&number, &floor) in &boundary.offsets {
                let partition = broker_partition_id(number).ok_or_else(|| {
                    ConnectorError::Config("invalid Iggy cutover partition number".into())
                })?;
                let offset = stored_offset(client, &consumer, &stream, &topic, partition).await?;
                if floor.is_some_and(|floor| offset.is_none_or(|actual| actual < floor)) {
                    return Err(ConnectorError::Receive(
                        "Iggy cursor is outside the initialized delivery boundary".into(),
                    ));
                }
            }
            // Group membership and tails can advance normally on running
            // replicas. Only the physical identity must stay unchanged
            // across the offset reads; do not demand a frozen live tail.
            let confirmed = self
                .observe_boundary(
                    client,
                    &boundary.stream,
                    &boundary.topic,
                    &boundary.group,
                    Observation::Running,
                )
                .await?;
            require_initialized_incarnation(boundary, &confirmed)
        }

        pub(crate) async fn initialize_boundary(
            &self,
            boundary: &ConsumerGroupBoundary,
        ) -> Result<(), ConnectorError> {
            let config = self
                .config
                .read()
                .await
                .clone()
                .ok_or(ConnectorError::NotConnected)?;
            // The temporary membership belongs to this dedicated connection,
            // which also closes when initialization is cancelled.
            let client = Self::create_and_connect(&config).await?;
            self.verify_boundary(&client, boundary).await?;
            let stream_id = identifier(&boundary.stream)?;
            let topic_id = Identifier::numeric(boundary.incarnation.id)
                .map_err(|error| ConnectorError::Config(error.to_string()))?;
            let consumer = Consumer {
                kind: ConsumerKind::ConsumerGroup,
                id: Identifier::numeric(boundary.group_id)
                    .map_err(|error| ConnectorError::Config(error.to_string()))?,
            };

            // Check every existing offset before writing any. A partial write
            // can be resumed at the same boundary, and never moves a cursor.
            let mut missing = Vec::new();
            for (&partition, &offset) in &boundary.offsets {
                let broker_partition = broker_partition_id(partition).ok_or_else(|| {
                    ConnectorError::Config("invalid Iggy cutover partition".into())
                })?;
                let current =
                    stored_offset(&client, &consumer, &stream_id, &topic_id, broker_partition)
                        .await?;
                match (current, offset) {
                    (None, Some(offset)) => missing.push((broker_partition, offset)),
                    (current, offset) if current == offset => {}
                    _ => {
                        return Err(ConnectorError::Config(format!(
                            "Iggy cutover offset conflicts with the stored position on partition {partition}"
                        )));
                    }
                }
            }
            self.verify_boundary(&client, boundary).await?;
            if !missing.is_empty() {
                client
                    .join_consumer_group(&stream_id, &topic_id, &consumer.id)
                    .await
                    .map_err(|error| ConnectorError::Receive(error.to_string()))?;
                let initialized =
                    seed_offsets(&client, &stream_id, &topic_id, &consumer, boundary, missing)
                        .await;
                let left = client
                    .leave_consumer_group(&stream_id, &topic_id, &consumer.id)
                    .await
                    .map_err(|error| ConnectorError::Receive(error.to_string()));
                if let (Err(error), Err(leave_error)) = (&initialized, &left) {
                    tracing::warn!(%error, %leave_error, "failed to leave Iggy cutover group");
                }
                initialized.and(left)?;
            }
            for (&partition, &offset) in &boundary.offsets {
                let broker_partition = broker_partition_id(partition).ok_or_else(|| {
                    ConnectorError::Config("invalid Iggy cutover partition".into())
                })?;
                if stored_offset(&client, &consumer, &stream_id, &topic_id, broker_partition)
                    .await?
                    != offset
                {
                    return Err(ConnectorError::Receive(format!(
                        "Iggy cutover offset could not be confirmed on partition {partition}"
                    )));
                }
            }
            self.verify_boundary(&client, boundary).await
        }

        async fn observe_boundary(
            &self,
            client: &IggyClient,
            stream: &str,
            topic: &str,
            group: &str,
            observation: Observation,
        ) -> Result<ConsumerGroupBoundary, ConnectorError> {
            let expected = self
                .admitted_topics
                .read()
                .await
                .get(&(stream.to_owned(), topic.to_owned()))
                .cloned()
                .ok_or_else(|| {
                    ConnectorError::Topology("Iggy cutover topic has not been admitted".into())
                })?;
            let partition_count = *self.partitions.read().await;
            let (incarnation, observed) =
                Self::observe_topic_details(client, stream, topic, partition_count).await?;
            if incarnation != expected {
                return Err(ConnectorError::Topology(
                    "Iggy cutover topic incarnation changed".into(),
                ));
            }
            let stream_id = identifier(stream)?;
            let topic_id = Identifier::numeric(incarnation.id)
                .map_err(|error| ConnectorError::Config(error.to_string()))?;
            let group_details = client
                .get_consumer_group(&stream_id, &topic_id, &identifier(group)?)
                .await
                .map_err(|error| ConnectorError::Receive(error.to_string()))?
                .ok_or_else(|| {
                    ConnectorError::Config(
                        "Iggy cutover group must exist before initialization".into(),
                    )
                })?;
            if group_details.name != group
                || group_details.partitions_count != partition_count
                || (matches!(observation, Observation::Paused | Observation::PausedDrain)
                    && (group_details.members_count != 0 || !group_details.members.is_empty()))
            {
                return Err(ConnectorError::Config(
                    "Iggy cutover requires the expected group and membership state".into(),
                ));
            }
            let mut offsets = std::collections::BTreeMap::new();
            let mut partition_incarnations = std::collections::BTreeMap::new();
            for partition in observed.partitions {
                let number = connector_partition_number(partition.id).ok_or_else(|| {
                    ConnectorError::Receive("invalid Iggy cutover partition".into())
                })?;
                if !matches!(observation, Observation::Running)
                    && partition.messages_count == 0
                    && partition.current_offset != 0
                {
                    return Err(ConnectorError::Receive(
                        "Iggy cutover partition has an empty retained history".into(),
                    ));
                }
                let offset = (partition.messages_count != 0 || partition.current_offset != 0)
                    .then_some(partition.current_offset);
                if matches!(observation, Observation::Drain | Observation::PausedDrain)
                    && offset
                        .is_some_and(|tail| tail.checked_add(1) != Some(partition.messages_count))
                {
                    return Err(ConnectorError::Receive(format!(
                        "Iggy drain history is incomplete on {topic} partition {number}"
                    )));
                }
                offsets.insert(number, offset);
                partition_incarnations.insert(partition.id, partition.context.incarnation);
            }
            Ok(ConsumerGroupBoundary {
                stream: stream.to_owned(),
                topic: topic.to_owned(),
                group: group.to_owned(),
                group_id: group_details.id,
                incarnation,
                offsets,
                partition_incarnations,
            })
        }

        async fn verify_boundary(
            &self,
            client: &IggyClient,
            boundary: &ConsumerGroupBoundary,
        ) -> Result<(), ConnectorError> {
            if self
                .observe_boundary(
                    client,
                    &boundary.stream,
                    &boundary.topic,
                    &boundary.group,
                    Observation::Paused,
                )
                .await?
                != *boundary
            {
                return Err(ConnectorError::Topology(
                    "Iggy topic or group moved past the captured cutover boundary".into(),
                ));
            }
            Ok(())
        }
    }

    fn require_initialized_incarnation(
        expected: &ConsumerGroupBoundary,
        observed: &ConsumerGroupBoundary,
    ) -> Result<(), ConnectorError> {
        if !observed.same_incarnation(expected) {
            return Err(ConnectorError::Topology(
                "Iggy cutover group or partition identity changed".into(),
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn running_boundary_revalidation_accepts_progress_but_rejects_identity_drift() {
        let expected = ConsumerGroupBoundary {
            stream: "events".into(),
            topic: "domain".into(),
            group: "consumer".into(),
            group_id: 7,
            incarnation: crate::TopicIncarnation::new(3, 100, vec![(0, 101)], 1).unwrap(),
            offsets: BTreeMap::from([(1, None)]),
            partition_incarnations: BTreeMap::from([(0, 101)]),
        };
        let mut observed = expected.clone();
        observed.offsets.insert(1, Some(42));
        assert!(require_initialized_incarnation(&expected, &observed).is_ok());

        let mut replaced = observed.clone();
        replaced.group_id += 1;
        assert!(require_initialized_incarnation(&expected, &replaced).is_err());

        let mut changed_partition = observed.clone();
        changed_partition.partition_incarnations.insert(0, 102);
        assert!(require_initialized_incarnation(&expected, &changed_partition).is_err());

        let mut changed_topic = observed.clone();
        changed_topic.incarnation.id += 1;
        assert!(require_initialized_incarnation(&expected, &changed_topic).is_err());

        observed.offsets.insert(2, None);
        assert!(require_initialized_incarnation(&expected, &observed).is_err());
    }

    fn require_exact_drain_offset(
        partition: u32,
        tail: Option<u64>,
        committed: Option<u64>,
    ) -> Result<(), ConnectorError> {
        if tail != committed {
            return Err(ConnectorError::Receive(format!(
                "Iggy paused drain partition {partition} has a missing or mismatched committed offset"
            )));
        }
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn paused_drain_requires_exact_offset_including_zero_and_empty_history() {
        for (tail, committed) in [(None, None), (Some(0), Some(0)), (Some(9), Some(9))] {
            assert!(require_exact_drain_offset(1, tail, committed).is_ok());
        }
        for (tail, committed) in [
            (Some(0), None),
            (None, Some(0)),
            (Some(9), Some(8)),
            (Some(9), Some(10)),
            (Some(9), None),
        ] {
            assert!(require_exact_drain_offset(1, tail, committed).is_err());
        }
    }

    async fn seed_offsets(
        client: &IggyClient,
        stream: &Identifier,
        topic: &Identifier,
        consumer: &Consumer,
        boundary: &ConsumerGroupBoundary,
        missing: Vec<(u32, u64)>,
    ) -> Result<(), ConnectorError> {
        let generation = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let group = client
                    .get_consumer_group(stream, topic, &consumer.id)
                    .await
                    .map_err(|error| ConnectorError::Receive(error.to_string()))?
                    .ok_or_else(|| {
                        ConnectorError::Receive("Iggy cutover group disappeared".into())
                    })?;
                if group.id != boundary.group_id
                    || group.name != boundary.group
                    || group.members_count > 1
                {
                    return Err(ConnectorError::Receive(
                        "Iggy cutover requires exclusive group membership".into(),
                    ));
                }
                let assignment = client
                    .sync_consumer_group(stream, topic, &consumer.id)
                    .await
                    .map_err(|error| ConnectorError::Receive(error.to_string()))?;
                if let Some(assignment) = assignment {
                    let expected = boundary.incarnation.partitions.iter().map(|&(id, _)| id);
                    if group.members_count == 1 && assignment.partitions.into_iter().eq(expected) {
                        return Ok(assignment.generation);
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await??;

        // Obtain the broker's own incarnation and owner checkpoint. Reading a
        // boundary message with manual commits does not dispatch its effects.
        let mut checkpoints = Vec::with_capacity(missing.len());
        for (partition, offset) in missing {
            let batch = client
                .poll_messages(
                    stream,
                    topic,
                    partition,
                    consumer,
                    &PollingStrategy::offset(offset),
                    PollOptions {
                        count: 1,
                        commit: CommitPolicy::Manual,
                        ..Default::default()
                    },
                )
                .await
                .map_err(|error| ConnectorError::Receive(error.to_string()))?;
            let checkpoint = batch
                .checkpoint()
                .filter(|checkpoint| {
                    checkpoint.offset() == offset
                        && checkpoint.partition_id() == partition
                        && checkpoint.context().owner_generation != 0
                        && boundary.partition_incarnations.get(&partition)
                            == Some(&checkpoint.context().incarnation)
                        && batch.current_offset == offset
                })
                .ok_or_else(|| {
                    ConnectorError::Receive(format!(
                        "Iggy cutover cannot confirm tail offset {offset} on partition {partition}"
                    ))
                })?;
            checkpoints.push(checkpoint);
        }
        let assignment = client
            .sync_consumer_group(stream, topic, &consumer.id)
            .await
            .map_err(|error| ConnectorError::Receive(error.to_string()))?;
        if !assignment.is_some_and(|assignment| assignment.generation == generation) {
            return Err(ConnectorError::Receive(
                "Iggy cutover group changed while confirming offsets".into(),
            ));
        }
        for checkpoint in checkpoints {
            client
                .store_consumer_position(consumer, stream, topic, &checkpoint)
                .await
                .map_err(|error| ConnectorError::Receive(error.to_string()))?;
        }
        Ok(())
    }

    fn identifier(value: &str) -> Result<Identifier, ConnectorError> {
        Identifier::try_from(value.to_owned())
            .map_err(|error| ConnectorError::Config(error.to_string()))
    }

    pub(crate) async fn stored_offset(
        client: &IggyClient,
        consumer: &Consumer,
        stream: &Identifier,
        topic: &Identifier,
        partition: u32,
    ) -> Result<Option<u64>, ConnectorError> {
        let offset = client
            .get_consumer_offset(consumer, stream, topic, Some(partition))
            .await
            .map_err(|error| ConnectorError::Receive(error.to_string()))?;
        match offset {
            Some(row)
                if row.partition_id == partition && row.stored_offset <= row.current_offset =>
            {
                Ok(Some(row.stored_offset))
            }
            Some(_) => Err(ConnectorError::Receive(
                "incoherent Iggy group position".into(),
            )),
            None => Ok(None),
        }
    }
}

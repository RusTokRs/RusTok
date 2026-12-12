use std::sync::Arc;
use std::time::Duration;

use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait, Value as SqlValue,
};
use thiserror::Error;
use uuid::Uuid;

const MAX_IDENTITY_BYTES: usize = 191;
const MAX_LEASE_SECONDS: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerPoisonReceiptState {
    Reserved,
    Publishing,
    Published,
    Acknowledged,
}

impl ConsumerPoisonReceiptState {
    fn parse(value: &str) -> Result<Self, ConsumerPoisonReceiptError> {
        match value {
            "reserved" => Ok(Self::Reserved),
            "publishing" => Ok(Self::Publishing),
            "published" => Ok(Self::Published),
            "acknowledged" => Ok(Self::Acknowledged),
            other => Err(ConsumerPoisonReceiptError::InvalidStoredState(
                other.to_owned(),
            )),
        }
    }
}

/// Immutable connector delivery identity for bytes that cannot be trusted as a
/// decoded domain event. An empty payload is valid exact broker input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerPoisonIdentity {
    delivery_id: Uuid,
    consumer_group: String,
    source_stream: String,
    source_topic: String,
    source_partition: u32,
    source_offset: u64,
    payload: Vec<u8>,
}

impl ConsumerPoisonIdentity {
    pub fn new(
        delivery_id: Uuid,
        consumer_group: impl Into<String>,
        source_stream: impl Into<String>,
        source_topic: impl Into<String>,
        source_partition: u32,
        source_offset: u64,
        payload: Vec<u8>,
    ) -> Result<Self, ConsumerPoisonReceiptError> {
        let consumer_group = consumer_group.into();
        let source_stream = source_stream.into();
        let source_topic = source_topic.into();
        validate_identity_part("consumer_group", &consumer_group)?;
        validate_identity_part("source_stream", &source_stream)?;
        validate_identity_part("source_topic", &source_topic)?;
        if delivery_id.is_nil() {
            return Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "delivery_id",
                reason: "must not be nil",
            });
        }
        if source_partition == 0 {
            return Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "source_partition",
                reason: "must be positive",
            });
        }
        source_offset_i64(source_offset)?;

        Ok(Self {
            delivery_id,
            consumer_group,
            source_stream,
            source_topic,
            source_partition,
            source_offset,
            payload,
        })
    }

    pub const fn delivery_id(&self) -> Uuid {
        self.delivery_id
    }

    /// Publication ID for a new claim, not necessarily the ID of an old receipt.
    pub fn publication_id(&self) -> Uuid {
        crate::consumer_poison_publication_id(self.delivery_id, &self.consumer_group)
    }

    pub fn consumer_group(&self) -> &str {
        &self.consumer_group
    }

    pub fn source_stream(&self) -> &str {
        &self.source_stream
    }

    pub fn source_topic(&self) -> &str {
        &self.source_topic
    }

    pub const fn source_partition(&self) -> u32 {
        self.source_partition
    }

    pub const fn source_offset(&self) -> u64 {
        self.source_offset
    }

    pub fn payload(&self) -> &[u8] {
        &self.payload
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerPoisonReceipt {
    pub state: ConsumerPoisonReceiptState,
    /// Actual broker header ID, including publications made before group scoping.
    pub publication_id: Uuid,
    pub stable_error_code: String,
    pub first_delivery_attempt_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsumerPoisonPublishClaim {
    Claimed,
    Busy,
    /// A send may have completed before its response or receipt was persisted.
    /// Lease expiry is not a safe authorization to publish the effect again.
    ReconciliationRequired,
    AlreadyPublished,
    AlreadyAcknowledged,
}

#[derive(Debug, Error)]
pub enum ConsumerPoisonReceiptError {
    #[error("invalid consumer poison identity field {field}: {reason}")]
    InvalidIdentity {
        field: &'static str,
        reason: &'static str,
    },
    #[error("consumer poison identity was reused for different source coordinates or bytes")]
    IdentityConflict,
    #[error("stored consumer poison receipt state is invalid: {0}")]
    InvalidStoredState(String),
    #[error("consumer poison publish claim was lost")]
    ClaimLost,
    #[error("consumer poison receipt storage failed")]
    Storage(String),
}

impl ConsumerPoisonReceiptError {
    pub const fn stable_code(&self) -> &'static str {
        match self {
            Self::InvalidIdentity { .. } => "iggy.connector.poison_receipt_invalid",
            Self::IdentityConflict => "iggy.connector.poison_identity_conflict",
            Self::InvalidStoredState(_) => "iggy.connector.poison_state_invalid",
            Self::ClaimLost => "iggy.connector.poison_claim_lost",
            Self::Storage(_) => "iggy.connector.poison_storage_failed",
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(self, Self::ClaimLost | Self::Storage(_))
    }
}

/// An owner-specific decision check, run on the reservation transaction after
/// the shared physical-source fence and before any neutral receipt row locks.
/// Implementations may only read their own durable decision state.
#[async_trait::async_trait]
pub trait ConsumerPoisonClaimGuard: Send + Sync {
    async fn check(
        &self,
        transaction: &DatabaseTransaction,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<(), ConsumerPoisonReceiptError>;
}

// All canonical poison-choice writers acquire this lock before either receipt
// table. Coordinates (not decoded IDs or payload hashes) define the fence.
// Hash collisions only serialize unrelated sources. No network I/O under lock.
async fn lock_poison_choice(
    transaction: &DatabaseTransaction,
    group: &str,
    stream: &str,
    topic: &str,
    partition: u32,
    offset: u64,
) -> Result<(), ConsumerPoisonReceiptError> {
    let backend = transaction.get_database_backend();
    ensure_supported_backend(backend)?;
    if backend != DbBackend::Postgres {
        return Ok(());
    }
    // The post-lock reads must observe the previous writer's committed choice.
    // This is the first statement on a fresh reservation transaction.
    transaction
        .execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
        .await
        .map_err(storage_error)?;
    transaction.query_one_raw(Statement::from_sql_and_values(
        backend,
        "SELECT pg_advisory_xact_lock(hashtextextended(jsonb_build_array('rustok.iggy.poison-choice.v1', $1::text, $2::text, $3::text, $4::bigint, $5::bigint)::text, 0))",
        vec![group.to_owned().into(), stream.to_owned().into(), topic.to_owned().into(),
            i64::from(partition).into(), source_offset_value(offset)?],
    )).await.map_err(storage_error)?.ok_or_else(|| {
        ConsumerPoisonReceiptError::Storage("poison choice fence returned no row".to_owned())
    })?;
    Ok(())
}

/// Owner reservation entry point. Must be the first operation of a fresh
/// transaction, before owner receipt locks or inserts. Any neutral decision
/// for the source blocks a competing owner choice, regardless of its state.
pub async fn fence_owner_poison_claim(
    transaction: &DatabaseTransaction,
    group: &str,
    stream: &str,
    topic: &str,
    partition: u32,
    offset: u64,
) -> Result<(), ConsumerPoisonReceiptError> {
    lock_poison_choice(transaction, group, stream, topic, partition, offset).await?;
    let backend = transaction.get_database_backend();
    if transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            select_receipt_by_source_sql(backend, false),
            vec![
                group.to_owned().into(),
                stream.to_owned().into(),
                topic.to_owned().into(),
                i64::from(partition).into(),
                source_offset_value(offset)?,
            ],
        ))
        .await
        .map_err(storage_error)?
        .is_some()
    {
        return Err(ConsumerPoisonReceiptError::IdentityConflict);
    }
    Ok(())
}

/// Durable neutral result store for malformed broker deliveries.
///
/// It owns persistence and state transitions only. It does not publish to a broker,
/// acknowledge a source cursor, decode tenant/event identity, or choose consumer policy.
#[derive(Clone)]
pub struct ConsumerPoisonReceiptStore {
    db: DatabaseConnection,
    claim_guard: Option<Arc<dyn ConsumerPoisonClaimGuard>>,
}

impl ConsumerPoisonReceiptStore {
    pub fn new(db: DatabaseConnection) -> Self {
        Self {
            db,
            claim_guard: None,
        }
    }

    /// Offline reconciliation only: reject concurrent SQL receipt writers
    /// rather than waiting for them. This lock is not broker quiescence proof.
    pub async fn lock_receipts_for_offline_reconciliation_on(
        transaction: &DatabaseTransaction,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        if transaction.get_database_backend() != DbBackend::Postgres {
            return Err(ConsumerPoisonReceiptError::Storage(
                "offline poison receipt reconciliation requires PostgreSQL".into(),
            ));
        }
        transaction
            .execute_unprepared(
                "LOCK TABLE iggy_consumer_poison_receipts IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            )
            .await
            .map_err(storage_error)?;
        Ok(())
    }

    /// Read whether this group has physical history on the caller's transaction.
    pub async fn has_receipts_for_group_on(
        transaction: &DatabaseTransaction,
        group: &str,
    ) -> Result<bool, ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", group)?;
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        Ok(transaction.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT 1 FROM iggy_consumer_poison_receipts WHERE consumer_group = {prefix}1 LIMIT 1"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?.is_some())
    }

    /// Offline drain component. The caller holds the neutral receipt write
    /// exclusion lock and must independently prove broker and host quiescence.
    /// Published without durable ACK bookkeeping is conservatively unsettled.
    pub async fn has_unacknowledged_receipts_for_group_on(
        transaction: &DatabaseTransaction,
        group: &str,
    ) -> Result<bool, ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", group)?;
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        Ok(transaction.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT 1 FROM iggy_consumer_poison_receipts WHERE consumer_group = {prefix}1 AND state <> 'acknowledged' LIMIT 1"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?.is_some())
    }

    /// Verify that retained physical neutral decisions are covered by the
    /// observed source tails. The caller must already hold receipt write
    /// exclusion. This does not prove the bytes of a broker message.
    pub async fn verify_receipts_within_boundary_on(
        transaction: &DatabaseTransaction,
        group: &str,
        stream: &str,
        topic: &str,
        tails: &std::collections::BTreeMap<u32, Option<u64>>,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", group)?;
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        let rows = transaction.query_all_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT source_stream, source_topic, CAST(source_partition AS BIGINT) AS partition_number, MAX(source_offset) AS last_offset FROM iggy_consumer_poison_receipts WHERE consumer_group = {prefix}1 GROUP BY source_stream, source_topic, source_partition"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        for row in rows {
            let stored_stream: String = row.try_get("", "source_stream").map_err(storage_error)?;
            let stored_topic: String = row.try_get("", "source_topic").map_err(storage_error)?;
            let partition: i64 = row.try_get("", "partition_number").map_err(storage_error)?;
            let offset: i64 = row.try_get("", "last_offset").map_err(storage_error)?;
            let covered = u32::try_from(partition)
                .ok()
                .and_then(|p| tails.get(&p).copied().flatten())
                .zip(u64::try_from(offset).ok())
                .is_some_and(|(tail, offset)| offset <= tail);
            if stored_stream != stream || stored_topic != topic || !covered {
                return Err(ConsumerPoisonReceiptError::IdentityConflict);
            }
        }
        Ok(())
    }

    /// Check the complete neutral receipt inventory before a first global
    /// route rebind. The caller holds offline receipt write exclusion and
    /// supplies observed old tails and every target group. Unknown historical
    /// coordinates fail closed; target groups must not reuse a group with
    /// physical history because neutral keys do not contain a route fingerprint.
    pub async fn verify_global_rebind_receipts_on(
        transaction: &DatabaseTransaction,
        old_tails: &std::collections::BTreeMap<(String, String, String, u32), u64>,
        target_groups: &std::collections::BTreeSet<String>,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        let backend = transaction.get_database_backend();
        if backend != DbBackend::Postgres {
            return Err(ConsumerPoisonReceiptError::Storage(
                "global receipt drain requires PostgreSQL".into(),
            ));
        }
        let pending = transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM iggy_consumer_poison_receipts WHERE state <> 'acknowledged' LIMIT 1"
                    .to_owned(),
            ))
            .await
            .map_err(storage_error)?;
        if pending.is_some() {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        let rows = transaction.query_all_raw(Statement::from_string(
            backend,
            "SELECT consumer_group, source_stream, source_topic, CAST(source_partition AS BIGINT) AS partition_number, MAX(source_offset) AS last_offset FROM iggy_consumer_poison_receipts GROUP BY consumer_group, source_stream, source_topic, source_partition".to_owned(),
        )).await.map_err(storage_error)?;
        for row in rows {
            let group: String = row.try_get("", "consumer_group").map_err(storage_error)?;
            let stream: String = row.try_get("", "source_stream").map_err(storage_error)?;
            let topic: String = row.try_get("", "source_topic").map_err(storage_error)?;
            let partition: i64 = row.try_get("", "partition_number").map_err(storage_error)?;
            let offset: i64 = row.try_get("", "last_offset").map_err(storage_error)?;
            if target_groups.contains(&group)
                || !u32::try_from(partition)
                    .ok()
                    .zip(u64::try_from(offset).ok())
                    .is_some_and(|(partition, offset)| {
                        old_tails
                            .get(&(group, stream, topic, partition))
                            .is_some_and(|tail| offset <= *tail)
                    })
            {
                return Err(ConsumerPoisonReceiptError::IdentityConflict);
            }
        }
        Ok(())
    }

    /// Verify all neutral receipts after the first successor release.
    ///
    /// The closed transition and release must have enforced the original
    /// rebind rule: no historical receipts for ANY target group name.
    /// Because physical keys do not encode a route, a reused group is
    /// attributed exclusively to the current generation, never to whichever
    /// historical tail happens to cover an offset. Old-only groups retain
    /// their sealed tails. This is not a substitute for runtime quiescence
    /// or proof of broker message bytes.
    pub async fn verify_released_rebind_receipts_on(
        transaction: &DatabaseTransaction,
        historical_tails: &std::collections::BTreeMap<(String, String, String, u32), u64>,
        current_tails: &std::collections::BTreeMap<(String, String, String, u32), u64>,
        current_groups: &std::collections::BTreeSet<String>,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        Self::lock_receipts_for_offline_reconciliation_on(transaction).await?;
        let backend = transaction.get_database_backend();
        let visibility = transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT pg_catalog.current_setting('transaction_isolation') = 'read committed'
                AND NOT pg_catalog.row_security_active('iggy_consumer_poison_receipts'::regclass)
                AS complete"
                    .to_owned(),
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                ConsumerPoisonReceiptError::Storage("neutral receipt visibility unavailable".into())
            })?;
        let complete: bool = visibility.try_get("", "complete").map_err(storage_error)?;
        if !complete {
            return Err(ConsumerPoisonReceiptError::Storage(
                "neutral receipt settlement requires complete READ COMMITTED visibility".into(),
            ));
        }
        if current_groups.is_empty()
            || current_tails
                .keys()
                .any(|(group, _, _, _)| !current_groups.contains(group))
        {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        let pending = transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT 1 FROM iggy_consumer_poison_receipts
             WHERE state IS DISTINCT FROM 'acknowledged'
                OR published_at IS NULL OR acknowledged_at IS NULL
                OR publisher_id IS NOT NULL OR lease_expires_at IS NOT NULL
                OR source_partition <= 0 OR source_offset < 0
             LIMIT 1"
                    .to_owned(),
            ))
            .await
            .map_err(storage_error)?;
        if pending.is_some() {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        // All rows in each coordinate prefix have nonnegative offsets;
        // its maximum covers the complete prefix without materializing
        // payloads or an unbounded list of individual deliveries.
        let rows = transaction
            .query_all_raw(Statement::from_string(
                backend,
                "SELECT consumer_group, source_stream, source_topic,
                    CAST(source_partition AS BIGINT) AS partition_number,
                    MAX(source_offset) AS last_offset
             FROM iggy_consumer_poison_receipts
             GROUP BY consumer_group, source_stream, source_topic, source_partition"
                    .to_owned(),
            ))
            .await
            .map_err(storage_error)?;
        for row in rows {
            let group: String = row.try_get("", "consumer_group").map_err(storage_error)?;
            let stream: String = row.try_get("", "source_stream").map_err(storage_error)?;
            let topic: String = row.try_get("", "source_topic").map_err(storage_error)?;
            let partition: i64 = row.try_get("", "partition_number").map_err(storage_error)?;
            let offset: i64 = row.try_get("", "last_offset").map_err(storage_error)?;
            let tails = if current_groups.contains(&group) {
                current_tails
            } else {
                historical_tails
            };
            let covered = u32::try_from(partition)
                .ok()
                .zip(u64::try_from(offset).ok())
                .is_some_and(|(partition, offset)| {
                    tails
                        .get(&(group, stream, topic, partition))
                        .is_some_and(|tail| offset <= *tail)
                });
            if !covered {
                return Err(ConsumerPoisonReceiptError::IdentityConflict);
            }
        }
        Ok(())
    }

    /// Install the owner-side read port at runtime composition, not at send time.
    pub fn with_claim_guard(mut self, guard: Arc<dyn ConsumerPoisonClaimGuard>) -> Self {
        self.claim_guard = Some(guard);
        self
    }

    pub async fn find(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<Option<ConsumerPoisonReceipt>, ConsumerPoisonReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_by_source_sql(backend, false),
                source_key_values(identity),
            ))
            .await
            .map_err(storage_error)?;
        row.map(|row| decode_and_validate_receipt(&row, identity, backend))
            .transpose()
    }

    pub async fn reserve_and_claim(
        &self,
        identity: &ConsumerPoisonIdentity,
        stable_error_code: &str,
        observed_delivery_attempt_count: u32,
        publisher_id: Uuid,
        lease_duration: Duration,
    ) -> Result<ConsumerPoisonPublishClaim, ConsumerPoisonReceiptError> {
        validate_identity_part("stable_error_code", stable_error_code)?;
        if observed_delivery_attempt_count == 0 {
            return Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "observed_delivery_attempt_count",
                reason: "must be positive",
            });
        }
        if publisher_id.is_nil() {
            return Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "publisher_id",
                reason: "must not be nil",
            });
        }
        let lease_seconds = validate_lease_duration(lease_duration)?;

        let transaction = self.db.begin().await.map_err(storage_error)?;
        let result = self
            .reserve_and_claim_in_transaction(
                &transaction,
                identity,
                stable_error_code,
                observed_delivery_attempt_count,
                publisher_id,
                lease_seconds,
            )
            .await;
        match result {
            Ok(claim) => {
                transaction.commit().await.map_err(storage_error)?;
                Ok(claim)
            }
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    async fn reserve_and_claim_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        identity: &ConsumerPoisonIdentity,
        stable_error_code: &str,
        observed_delivery_attempt_count: u32,
        publisher_id: Uuid,
        lease_seconds: u64,
    ) -> Result<ConsumerPoisonPublishClaim, ConsumerPoisonReceiptError> {
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;

        lock_poison_choice(
            transaction,
            identity.consumer_group(),
            identity.source_stream(),
            identity.source_topic(),
            identity.source_partition(),
            identity.source_offset(),
        )
        .await?;
        if let Some(guard) = &self.claim_guard {
            guard.check(transaction, identity).await?;
        }

        // Within a consumer group, a deterministic delivery UUID binds one source delivery.
        // Check it before insert so a UUID collision is a terminal identity conflict,
        // not a retryable storage failure hidden behind ON CONFLICT DO NOTHING.
        if let Some(row) = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_by_delivery_id_sql(backend, true),
                vec![
                    uuid_value(identity.delivery_id, backend),
                    identity.consumer_group.clone().into(),
                ],
            ))
            .await
            .map_err(storage_error)?
        {
            decode_and_validate_receipt(&row, identity, backend)?;
        }

        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                insert_receipt_sql(backend),
                vec![
                    uuid_value(identity.delivery_id, backend),
                    identity.consumer_group.clone().into(),
                    identity.source_stream.clone().into(),
                    identity.source_topic.clone().into(),
                    i64::from(identity.source_partition).into(),
                    source_offset_value(identity.source_offset)?,
                    identity.payload.clone().into(),
                    stable_error_code.to_owned().into(),
                    i64::from(observed_delivery_attempt_count).into(),
                    uuid_value(identity.publication_id(), backend),
                ],
            ))
            .await
            .map_err(storage_error)?;

        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_by_source_sql(backend, true),
                source_key_values(identity),
            ))
            .await
            .map_err(storage_error)?;
        let row = match row {
            Some(row) => row,
            None => {
                if let Some(row) = transaction
                    .query_one_raw(Statement::from_sql_and_values(
                        backend,
                        select_receipt_by_delivery_id_sql(backend, true),
                        vec![
                            uuid_value(identity.delivery_id, backend),
                            identity.consumer_group.clone().into(),
                        ],
                    ))
                    .await
                    .map_err(storage_error)?
                {
                    decode_and_validate_receipt(&row, identity, backend)?;
                    return Err(ConsumerPoisonReceiptError::Storage(
                        "matching delivery UUID had mismatched source coordinates".to_owned(),
                    ));
                }
                return Err(ConsumerPoisonReceiptError::Storage(
                    "reserved consumer poison receipt disappeared before claim".to_owned(),
                ));
            }
        };
        let receipt = decode_and_validate_receipt(&row, identity, backend)?;
        match receipt.state {
            ConsumerPoisonReceiptState::Published => {
                return Ok(ConsumerPoisonPublishClaim::AlreadyPublished);
            }
            ConsumerPoisonReceiptState::Acknowledged => {
                return Ok(ConsumerPoisonPublishClaim::AlreadyAcknowledged);
            }
            ConsumerPoisonReceiptState::Publishing => {
                return if publishing_claim_expired(&row)? {
                    Ok(ConsumerPoisonPublishClaim::ReconciliationRequired)
                } else {
                    Ok(ConsumerPoisonPublishClaim::Busy)
                };
            }
            ConsumerPoisonReceiptState::Reserved => {}
        }

        let mut values = vec![
            uuid_value(publisher_id, backend),
            i64::try_from(lease_seconds)
                .map_err(|_| ConsumerPoisonReceiptError::InvalidIdentity {
                    field: "lease_duration",
                    reason: "is out of range",
                })?
                .into(),
        ];
        values.extend(source_key_values(identity));
        values.push(uuid_value(identity.publication_id(), backend));
        let claimed = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                claim_receipt_sql(backend),
                values,
            ))
            .await
            .map_err(storage_error)?;
        if claimed.rows_affected() == 1 {
            return Ok(ConsumerPoisonPublishClaim::Claimed);
        }

        let current = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_by_source_sql(backend, true),
                source_key_values(identity),
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                ConsumerPoisonReceiptError::Storage(
                    "consumer poison receipt disappeared after failed claim".to_owned(),
                )
            })?;
        // The expiry flag belongs to the SQL row, not the decoded neutral
        // receipt (which intentionally exposes no lease or publisher data).
        // Read it before transforming QueryResult into ConsumerPoisonReceipt.
        let publishing_expired = publishing_claim_expired(&current)?;
        let current = decode_and_validate_receipt(&current, identity, backend)?;
        Ok(match current.state {
            ConsumerPoisonReceiptState::Published => ConsumerPoisonPublishClaim::AlreadyPublished,
            ConsumerPoisonReceiptState::Acknowledged => {
                ConsumerPoisonPublishClaim::AlreadyAcknowledged
            }
            ConsumerPoisonReceiptState::Reserved => ConsumerPoisonPublishClaim::Busy,
            ConsumerPoisonReceiptState::Publishing => {
                if publishing_expired {
                    ConsumerPoisonPublishClaim::ReconciliationRequired
                } else {
                    ConsumerPoisonPublishClaim::Busy
                }
            }
        })
    }

    /// Releases a claim only if the caller has definitive evidence that no
    /// external publication was attempted. Never call this after an Iggy send
    /// returned an error or lost its response: that outcome is ambiguous and
    /// needs effect-owner reconciliation instead of automatic retry.
    pub async fn release_claim(
        &self,
        identity: &ConsumerPoisonIdentity,
        publisher_id: Uuid,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let mut values = vec![uuid_value(publisher_id, backend)];
        values.extend(source_key_values(identity));
        values.extend(exact_identity_values(identity, backend));
        let updated = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                release_claim_sql(backend),
                values,
            ))
            .await
            .map_err(storage_error)?;
        if updated.rows_affected() == 0 {
            // Preserve idempotent release, but never hide an identity conflict.
            self.find(identity).await.map(|_| ())?;
        }
        Ok(())
    }

    pub async fn mark_published(
        &self,
        identity: &ConsumerPoisonIdentity,
        publisher_id: Uuid,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let mut values = vec![uuid_value(publisher_id, backend)];
        values.extend(source_key_values(identity));
        values.extend(exact_identity_values(identity, backend));
        let updated = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                mark_published_sql(backend),
                values,
            ))
            .await
            .map_err(storage_error)?;
        if updated.rows_affected() == 1 {
            return Ok(());
        }
        match self.find(identity).await?.map(|receipt| receipt.state) {
            Some(
                ConsumerPoisonReceiptState::Published | ConsumerPoisonReceiptState::Acknowledged,
            ) => Ok(()),
            _ => Err(ConsumerPoisonReceiptError::ClaimLost),
        }
    }

    pub async fn mark_acknowledged(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let mut values = source_key_values(identity);
        values.extend(exact_identity_values(identity, backend));
        let updated = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                backend,
                mark_acknowledged_sql(backend),
                values,
            ))
            .await
            .map_err(storage_error)?;
        if updated.rows_affected() == 1 {
            return Ok(());
        }
        match self.find(identity).await?.map(|receipt| receipt.state) {
            Some(ConsumerPoisonReceiptState::Acknowledged) => Ok(()),
            _ => Err(ConsumerPoisonReceiptError::ClaimLost),
        }
    }
}

fn decode_and_validate_receipt(
    row: &QueryResult,
    identity: &ConsumerPoisonIdentity,
    backend: DbBackend,
) -> Result<ConsumerPoisonReceipt, ConsumerPoisonReceiptError> {
    let stored_delivery_id = stored_uuid(row, "delivery_id", backend)?;
    let stored_group: String = row.try_get("", "consumer_group").map_err(storage_error)?;
    let stored_stream: String = row.try_get("", "source_stream").map_err(storage_error)?;
    let stored_topic: String = row.try_get("", "source_topic").map_err(storage_error)?;
    let stored_partition: i64 = row.try_get("", "source_partition").map_err(storage_error)?;
    let stored_offset: i64 = row.try_get("", "source_offset").map_err(storage_error)?;
    let stored_payload: Vec<u8> = row.try_get("", "payload").map_err(storage_error)?;
    if stored_delivery_id != identity.delivery_id
        || stored_group != identity.consumer_group
        || stored_stream != identity.source_stream
        || stored_topic != identity.source_topic
        || stored_partition != i64::from(identity.source_partition)
        || stored_offset != source_offset_i64(identity.source_offset)?
        || stored_payload != identity.payload
    {
        return Err(ConsumerPoisonReceiptError::IdentityConflict);
    }
    let state: String = row.try_get("", "state").map_err(storage_error)?;
    let stable_error_code: String = row
        .try_get("", "stable_error_code")
        .map_err(storage_error)?;
    let first_delivery_attempt_count: i64 = row
        .try_get("", "delivery_attempt_count")
        .map_err(storage_error)?;
    let first_delivery_attempt_count =
        u32::try_from(first_delivery_attempt_count).map_err(|_| {
            ConsumerPoisonReceiptError::Storage(
                "stored consumer poison delivery attempt count is invalid".to_owned(),
            )
        })?;
    Ok(ConsumerPoisonReceipt {
        state: ConsumerPoisonReceiptState::parse(&state)?,
        publication_id: stored_uuid(row, "publication_id", backend)?,
        stable_error_code,
        first_delivery_attempt_count,
    })
}

fn validate_identity_part(
    field: &'static str,
    value: &str,
) -> Result<(), ConsumerPoisonReceiptError> {
    if value.is_empty() {
        return Err(ConsumerPoisonReceiptError::InvalidIdentity {
            field,
            reason: "must not be empty",
        });
    }
    if value.trim() != value {
        return Err(ConsumerPoisonReceiptError::InvalidIdentity {
            field,
            reason: "must not have surrounding whitespace",
        });
    }
    if value.len() > MAX_IDENTITY_BYTES {
        return Err(ConsumerPoisonReceiptError::InvalidIdentity {
            field,
            reason: "exceeds the durable receipt limit",
        });
    }
    if value.chars().any(char::is_control) {
        return Err(ConsumerPoisonReceiptError::InvalidIdentity {
            field,
            reason: "must not contain control characters",
        });
    }
    Ok(())
}

fn validate_lease_duration(lease_duration: Duration) -> Result<u64, ConsumerPoisonReceiptError> {
    if lease_duration.subsec_nanos() != 0 {
        return Err(ConsumerPoisonReceiptError::InvalidIdentity {
            field: "lease_duration",
            reason: "must be a whole number of seconds",
        });
    }
    let seconds = lease_duration.as_secs();
    if seconds == 0 || seconds > MAX_LEASE_SECONDS {
        return Err(ConsumerPoisonReceiptError::InvalidIdentity {
            field: "lease_duration",
            reason: "must be between 1 and 86400 seconds",
        });
    }
    Ok(seconds)
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), ConsumerPoisonReceiptError> {
    match backend {
        DbBackend::Postgres => Ok(()),
        DbBackend::Sqlite if cfg!(test) => Ok(()),
        backend => Err(ConsumerPoisonReceiptError::Storage(format!(
            "consumer poison receipts do not support {backend:?}"
        ))),
    }
}

fn storage_error(error: impl std::fmt::Display) -> ConsumerPoisonReceiptError {
    ConsumerPoisonReceiptError::Storage(error.to_string())
}

fn placeholder_prefix(backend: DbBackend) -> &'static str {
    match backend {
        DbBackend::Postgres => "$",
        DbBackend::Sqlite | _ => "?",
    }
}

fn uuid_value(value: Uuid, backend: DbBackend) -> SqlValue {
    match backend {
        DbBackend::Postgres => value.into(),
        DbBackend::Sqlite | _ => value.to_string().into(),
    }
}

fn stored_uuid(
    row: &QueryResult,
    column: &str,
    backend: DbBackend,
) -> Result<Uuid, ConsumerPoisonReceiptError> {
    match backend {
        DbBackend::Postgres => row.try_get("", column).map_err(storage_error),
        DbBackend::Sqlite | _ => {
            let value: String = row.try_get("", column).map_err(storage_error)?;
            Uuid::parse_str(&value).map_err(storage_error)
        }
    }
}

fn source_offset_i64(offset: u64) -> Result<i64, ConsumerPoisonReceiptError> {
    i64::try_from(offset).map_err(|_| ConsumerPoisonReceiptError::InvalidIdentity {
        field: "source_offset",
        reason: "exceeds the durable receipt range",
    })
}

fn source_offset_value(offset: u64) -> Result<SqlValue, ConsumerPoisonReceiptError> {
    Ok(source_offset_i64(offset)?.into())
}

fn source_key_values(identity: &ConsumerPoisonIdentity) -> Vec<SqlValue> {
    let offset_i64 = identity.source_offset.min(i64::MAX as u64) as i64;
    vec![
        identity.consumer_group.clone().into(),
        identity.source_stream.clone().into(),
        identity.source_topic.clone().into(),
        i64::from(identity.source_partition).into(),
        offset_i64.into(),
    ]
}

// Source coordinates locate a receipt; the immutable UUID and exact bytes
// authorize its state transition. Include both in the atomic UPDATE predicate.
fn exact_identity_values(identity: &ConsumerPoisonIdentity, backend: DbBackend) -> Vec<SqlValue> {
    vec![
        uuid_value(identity.delivery_id, backend),
        identity.payload.clone().into(),
    ]
}

fn insert_receipt_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "INSERT INTO iggy_consumer_poison_receipts (delivery_id, consumer_group, source_stream, source_topic, source_partition, source_offset, payload, stable_error_code, delivery_attempt_count, publication_id, state) VALUES ({prefix}1, {prefix}2, {prefix}3, {prefix}4, {prefix}5, {prefix}6, {prefix}7, {prefix}8, {prefix}9, {prefix}10, 'reserved') ON CONFLICT DO NOTHING"
    )
}

fn publishing_claim_expired(row: &QueryResult) -> Result<bool, ConsumerPoisonReceiptError> {
    row.try_get("", "publishing_claim_expired")
        .map_err(storage_error)
}

// Keep the receipt decoder's integer widths identical on PostgreSQL and SQLite.
const RECEIPT_COLUMNS: &str = "delivery_id, publication_id, consumer_group, source_stream, source_topic, \
    CAST(source_partition AS BIGINT) AS source_partition, source_offset, payload, stable_error_code, \
    CAST(delivery_attempt_count AS BIGINT) AS delivery_attempt_count, state";

fn select_receipt_by_source_sql(backend: DbBackend, lock: bool) -> String {
    let prefix = placeholder_prefix(backend);
    let lock = row_lock(backend, lock);
    format!(
        "SELECT {RECEIPT_COLUMNS}, COALESCE(state = 'publishing' AND lease_expires_at <= CURRENT_TIMESTAMP, FALSE) AS publishing_claim_expired FROM iggy_consumer_poison_receipts WHERE consumer_group = {prefix}1 AND source_stream = {prefix}2 AND source_topic = {prefix}3 AND source_partition = {prefix}4 AND source_offset = {prefix}5 LIMIT 1{lock}"
    )
}

fn select_receipt_by_delivery_id_sql(backend: DbBackend, lock: bool) -> String {
    let prefix = placeholder_prefix(backend);
    let lock = row_lock(backend, lock);
    format!(
        "SELECT {RECEIPT_COLUMNS} FROM iggy_consumer_poison_receipts WHERE delivery_id = {prefix}1 AND consumer_group = {prefix}2 LIMIT 1{lock}"
    )
}

fn row_lock(backend: DbBackend, lock: bool) -> &'static str {
    if lock && backend == DbBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    }
}

// Only unissued reservations may be claimed. The lease on 'publishing'
// bounds ownership observation, but its expiry is NOT proof that an external
// Iggy send failed or that its previous publisher stopped. Recovering an
// ambiguous send requires owner reconciliation, never lease-based replay.
fn claim_receipt_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    let lease_expires = lease_expires_expression(backend, 2);
    format!(
        "UPDATE iggy_consumer_poison_receipts SET state = 'publishing', publisher_id = {prefix}1, lease_expires_at = {lease_expires}, publication_id = {prefix}8, updated_at = CURRENT_TIMESTAMP WHERE consumer_group = {prefix}3 AND source_stream = {prefix}4 AND source_topic = {prefix}5 AND source_partition = {prefix}6 AND source_offset = {prefix}7 AND state = 'reserved'"
    )
}

fn release_claim_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "UPDATE iggy_consumer_poison_receipts SET state = 'reserved', publisher_id = NULL, lease_expires_at = NULL, updated_at = CURRENT_TIMESTAMP WHERE publisher_id = {prefix}1 AND consumer_group = {prefix}2 AND source_stream = {prefix}3 AND source_topic = {prefix}4 AND source_partition = {prefix}5 AND source_offset = {prefix}6 AND delivery_id = {prefix}7 AND payload = {prefix}8 AND state = 'publishing'"
    )
}

fn mark_published_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "UPDATE iggy_consumer_poison_receipts SET state = 'published', publisher_id = NULL, lease_expires_at = NULL, published_at = COALESCE(published_at, CURRENT_TIMESTAMP), updated_at = CURRENT_TIMESTAMP WHERE publisher_id = {prefix}1 AND consumer_group = {prefix}2 AND source_stream = {prefix}3 AND source_topic = {prefix}4 AND source_partition = {prefix}5 AND source_offset = {prefix}6 AND delivery_id = {prefix}7 AND payload = {prefix}8 AND state = 'publishing'"
    )
}

fn mark_acknowledged_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "UPDATE iggy_consumer_poison_receipts SET state = 'acknowledged', acknowledged_at = COALESCE(acknowledged_at, CURRENT_TIMESTAMP), updated_at = CURRENT_TIMESTAMP WHERE consumer_group = {prefix}1 AND source_stream = {prefix}2 AND source_topic = {prefix}3 AND source_partition = {prefix}4 AND source_offset = {prefix}5 AND delivery_id = {prefix}6 AND payload = {prefix}7 AND state IN ('published', 'acknowledged')"
    )
}

fn lease_expires_expression(backend: DbBackend, parameter: usize) -> String {
    let prefix = placeholder_prefix(backend);
    match backend {
        DbBackend::Postgres => {
            format!("CURRENT_TIMESTAMP + ({prefix}{parameter} * INTERVAL '1 second')")
        }
        DbBackend::Sqlite | _ => {
            format!("datetime('now', '+' || {prefix}{parameter} || ' seconds')")
        }
    }
}

#[cfg(test)]
mod tests {
    use sea_orm::Database;

    use super::*;

    fn identity(
        delivery_id: Uuid,
        source_partition: u32,
        source_offset: u64,
        payload: Vec<u8>,
    ) -> ConsumerPoisonIdentity {
        ConsumerPoisonIdentity::new(
            delivery_id,
            "rustok-social-graph-index",
            "rustok",
            "domain",
            source_partition,
            source_offset,
            payload,
        )
        .unwrap()
    }

    async fn sqlite_store() -> ConsumerPoisonReceiptStore {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE iggy_consumer_poison_receipts (\
                delivery_id TEXT NOT NULL,\
                publication_id TEXT NOT NULL,\
                consumer_group TEXT NOT NULL,\
                source_stream TEXT NOT NULL,\
                source_topic TEXT NOT NULL,\
                source_partition INTEGER NOT NULL,\
                source_offset INTEGER NOT NULL,\
                payload BLOB NOT NULL,\
                stable_error_code TEXT NOT NULL,\
                delivery_attempt_count INTEGER NOT NULL,\
                state TEXT NOT NULL,\
                publisher_id TEXT,\
                lease_expires_at TEXT,\
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                published_at TEXT,\
                acknowledged_at TEXT,\
                PRIMARY KEY (consumer_group, delivery_id),\
                UNIQUE (consumer_group, source_stream, source_topic, source_partition, source_offset)\
            );",
        )
        .await
        .unwrap();
        ConsumerPoisonReceiptStore::new(db)
    }

    #[test]
    fn identity_is_immutable_and_empty_payload_is_valid() {
        let identity = identity(Uuid::from_u128(7), 1, 42, Vec::new());
        assert_eq!(identity.delivery_id(), Uuid::from_u128(7));
        assert_eq!(identity.source_offset(), 42);
        assert!(identity.payload().is_empty());
        assert!(
            ConsumerPoisonIdentity::new(Uuid::nil(), "group", "stream", "topic", 1, 1, vec![1],)
                .is_err()
        );
    }

    #[tokio::test]
    async fn claim_publish_and_acknowledge_are_idempotent() {
        let store = sqlite_store().await;
        let identity = identity(Uuid::new_v4(), 1, 42, vec![1, 2, 3]);
        let first_publisher = Uuid::new_v4();
        let second_publisher = Uuid::new_v4();
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "iggy.contract.decode_invalid",
                    1,
                    first_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::Claimed
        );
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "iggy.contract.schema_invalid",
                    2,
                    second_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::Busy
        );
        let retained = store.find(&identity).await.unwrap().unwrap();
        assert_eq!(retained.stable_error_code, "iggy.contract.decode_invalid");
        assert_eq!(retained.first_delivery_attempt_count, 1);
        store
            .mark_published(&identity, first_publisher)
            .await
            .unwrap();
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "iggy.contract.schema_invalid",
                    3,
                    second_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::AlreadyPublished
        );
        store.mark_acknowledged(&identity).await.unwrap();
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "iggy.contract.decode_invalid",
                    4,
                    second_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::AlreadyAcknowledged
        );
    }

    #[tokio::test]
    async fn expired_publishing_lease_cannot_authorize_second_broker_send() {
        use sea_orm::ConnectionTrait;

        let store = sqlite_store().await;
        let delivery = identity(Uuid::new_v4(), 1, 37, vec![4, 5, 6]);
        let first_publisher = Uuid::new_v4();
        let other_publisher = Uuid::new_v4();
        assert_eq!(
            store
                .reserve_and_claim(
                    &delivery,
                    "iggy.contract.decode_invalid",
                    1,
                    first_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::Claimed
        );

        // Simulate a crash after the broker accepted an external send but
        // before the worker persisted its acknowledgement of that send.
        // The lease alone cannot distinguish such a send from a failed one.
        store
            .db
            .execute_unprepared(
                "UPDATE iggy_consumer_poison_receipts SET lease_expires_at = '2000-01-01 00:00:00' WHERE state = 'publishing'",
            )
            .await
            .unwrap();

        assert_eq!(
            store
                .reserve_and_claim(
                    &delivery,
                    "iggy.contract.decode_invalid",
                    2,
                    other_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::ReconciliationRequired,
            "expired claim must require reconciliation rather than duplicate a broker effect"
        );

        // A late response for the original fenced publisher can still settle
        // the source receipt, so a subsequent delivery can be acknowledged.
        store
            .mark_published(&delivery, first_publisher)
            .await
            .unwrap();
        assert_eq!(
            store
                .reserve_and_claim(
                    &delivery,
                    "iggy.contract.decode_invalid",
                    3,
                    other_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            ConsumerPoisonPublishClaim::AlreadyPublished
        );
    }

    #[tokio::test]
    async fn same_source_coordinates_reject_different_identity_or_bytes() {
        let store = sqlite_store().await;
        let original = identity(Uuid::new_v4(), 1, 42, vec![1, 2, 3]);
        store
            .reserve_and_claim(
                &original,
                "iggy.contract.decode_invalid",
                1,
                Uuid::new_v4(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        let conflicting = identity(Uuid::new_v4(), 1, 42, vec![9, 9, 9]);
        assert!(matches!(
            store.find(&conflicting).await,
            Err(ConsumerPoisonReceiptError::IdentityConflict)
        ));
    }

    #[tokio::test]
    async fn conflicting_identity_cannot_settle_or_release_a_receipt() {
        let store = sqlite_store().await;
        let delivery_id = Uuid::new_v4();
        let original = identity(delivery_id, 1, 42, vec![1, 2, 3]);
        let publisher = Uuid::new_v4();
        store
            .reserve_and_claim(
                &original,
                "iggy.contract.decode_invalid",
                1,
                publisher,
                Duration::from_secs(30),
            )
            .await
            .unwrap();

        let conflicts = [
            identity(delivery_id, 1, 42, vec![9]),
            identity(Uuid::new_v4(), 1, 42, vec![1, 2, 3]),
        ];
        for conflicting in &conflicts {
            assert!(matches!(
                store.release_claim(conflicting, publisher).await,
                Err(ConsumerPoisonReceiptError::IdentityConflict)
            ));
            assert!(matches!(
                store.mark_published(conflicting, publisher).await,
                Err(ConsumerPoisonReceiptError::IdentityConflict)
            ));
        }
        assert_eq!(
            store.find(&original).await.unwrap().unwrap().state,
            ConsumerPoisonReceiptState::Publishing
        );

        store.mark_published(&original, publisher).await.unwrap();
        for conflicting in &conflicts {
            assert!(matches!(
                store.mark_acknowledged(conflicting).await,
                Err(ConsumerPoisonReceiptError::IdentityConflict)
            ));
        }
        assert_eq!(
            store.find(&original).await.unwrap().unwrap().state,
            ConsumerPoisonReceiptState::Published
        );
        store.mark_acknowledged(&original).await.unwrap();
        assert_eq!(
            store.find(&original).await.unwrap().unwrap().state,
            ConsumerPoisonReceiptState::Acknowledged
        );
    }

    #[tokio::test]
    async fn independent_groups_claim_and_settle_the_same_physical_delivery() {
        let store = sqlite_store().await;
        let first = identity(Uuid::new_v4(), 1, 42, vec![1, 2, 3]);
        let second = ConsumerPoisonIdentity::new(
            first.delivery_id(),
            "forum",
            "rustok",
            "domain",
            1,
            42,
            vec![1, 2, 3],
        )
        .unwrap();
        let first_publisher = Uuid::new_v4();
        let second_publisher = Uuid::new_v4();
        assert_ne!(first.publication_id(), second.publication_id());
        for (delivery, publisher) in [(&first, first_publisher), (&second, second_publisher)] {
            assert_eq!(
                store
                    .reserve_and_claim(
                        delivery,
                        "iggy.contract.decode_invalid",
                        1,
                        publisher,
                        Duration::from_secs(30)
                    )
                    .await
                    .unwrap(),
                ConsumerPoisonPublishClaim::Claimed
            );
            assert_eq!(
                store.find(delivery).await.unwrap().unwrap().publication_id,
                delivery.publication_id()
            );
        }
        store.mark_published(&first, first_publisher).await.unwrap();
        store.mark_acknowledged(&first).await.unwrap();
        assert_eq!(
            store.find(&second).await.unwrap().unwrap().state,
            ConsumerPoisonReceiptState::Publishing
        );
        store
            .mark_published(&second, second_publisher)
            .await
            .unwrap();
        store.mark_acknowledged(&second).await.unwrap();
    }

    #[tokio::test]
    async fn same_delivery_id_rejects_different_source_coordinates() {
        let store = sqlite_store().await;
        let delivery_id = Uuid::new_v4();
        let original = identity(delivery_id, 1, 42, Vec::new());
        store
            .reserve_and_claim(
                &original,
                "iggy.contract.decode_invalid",
                1,
                Uuid::new_v4(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        let conflicting = identity(delivery_id, 2, 43, Vec::new());
        assert!(matches!(
            store
                .reserve_and_claim(
                    &conflicting,
                    "iggy.contract.decode_invalid",
                    1,
                    Uuid::new_v4(),
                    Duration::from_secs(30),
                )
                .await,
            Err(ConsumerPoisonReceiptError::IdentityConflict)
        ));
    }
}

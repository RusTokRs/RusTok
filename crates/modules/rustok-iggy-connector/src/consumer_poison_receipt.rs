use std::time::Duration;

use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait, Value as SqlValue,
};
use uuid::Uuid;

use rustok_iggy_connector_ports::{
    ConsumerPoisonClaimProjection, ConsumerPoisonIdentity, ConsumerPoisonLookupProjection,
    ConsumerPoisonPublishClaim, ConsumerPoisonReceipt, ConsumerPoisonReceiptError,
    ConsumerPoisonReceiptPort, ConsumerPoisonReceiptState, SharedConsumerPoisonClaimGuard,
    source_offset_i64, validate_identity_part, validate_lease_duration,
};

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
async fn fence_owner_poison_claim(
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

async fn verify_complete_visibility_on(
    transaction: &DatabaseTransaction,
) -> Result<(), ConsumerPoisonReceiptError> {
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
    Ok(())
}

async fn verify_complete_terminal_inventory_on(
    transaction: &DatabaseTransaction,
) -> Result<(), ConsumerPoisonReceiptError> {
    verify_complete_visibility_on(transaction).await?;
    let backend = transaction.get_database_backend();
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
    Ok(())
}

/// Native selected transaction authority; all checks run on the caller's
/// transaction with the connector's original lock/fence implementations.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeConsumerPoisonTransaction;

#[async_trait::async_trait]
impl rustok_iggy_connector_ports::NeutralReceiptReconciliationPort<DatabaseTransaction>
    for NativeConsumerPoisonTransaction
{
    async fn verify_reconciliation_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &rustok_iggy_connector_ports::NeutralReceiptReconciliation,
    ) -> Result<
        rustok_iggy_connector_ports::NeutralReceiptReconciliationProof,
        ConsumerPoisonReceiptError,
    > {
        use rustok_iggy_connector_ports::{
            NeutralReceiptReconciliation as Request, NeutralReceiptReconciliationProof,
        };
        request.validate()?;
        match request {
            Request::BeforeRelease {
                historical_tails,
                target_groups,
            } => {
                ConsumerPoisonReceiptStore::verify_global_rebind_receipts_on(
                    transaction,
                    historical_tails,
                    target_groups,
                )
                .await?
            }
            Request::AfterRelease {
                historical_tails,
                current_tails,
                current_groups,
            } => {
                ConsumerPoisonReceiptStore::verify_released_rebind_receipts_on(
                    transaction,
                    historical_tails,
                    current_tails,
                    current_groups,
                )
                .await?
            }
        }
        Ok(NeutralReceiptReconciliationProof(request.clone()))
    }
}

#[async_trait::async_trait]
impl rustok_iggy_connector_ports::ConsumerPoisonSourceFencePort<DatabaseTransaction>
    for NativeConsumerPoisonTransaction
{
    async fn fence_owner_choice_on(
        &self,
        transaction: &DatabaseTransaction,
        source: &rustok_iggy_connector_ports::NeutralSourceCoordinate,
    ) -> Result<rustok_iggy_connector_ports::NeutralSourceCoordinate, ConsumerPoisonReceiptError>
    {
        source.validate()?;
        fence_owner_poison_claim(
            transaction,
            &source.consumer_group,
            &source.stream,
            &source.topic,
            source.partition,
            source.offset,
        )
        .await?;
        Ok(source.clone())
    }
}

#[async_trait::async_trait]
impl rustok_iggy_connector_ports::NeutralGroupReceiptPort<DatabaseTransaction>
    for NativeConsumerPoisonTransaction
{
    async fn check_on(
        &self,
        transaction: &DatabaseTransaction,
        request: &rustok_iggy_connector_ports::NeutralGroupReceiptCheck,
    ) -> Result<rustok_iggy_connector_ports::NeutralGroupReceiptProof, ConsumerPoisonReceiptError>
    {
        use rustok_iggy_connector_ports::{
            NeutralGroupReceiptCheck as Check, NeutralGroupReceiptProof,
        };
        request.validate()?;
        let present = match request {
            Check::LockInventory => {
                ConsumerPoisonReceiptStore::lock_receipts_for_offline_reconciliation_on(
                    transaction,
                )
                .await?;
                verify_complete_visibility_on(transaction).await?;
                None
            }
            Check::History { group } => {
                if transaction.get_database_backend() == DbBackend::Postgres {
                    verify_complete_visibility_on(transaction).await?;
                }
                Some(
                    ConsumerPoisonReceiptStore::has_receipts_for_group_on(transaction, group)
                        .await?,
                )
            }
            Check::Pending { group } => {
                ConsumerPoisonReceiptStore::lock_receipts_for_offline_reconciliation_on(
                    transaction,
                )
                .await?;
                verify_complete_visibility_on(transaction).await?;
                Some(
                    ConsumerPoisonReceiptStore::has_unacknowledged_receipts_for_group_on(
                        transaction,
                        group,
                    )
                    .await?,
                )
            }
            Check::WithinBoundary {
                group,
                stream,
                topic,
                tails,
            } => {
                ConsumerPoisonReceiptStore::lock_receipts_for_offline_reconciliation_on(
                    transaction,
                )
                .await?;
                verify_complete_visibility_on(transaction).await?;
                ConsumerPoisonReceiptStore::verify_receipts_within_boundary_on(
                    transaction,
                    group,
                    stream,
                    topic,
                    tails,
                )
                .await?;
                None
            }
        };
        Ok(NeutralGroupReceiptProof {
            request: request.clone(),
            present,
        })
    }
}

/// Durable neutral result store for malformed broker deliveries.
///
/// It owns persistence and state transitions only. It does not publish to a broker,
/// acknowledge a source cursor, decode tenant/event identity, or choose consumer policy.
#[derive(Clone)]
pub struct ConsumerPoisonReceiptStore {
    db: DatabaseConnection,
    claim_guard: Option<SharedConsumerPoisonClaimGuard<DatabaseTransaction>>,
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
    async fn lock_receipts_for_offline_reconciliation_on(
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
    async fn has_receipts_for_group_on(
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
    async fn has_unacknowledged_receipts_for_group_on(
        transaction: &DatabaseTransaction,
        group: &str,
    ) -> Result<bool, ConsumerPoisonReceiptError> {
        validate_identity_part("consumer_group", group)?;
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        Ok(transaction.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT 1 FROM iggy_consumer_poison_receipts WHERE consumer_group = {prefix}1 AND (state IS DISTINCT FROM 'acknowledged' OR published_at IS NULL OR acknowledged_at IS NULL OR publisher_id IS NOT NULL OR lease_expires_at IS NOT NULL OR source_partition <= 0 OR source_offset < 0) LIMIT 1"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?.is_some())
    }

    /// Verify that retained physical neutral decisions are covered by the
    /// observed source tails. The caller must already hold receipt write
    /// exclusion. This does not prove the bytes of a broker message.
    async fn verify_receipts_within_boundary_on(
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
    /// route rebind. This operation acquires offline receipt write exclusion
    /// on the caller's transaction and checks observed old tails and every target group. Unknown historical
    /// coordinates fail closed; target groups must not reuse a group with
    /// physical history because neutral keys do not contain a route fingerprint.
    async fn verify_global_rebind_receipts_on(
        transaction: &DatabaseTransaction,
        old_tails: &std::collections::BTreeMap<(String, String, String, u32), u64>,
        target_groups: &std::collections::BTreeSet<String>,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        Self::lock_receipts_for_offline_reconciliation_on(transaction).await?;
        let backend = transaction.get_database_backend();
        verify_complete_terminal_inventory_on(transaction).await?;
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
    async fn verify_released_rebind_receipts_on(
        transaction: &DatabaseTransaction,
        historical_tails: &std::collections::BTreeMap<(String, String, String, u32), u64>,
        current_tails: &std::collections::BTreeMap<(String, String, String, u32), u64>,
        current_groups: &std::collections::BTreeSet<String>,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        Self::lock_receipts_for_offline_reconciliation_on(transaction).await?;
        let backend = transaction.get_database_backend();
        verify_complete_terminal_inventory_on(transaction).await?;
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
    pub fn with_claim_guard(
        mut self,
        guard: SharedConsumerPoisonClaimGuard<DatabaseTransaction>,
    ) -> Self {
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
    ) -> Result<ConsumerPoisonClaimProjection, ConsumerPoisonReceiptError> {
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
                if let Err(error) = claim.validate(identity, publisher_id) {
                    transaction.rollback().await.map_err(storage_error)?;
                    return Err(error);
                }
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
    ) -> Result<ConsumerPoisonClaimProjection, ConsumerPoisonReceiptError> {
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
            let admitted = guard.check(transaction, identity).await?;
            if &admitted != identity {
                return Err(ConsumerPoisonReceiptError::IdentityConflict);
            }
        }

        // Within a consumer group, a deterministic delivery UUID binds one source delivery.
        // Check it before insert so a UUID collision is a terminal identity conflict,
        // not a retryable storage failure hidden behind ON CONFLICT DO NOTHING.
        if let Some(row) = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_by_delivery_id_sql(backend, true),
                vec![
                    uuid_value(identity.delivery_id(), backend),
                    identity.consumer_group().to_owned().into(),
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
                    uuid_value(identity.delivery_id(), backend),
                    identity.consumer_group().to_owned().into(),
                    identity.source_stream().to_owned().into(),
                    identity.source_topic().to_owned().into(),
                    i64::from(identity.source_partition()).into(),
                    source_offset_value(identity.source_offset())?,
                    identity.payload().to_vec().into(),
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
                            uuid_value(identity.delivery_id(), backend),
                            identity.consumer_group().to_owned().into(),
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
        let claim = match receipt.state {
            ConsumerPoisonReceiptState::Published => {
                Some(ConsumerPoisonPublishClaim::AlreadyPublished)
            }
            ConsumerPoisonReceiptState::Acknowledged => {
                Some(ConsumerPoisonPublishClaim::AlreadyAcknowledged)
            }
            ConsumerPoisonReceiptState::Publishing => Some(if publishing_claim_expired(&row)? {
                ConsumerPoisonPublishClaim::ReconciliationRequired
            } else {
                ConsumerPoisonPublishClaim::Busy
            }),
            ConsumerPoisonReceiptState::Reserved => None,
        };
        if let Some(claim) = claim {
            return Ok(ConsumerPoisonClaimProjection {
                claim,
                receipt,
                publisher_id,
            });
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
        if claimed.rows_affected() == 1 {
            let stored_publisher = stored_uuid(&current, "publisher_id", backend)?;
            let receipt = decode_and_validate_receipt(&current, identity, backend)?;
            if stored_publisher != publisher_id {
                return Err(ConsumerPoisonReceiptError::IdentityConflict);
            }
            return Ok(ConsumerPoisonClaimProjection {
                claim: ConsumerPoisonPublishClaim::Claimed,
                receipt,
                publisher_id,
            });
        }
        let current = decode_and_validate_receipt(&current, identity, backend)?;
        let claim = match current.state {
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
        };
        Ok(ConsumerPoisonClaimProjection {
            claim,
            receipt: current,
            publisher_id,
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

#[async_trait::async_trait]
impl ConsumerPoisonReceiptPort for ConsumerPoisonReceiptStore {
    async fn find(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<ConsumerPoisonLookupProjection, ConsumerPoisonReceiptError> {
        Ok(ConsumerPoisonLookupProjection {
            identity: identity.clone(),
            receipt: Self::find(self, identity).await?,
        })
    }

    async fn reserve_and_claim(
        &self,
        identity: &ConsumerPoisonIdentity,
        stable_error_code: &str,
        observed_delivery_attempt_count: u32,
        publisher_id: Uuid,
        lease_duration: Duration,
    ) -> Result<ConsumerPoisonClaimProjection, ConsumerPoisonReceiptError> {
        Self::reserve_and_claim(
            self,
            identity,
            stable_error_code,
            observed_delivery_attempt_count,
            publisher_id,
            lease_duration,
        )
        .await
    }

    async fn mark_published(
        &self,
        identity: &ConsumerPoisonIdentity,
        publisher_id: Uuid,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        Self::mark_published(self, identity, publisher_id).await
    }

    async fn mark_acknowledged(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        Self::mark_acknowledged(self, identity).await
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
    if stored_delivery_id != identity.delivery_id()
        || stored_group != identity.consumer_group()
        || stored_stream != identity.source_stream()
        || stored_topic != identity.source_topic()
        || stored_partition != i64::from(identity.source_partition())
        || stored_offset != source_offset_i64(identity.source_offset())?
        || stored_payload != identity.payload()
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
    let receipt = ConsumerPoisonReceipt {
        identity: identity.clone(),
        state: ConsumerPoisonReceiptState::parse(&state)?,
        publication_id: stored_uuid(row, "publication_id", backend)?,
        stable_error_code,
        first_delivery_attempt_count,
    };
    receipt.validate(identity)?;
    Ok(receipt)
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

fn source_offset_value(offset: u64) -> Result<SqlValue, ConsumerPoisonReceiptError> {
    Ok(source_offset_i64(offset)?.into())
}

fn source_key_values(identity: &ConsumerPoisonIdentity) -> Vec<SqlValue> {
    let offset_i64 = identity.source_offset().min(i64::MAX as u64) as i64;
    vec![
        identity.consumer_group().to_owned().into(),
        identity.source_stream().to_owned().into(),
        identity.source_topic().to_owned().into(),
        i64::from(identity.source_partition()).into(),
        offset_i64.into(),
    ]
}

// Source coordinates locate a receipt; the immutable UUID and exact bytes
// authorize its state transition. Include both in the atomic UPDATE predicate.
fn exact_identity_values(identity: &ConsumerPoisonIdentity, backend: DbBackend) -> Vec<SqlValue> {
    vec![
        uuid_value(identity.delivery_id(), backend),
        identity.payload().to_vec().into(),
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
    CAST(delivery_attempt_count AS BIGINT) AS delivery_attempt_count, state, publisher_id";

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

    struct ForeignOwnerGuard(ConsumerPoisonIdentity);

    #[async_trait::async_trait]
    impl rustok_iggy_connector_ports::ConsumerPoisonClaimGuard<DatabaseTransaction>
        for ForeignOwnerGuard
    {
        async fn check(
            &self,
            _: &DatabaseTransaction,
            _: &ConsumerPoisonIdentity,
        ) -> Result<ConsumerPoisonIdentity, ConsumerPoisonReceiptError> {
            Ok(self.0.clone())
        }
    }

    #[tokio::test]
    async fn substituted_owner_guard_admission_does_not_reserve() {
        let source = identity(Uuid::new_v4(), 1, 42, vec![1]);
        let foreign = identity(source.delivery_id(), 1, 42, vec![2]);
        let store = sqlite_store()
            .await
            .with_claim_guard(std::sync::Arc::new(ForeignOwnerGuard(foreign)));
        assert!(matches!(
            store
                .reserve_and_claim(
                    &source,
                    "fixture.guard",
                    1,
                    Uuid::new_v4(),
                    Duration::from_secs(30)
                )
                .await,
            Err(ConsumerPoisonReceiptError::IdentityConflict)
        ));
        assert!(store.find(&source).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn selected_claim_returns_retained_diagnostics_and_exact_publisher() {
        let store = sqlite_store().await;
        let port: &dyn ConsumerPoisonReceiptPort = &store;
        let source = identity(Uuid::new_v4(), 1, 42, vec![1]);
        let first = Uuid::new_v4();
        port.reserve_and_claim(&source, "fixture.first", 1, first, Duration::from_secs(30))
            .await
            .unwrap();
        store.release_claim(&source, first).await.unwrap();
        let second = Uuid::new_v4();
        let proof = port
            .reserve_and_claim(
                &source,
                "fixture.changed",
                9,
                second,
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        proof.validate(&source, second).unwrap();
        assert_eq!(proof.claim, ConsumerPoisonPublishClaim::Claimed);
        assert_eq!(proof.receipt.stable_error_code, "fixture.first");
        assert_eq!(proof.receipt.first_delivery_attempt_count, 1);
        assert!(proof.validate(&source, first).is_err());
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
                .unwrap()
                .claim,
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
                .unwrap()
                .claim,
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
                .unwrap()
                .claim,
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
                .unwrap()
                .claim,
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
                .unwrap()
                .claim,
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
                .unwrap()
                .claim,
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
                .unwrap()
                .claim,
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
                    .unwrap()
                    .claim,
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

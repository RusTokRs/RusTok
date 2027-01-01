use std::time::Duration;

use rustok_events::ContractEventEnvelope;
use rustok_iggy_connector_ports::{
    ConsumerPoisonClaimGuard, ConsumerPoisonIdentity, ConsumerPoisonReceiptError,
    NeutralGroupReceiptBinding, NeutralSourceCoordinate, SharedConsumerPoisonSourceFencePort,
    SharedNeutralGroupReceiptPort,
};
use rustok_outbox_storage::OutboxConsumer;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryResult, Statement,
    TransactionTrait, Value as SqlValue,
};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

const MAX_IDENTITY_BYTES: usize = 191;
const MAX_LEASE_SECONDS: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocialGraphIndexDlqReceiptState {
    Reserved,
    Publishing,
    Published,
    Acknowledged,
}

impl SocialGraphIndexDlqReceiptState {
    fn parse(value: &str) -> Result<Self, SocialGraphIndexDlqReceiptError> {
        match value {
            "reserved" => Ok(Self::Reserved),
            "publishing" => Ok(Self::Publishing),
            "published" => Ok(Self::Published),
            "acknowledged" => Ok(Self::Acknowledged),
            other => Err(SocialGraphIndexDlqReceiptError::InvalidStoredState(
                other.to_owned(),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialGraphIndexDlqIdentity {
    pub tenant_id: Uuid,
    pub event_id: Uuid,
    pub consumer_group: String,
    pub source_stream: String,
    pub source_topic: String,
    pub source_partition: u32,
    pub source_offset: u64,
    pub payload: Vec<u8>,
}

impl SocialGraphIndexDlqIdentity {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tenant_id: Uuid,
        event_id: Uuid,
        consumer_group: impl Into<String>,
        source_stream: impl Into<String>,
        source_topic: impl Into<String>,
        source_partition: u32,
        source_offset: u64,
        payload: Vec<u8>,
    ) -> Result<Self, SocialGraphIndexDlqReceiptError> {
        let consumer_group = consumer_group.into();
        let source_stream = source_stream.into();
        let source_topic = source_topic.into();
        validate_identity_part("consumer_group", &consumer_group)?;
        validate_identity_part("source_stream", &source_stream)?;
        validate_identity_part("source_topic", &source_topic)?;
        if tenant_id.is_nil() {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "tenant_id",
                reason: "must not be nil",
            });
        }
        if event_id.is_nil() {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "event_id",
                reason: "must not be nil",
            });
        }
        if source_partition == 0 {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "source_partition",
                reason: "must be positive",
            });
        }
        if payload.is_empty() {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "payload",
                reason: "must not be empty",
            });
        }
        source_offset_i64(source_offset)?;

        Ok(Self {
            tenant_id,
            event_id,
            consumer_group,
            source_stream,
            source_topic,
            source_partition,
            source_offset,
            payload,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocialGraphIndexDlqReceipt {
    pub state: SocialGraphIndexDlqReceiptState,
    pub stable_error_code: String,
    pub projection_attempt_count: u32,
}

/// Receipt recovered from physical coordinates when the envelope cannot decode.
pub(crate) struct PhysicalOwnerDlqReceipt {
    pub identity: SocialGraphIndexDlqIdentity,
    pub receipt: SocialGraphIndexDlqReceipt,
    pub publishing_expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocialGraphIndexDlqPublishClaim {
    Claimed,
    Busy,
    /// The prior send may have reached the broker; lease expiry is not replay permission.
    ReconciliationRequired,
    AlreadyPublished,
    AlreadyAcknowledged,
}

#[derive(Debug, Error)]
pub enum SocialGraphIndexDlqReceiptError {
    #[error("invalid Social Graph Index DLQ identity field {field}: {reason}")]
    InvalidIdentity {
        field: &'static str,
        reason: &'static str,
    },
    #[error("Social Graph Index DLQ identity was reused for different source bytes or metadata")]
    IdentityConflict,
    #[error("Social Graph Index physical receipt history has no verified route binding")]
    UnboundPhysicalHistory,
    #[error("Social Graph Index physical receipt route differs from the durable binding")]
    RouteConflict,
    #[error(
        "Social Graph Index legacy route adoption is not applicable or conflicts with recorded evidence"
    )]
    RouteAdoptionConflict,
    #[error(
        "Social Graph Index physical route admission is closed or belongs to an older generation"
    )]
    RouteAdmissionClosed,
    #[error(
        "Social Graph Index physical route admission change conflicts with the current generation or state"
    )]
    RouteAdmissionConflict,
    #[error("Social Graph Index owner poison history contains unacknowledged receipts")]
    OwnerDrainIncomplete,
    #[error("Social Graph Index neutral poison history contains unacknowledged receipts")]
    NeutralDrainIncomplete,
    #[error("Social Graph Index Outbox drain verification failed")]
    OutboxDrainIncomplete,
    #[error("Social Graph Index coordinated drain observation failed")]
    CoordinatedDrainIncomplete,
    #[error(
        "Social Graph Index physical receipt coordinates exceed or contradict the observed broker boundary"
    )]
    DrainBoundaryConflict,
    #[error("Social Graph Index drain evidence already exists with different contents")]
    DrainEvidenceConflict,
    #[error("Social Graph Index successor selection conflicts with existing history or selection")]
    SuccessorSelectionConflict,
    #[error("Social Graph Index successor namespace has not been activated")]
    SuccessorNotActivated,
    #[error(
        "Social Graph Index successor target is not pristine or conflicts with recorded admission"
    )]
    TargetAdmissionConflict,
    #[error("Social Graph Index physical namespace is permanently retired")]
    NamespaceRetired,
    #[error("Social Graph Index successor must remain closed until source release")]
    SuccessorReleaseRequired,
    #[error("stored Social Graph Index DLQ receipt state is invalid: {0}")]
    InvalidStoredState(String),
    #[error("Social Graph Index DLQ publish claim was lost")]
    ClaimLost,
    #[error("Social Graph Index DLQ receipt storage failed")]
    Storage(String),
}

impl SocialGraphIndexDlqReceiptError {
    pub const fn stable_code(&self) -> &'static str {
        match self {
            Self::InvalidIdentity { .. } => "social_graph.index.dlq_receipt_invalid",
            Self::IdentityConflict => "social_graph.index.dlq_receipt_identity_conflict",
            Self::UnboundPhysicalHistory => "social_graph.index.unbound_physical_history",
            Self::RouteConflict => "social_graph.index.physical_route_conflict",
            Self::RouteAdoptionConflict => "social_graph.index.physical_route_adoption_conflict",
            Self::RouteAdmissionClosed => "social_graph.index.physical_route_admission_closed",
            Self::RouteAdmissionConflict => "social_graph.index.physical_route_admission_conflict",
            Self::OwnerDrainIncomplete => "social_graph.index.owner_drain_incomplete",
            Self::NeutralDrainIncomplete => "social_graph.index.neutral_drain_incomplete",
            Self::OutboxDrainIncomplete => "social_graph.index.outbox_drain_incomplete",
            Self::CoordinatedDrainIncomplete => "social_graph.index.coordinated_drain_incomplete",
            Self::DrainEvidenceConflict => "social_graph.index.drain_evidence_conflict",
            Self::DrainBoundaryConflict => "social_graph.index.drain_boundary_conflict",
            Self::SuccessorSelectionConflict => "social_graph.index.successor_selection_conflict",
            Self::SuccessorNotActivated => "social_graph.index.successor_not_activated",
            Self::TargetAdmissionConflict => "social_graph.index.target_admission_conflict",
            Self::NamespaceRetired => "social_graph.index.namespace_retired",
            Self::SuccessorReleaseRequired => "social_graph.index.successor_release_required",
            Self::InvalidStoredState(_) => "social_graph.index.dlq_receipt_state_invalid",
            Self::ClaimLost => "social_graph.index.dlq_receipt_claim_lost",
            Self::Storage(_) => "social_graph.index.dlq_receipt_storage_failed",
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(self, Self::ClaimLost | Self::Storage(_))
    }
}

/// Current durable intake admission for the bound physical namespace.
/// Zero (no history) and even generations are open; odd generations are paused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalRouteAdmission {
    pub route_fingerprint: String,
    pub generation: i64,
}

impl PhysicalRouteAdmission {
    pub fn is_open(&self) -> bool {
        self.generation % 2 == 0
    }
}

// Reserved names are never admitted by ordinary bind/adopt. A future
// transition operation must establish the active successor explicitly.
const SUCCESSOR_GROUP_PREFIX: &str = "rustok-social-graph-index-g-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalSuccessorSelection {
    pub predecessor_group: String,
    pub predecessor_generation: i64,
    pub successor_group: String,
    pub target_route: String,
    pub operator_id: String,
}

type GroupReceipts = NeutralGroupReceiptBinding<DatabaseTransaction>;

pub struct SelectedPhysicalSuccessorSettlement {
    selection: PhysicalSuccessorSelection,
    neutral: GroupReceipts,
}

impl std::ops::Deref for SelectedPhysicalSuccessorSettlement {
    type Target = PhysicalSuccessorSelection;
    fn deref(&self) -> &Self::Target {
        &self.selection
    }
}

impl PhysicalSuccessorSelection {
    pub fn settlement(
        &self,
        selected: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> SelectedPhysicalSuccessorSettlement {
        SelectedPhysicalSuccessorSettlement {
            selection: self.clone(),
            neutral: GroupReceipts::new(selected),
        }
    }
}

/// Historical enrollment retains the existing canonical namespace; it
/// does not require or allocate a successor. The existing paused drain
/// observation must already identify the exact physical broker boundary.
pub struct SocialGraphHistoricalSubscriptionSettlement {
    neutral: GroupReceipts,
}
impl SocialGraphHistoricalSubscriptionSettlement {
    pub fn new(selected: SharedNeutralGroupReceiptPort<DatabaseTransaction>) -> Self {
        Self {
            neutral: GroupReceipts::new(selected),
        }
    }
}

#[async_trait::async_trait]
impl rustok_events_embedded::OfflineSubscriptionSettlement
    for SocialGraphHistoricalSubscriptionSettlement
{
    fn subscription_topic(&self) -> &str {
        crate::index_consumer::SOCIAL_GRAPH_INDEX_TOPIC
    }

    fn group(&self) -> &str {
        crate::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP
    }

    async fn verify_adoption_on(
        &self,
        txn: &DatabaseTransaction,
        boundary: &rustok_events_embedded::OfflineContractBoundary,
    ) -> rustok_core::Result<()> {
        let result: Result<(), SocialGraphIndexDlqReceiptError> = async {
            use crate::index_consumer::{
                SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC,
            };
            let group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
            if boundary.group_name() != group || boundary.topic() != SOCIAL_GRAPH_INDEX_TOPIC {
                return Err(SocialGraphIndexDlqReceiptError::DrainBoundaryConflict);
            }
            let admission =
                SocialGraphIndexDlqReceiptStore::physical_route_admission_on(txn, group)
                    .await?
                    .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
            SocialGraphIndexDlqReceiptStore::verify_paused_receipt_drain_on(
                &self.neutral,
                txn,
                group,
                boundary.route_fingerprint(),
                admission.generation,
            )
            .await?;
            SocialGraphIndexDlqReceiptStore::verify_owner_receipts_within_boundary_on(
                txn,
                group,
                boundary.stream(),
                boundary.topic(),
                boundary.offsets(),
            )
            .await?;
            txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_drain_observations IN SHARE MODE NOWAIT",
            )
            .await
            .map_err(storage_error)?;
            let evidence = serde_json::to_value(boundary).map_err(storage_error)?;
            if txn
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT 1 FROM social_graph_index_source_drain_observations
                 WHERE consumer_group = $1 AND generation = $2 AND evidence->'broker' = $3::jsonb",
                    vec![
                        group.to_owned().into(),
                        admission.generation.into(),
                        evidence.into(),
                    ],
                ))
                .await
                .map_err(storage_error)?
                .is_none()
            {
                return Err(SocialGraphIndexDlqReceiptError::DrainEvidenceConflict);
            }
            Ok(())
        }
        .await;
        result.map_err(|error| rustok_core::Error::Validation(error.stable_code().into()))
    }
}

/// Owner-specific preflight adapter using the durable Social Graph successor
/// reservation. Its public fields are not authority: every field and both
/// observed boundaries are checked against SQL under the caller's locks.
#[async_trait::async_trait]
impl rustok_events_embedded::OfflineOwnerRouteSettlement for SelectedPhysicalSuccessorSettlement {
    fn topic(&self) -> &str {
        crate::index_consumer::SOCIAL_GRAPH_INDEX_TOPIC
    }

    fn predecessor_group(&self) -> &str {
        &self.predecessor_group
    }

    fn successor_group(&self) -> &str {
        &self.successor_group
    }

    async fn verify_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_embedded::OfflineContractBoundary,
        successor: &rustok_events_embedded::OfflineContractBoundary,
    ) -> rustok_core::Result<()> {
        let result: Result<(), SocialGraphIndexDlqReceiptError> = async {
            let group = crate::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
            let topic = crate::index_consumer::SOCIAL_GRAPH_INDEX_TOPIC;
            if self.predecessor_group != group
                || predecessor.group_name() != group || predecessor.topic() != topic
                || successor.group_name() != self.successor_group || successor.topic() != topic
                || successor.route_fingerprint() != self.target_route
                || successor.route_fingerprint() == predecessor.route_fingerprint()
                || successor.offsets().is_empty()
                || successor.offsets().values().any(Option::is_some)
            {
                return Err(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict);
            }
            SocialGraphIndexDlqReceiptStore::verify_paused_receipt_drain_on(
                &self.neutral, txn, group, predecessor.route_fingerprint(), self.predecessor_generation,
            ).await?;
            SocialGraphIndexDlqReceiptStore::verify_owner_receipts_within_boundary_on(
                txn, group, predecessor.stream(), predecessor.topic(), predecessor.offsets(),
            ).await?;
            txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_drain_observations, social_graph_index_source_successors, social_graph_index_source_target_admissions IN SHARE MODE NOWAIT",
            ).await.map_err(storage_error)?;
            let old = serde_json::to_value(predecessor).map_err(storage_error)?;
            let new = serde_json::to_value(successor).map_err(storage_error)?;
            let row = txn.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT s.predecessor_group, s.predecessor_generation, s.successor_group, s.target_route, s.operator_id
                 FROM social_graph_index_source_successors s
                 JOIN social_graph_index_source_target_admissions a ON a.successor_group = s.successor_group
                 JOIN social_graph_index_source_drain_observations d ON d.consumer_group = s.predecessor_group AND d.generation = s.predecessor_generation
                 WHERE s.predecessor_group = $1 AND s.predecessor_generation = $2
                   AND d.evidence->'broker' = $3::jsonb AND a.boundary = $4::jsonb",
                vec![group.to_owned().into(), self.predecessor_generation.into(), old.into(), new.into()],
            )).await.map_err(storage_error)?
                .ok_or(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict)?;
            if &SocialGraphIndexDlqReceiptStore::decode_successor(&row)? != &self.selection
                || SocialGraphIndexDlqReceiptStore::physical_route_admission_on(txn, &self.successor_group).await?.is_some()
                || SocialGraphIndexDlqReceiptStore::has_physical_history_on(&self.neutral, txn, &self.successor_group).await?
            {
                return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
            }
            Ok(())
        }.await;
        result.map_err(|error| rustok_core::Error::Validation(error.stable_code().into()))
    }

    async fn verify_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_embedded::OfflineContractBoundary,
        successor: &rustok_events_embedded::OfflineContractBoundary,
        source: &serde_json::Value,
        operator: Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_committed_owner_on(txn, predecessor, successor, source, operator, None)
            .await
    }

    async fn verify_released_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_embedded::OfflineContractBoundary,
        released: &rustok_events_embedded::OfflineContractBoundary,
        current: &rustok_events_embedded::OfflineContractBoundary,
        source: &serde_json::Value,
        operator: Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_committed_owner_on(txn, predecessor, released, source, operator, Some(current))
            .await
    }

    async fn release_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_embedded::OfflineContractBoundary,
        successor: &rustok_events_embedded::OfflineContractBoundary,
        source: &serde_json::Value,
        transition_operator: Uuid,
        release_operator: Uuid,
    ) -> rustok_core::Result<()> {
        self.verify_closed_on(txn, predecessor, successor, source, transition_operator)
            .await?;
        txn.execute_unprepared(
            "LOCK TABLE social_graph_index_source_admission_changes IN SHARE ROW EXCLUSIVE MODE NOWAIT",
        ).await.map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        let result = txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_admission_changes (consumer_group, generation, operator_id)
             VALUES ($1, 2, $2)",
            vec![self.successor_group.clone().into(), release_operator.to_string().into()],
        )).await.map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        if result.rows_affected() != 1 {
            return Err(rustok_core::Error::Validation(
                "Social Graph successor release failed".into(),
            ));
        }
        Ok(())
    }

    async fn commit_closed_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_embedded::OfflineContractBoundary,
        successor: &rustok_events_embedded::OfflineContractBoundary,
        source: &serde_json::Value,
        operator: Uuid,
    ) -> rustok_core::Result<()> {
        // Reuse the same owner verification and the private namespace
        // transition writer, without a second connection or nested commit.
        self.verify_on(txn, predecessor, successor).await?;
        let result: Result<(), SocialGraphIndexDlqReceiptError> = async {
            let operator = operator.to_string();
            validate_identity_part("operator", &operator)?;
            txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_transitions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            ).await.map_err(storage_error)?;
            let old = serde_json::to_value(predecessor).map_err(storage_error)?;
            let new = serde_json::to_value(successor).map_err(storage_error)?;
            SocialGraphIndexDlqReceiptStore::require_drain_observation_on(
                txn, &self.predecessor_group, self.predecessor_generation,
                serde_json::json!({"broker": old, "source": source}),
            ).await?;
            SocialGraphIndexDlqReceiptStore::commit_closed_transition_on(
                &self.neutral, txn, &self.predecessor_group, self.predecessor_generation,
                &self.selection, new, &operator,
            ).await
        }.await;
        result.map_err(|error| rustok_core::Error::Validation(error.stable_code().into()))
    }
}

impl SelectedPhysicalSuccessorSettlement {
    async fn verify_committed_owner_on(
        &self,
        txn: &DatabaseTransaction,
        predecessor: &rustok_events_embedded::OfflineContractBoundary,
        successor: &rustok_events_embedded::OfflineContractBoundary,
        source: &serde_json::Value,
        operator: Uuid,
        current: Option<&rustok_events_embedded::OfflineContractBoundary>,
    ) -> rustok_core::Result<()> {
        let result: Result<(), SocialGraphIndexDlqReceiptError> = async {
            if self.predecessor_group != crate::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP
                || predecessor.group_name() != self.predecessor_group
                || successor.group_name() != self.successor_group
                || predecessor.topic() != crate::index_consumer::SOCIAL_GRAPH_INDEX_TOPIC
                || successor.topic() != predecessor.topic()
                || successor.route_fingerprint() != self.target_route
                || successor.route_fingerprint() == predecessor.route_fingerprint()
                || successor.offsets().is_empty() || successor.offsets().values().any(Option::is_some)
            {
                return Err(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict);
            }
            txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_routes, social_graph_index_dlq_receipts, social_graph_index_source_completions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            ).await.map_err(storage_error)?;
            txn.execute_unprepared(
                "LOCK TABLE social_graph_index_source_admission_changes, social_graph_index_source_transitions, social_graph_index_source_successors, social_graph_index_source_target_admissions, social_graph_index_source_drain_observations IN SHARE MODE NOWAIT",
            ).await.map_err(storage_error)?;
            self.neutral.lock_on(txn).await.map_err(storage_error)?;
            let old = SocialGraphIndexDlqReceiptStore::physical_route_admission_on(txn, &self.predecessor_group).await?
                .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
            let new = SocialGraphIndexDlqReceiptStore::physical_route_admission_on(txn, &self.successor_group).await?
                .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
            if old.generation != self.predecessor_generation || old.is_open()
                || old.route_fingerprint != predecessor.route_fingerprint()
                || new.route_fingerprint != self.target_route
                || !SocialGraphIndexDlqReceiptStore::namespace_retired_on(txn, &self.predecessor_group).await?
                || SocialGraphIndexDlqReceiptStore::namespace_retired_on(txn, &self.successor_group).await?
            {
                return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict);
            }
            match current {
                None if new.generation == 1 && !new.is_open()
                    && !SocialGraphIndexDlqReceiptStore::has_physical_history_on(&self.neutral, txn, &self.successor_group).await? => {}
                Some(current) if new.generation == 2 && new.is_open()
                    && successor.same_incarnation(current) => {
                    SocialGraphIndexDlqReceiptStore::check_released_successor_on(
                        txn, &self.successor_group, &self.target_route, 2,
                    ).await?;
                    SocialGraphIndexDlqReceiptStore::verify_owner_receipts_within_boundary_on(
                        txn, &self.successor_group, current.stream(), current.topic(), current.offsets(),
                    ).await?;
                }
                _ => return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict),
            }
            let row = txn.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT s.predecessor_group, s.predecessor_generation, s.successor_group, s.target_route, s.operator_id
                 FROM social_graph_index_source_successors s
                 JOIN social_graph_index_source_transitions t ON t.predecessor_group = s.predecessor_group
                   AND t.predecessor_generation = s.predecessor_generation AND t.successor_group = s.successor_group
                 JOIN social_graph_index_source_target_admissions a ON a.successor_group = s.successor_group
                 JOIN social_graph_index_source_admission_changes c ON c.consumer_group = s.successor_group AND c.generation = 1
                 WHERE s.predecessor_group = $1 AND s.predecessor_generation = $2
                   AND t.operator_id = $3 AND c.operator_id = $3 AND a.boundary = $4::jsonb",
                vec![self.predecessor_group.clone().into(), self.predecessor_generation.into(),
                    operator.to_string().into(), serde_json::to_value(successor).map_err(storage_error)?.into()],
            )).await.map_err(storage_error)?.ok_or(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict)?;
            if &SocialGraphIndexDlqReceiptStore::decode_successor(&row)? != &self.selection {
                return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
            }
            SocialGraphIndexDlqReceiptStore::require_drain_observation_on(
                txn, &self.predecessor_group, self.predecessor_generation,
                serde_json::json!({"broker": predecessor, "source": source}),
            ).await?;
            SocialGraphIndexDlqReceiptStore::verify_owner_receipts_within_boundary_on(
                txn, &self.predecessor_group, predecessor.stream(), predecessor.topic(), predecessor.offsets(),
            ).await?;
            if txn.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM social_graph_index_dlq_receipts WHERE consumer_group IN ($1, $2) AND state <> 'acknowledged' LIMIT 1",
                vec![self.predecessor_group.clone().into(), self.successor_group.clone().into()],
            )).await.map_err(storage_error)?.is_some() {
                return Err(SocialGraphIndexDlqReceiptError::OwnerDrainIncomplete);
            }
            Ok(())
        }.await;
        result.map_err(|error| rustok_core::Error::Validation(error.stable_code().into()))
    }
}

enum DrainOperation<'a> {
    Record(&'a str),
    Revalidate,
    SelectSuccessor {
        target_route: &'a str,
        operator: &'a str,
    },
    AdmitTarget {
        selection: PhysicalSuccessorSelection,
        boundary: serde_json::Value,
        operator: &'a str,
    },
    TransitionClosed {
        selection: PhysicalSuccessorSelection,
        boundary: serde_json::Value,
        operator: &'a str,
    },
}

#[derive(Clone)]
pub struct SocialGraphIndexDlqReceiptStore {
    db: DatabaseConnection,
    neutral: GroupReceipts,
    source_fence: Option<SharedConsumerPoisonSourceFencePort<DatabaseTransaction>>,
}

impl SocialGraphIndexDlqReceiptStore {
    pub fn new(
        db: DatabaseConnection,
        selected: SharedNeutralGroupReceiptPort<DatabaseTransaction>,
    ) -> Self {
        Self {
            db,
            neutral: GroupReceipts::new(selected),
            source_fence: None,
        }
    }

    /// Selected live authority. Offline observations alone cannot perform a
    /// positive projection or reserve a competing owner poison result.
    pub fn with_source_fence(
        mut self,
        source_fence: SharedConsumerPoisonSourceFencePort<DatabaseTransaction>,
    ) -> Self {
        self.source_fence = Some(source_fence);
        self
    }

    async fn fence_owner_choice_on(
        &self,
        transaction: &DatabaseTransaction,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let fence = self.source_fence.as_ref().ok_or_else(|| {
            SocialGraphIndexDlqReceiptError::Storage(
                "Selected connector source fence is unavailable".into(),
            )
        })?;
        let source = NeutralSourceCoordinate {
            consumer_group: identity.consumer_group.clone(),
            stream: identity.source_stream.clone(),
            topic: identity.source_topic.clone(),
            partition: identity.source_partition,
            offset: identity.source_offset,
        };
        source.validate().map_err(storage_error)?;
        fence
            .fence_owner_choice_on(transaction, &source)
            .await
            .and_then(|proof| proof.validate_for(&source))
            .map_err(|error| match error {
                ConsumerPoisonReceiptError::IdentityConflict => {
                    SocialGraphIndexDlqReceiptError::IdentityConflict
                }
                other => storage_error(other),
            })
    }

    /// Pin a fresh physical receipt namespace to the Events-observed route.
    /// Canonical workers must admit the same route before intake.
    /// Existing unbound history needs reconciliation, never automatic adoption.
    pub async fn bind_physical_route(
        &self,
        group: &str,
        route: &str,
    ) -> Result<i64, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        validate_fingerprint("route_fingerprint", route)?;
        if group.starts_with(SUCCESSOR_GROUP_PREFIX) {
            // Never create a successor binding on startup. A reserved or
            // closed namespace is not activated, even on an installation
            // without journal release tables. Only then check the global
            // release fence, which revalidates group, route and generation.
            if self.db.get_database_backend() != DbBackend::Postgres {
                return Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated);
            }
            let admission = Self::read_physical_route_admission_on(&self.db, group, true)
                .await?
                .ok_or(SocialGraphIndexDlqReceiptError::SuccessorNotActivated)?;
            if admission.route_fingerprint != route {
                return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
            }
            if !admission.is_open() || admission.generation != 2 {
                return Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated);
            }
            self.check_released_successor(group, route, 2).await?;
            return Ok(2);
        }
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        let transaction = self.db.begin().await.map_err(storage_error)?;
        let result = async {
            if backend == DbBackend::Postgres {
                transaction.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .await.map_err(storage_error)?;
            }
            // The unique group row serializes startup attempts across replicas.
            // The binding is not rewritten even when no receipts remain.
            let inserted = transaction.execute_raw(Statement::from_sql_and_values(
                backend,
                format!("INSERT INTO social_graph_index_source_routes (consumer_group, route_fingerprint) VALUES ({prefix}1, {prefix}2) ON CONFLICT (consumer_group) DO NOTHING"),
                vec![group.to_owned().into(), route.to_owned().into()],
            )).await.map_err(storage_error)?.rows_affected();
            if inserted == 1
                && Self::has_physical_history_on(&self.neutral, &transaction, group).await?
            {
                return Err(SocialGraphIndexDlqReceiptError::UnboundPhysicalHistory);
            }
            let admission = Self::physical_route_admission_on(&transaction, group).await?
                .ok_or_else(|| SocialGraphIndexDlqReceiptError::Storage("physical route binding missing".into()))?;
            if admission.route_fingerprint != route {
                return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
            }
            if !admission.is_open() {
                return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed);
            }
            if Self::namespace_retired_on(&transaction, group).await? {
                return Err(SocialGraphIndexDlqReceiptError::NamespaceRetired);
            }
            Ok(admission.generation)
        }.await;
        match result {
            Ok(generation) => {
                transaction.commit().await.map_err(storage_error)?;
                Ok(generation)
            }
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    async fn physical_route_admission_on<C: ConnectionTrait>(
        connection: &C,
        group: &str,
    ) -> Result<Option<PhysicalRouteAdmission>, SocialGraphIndexDlqReceiptError> {
        Self::read_physical_route_admission_on(connection, group, true).await
    }

    async fn read_physical_route_admission_on<C: ConnectionTrait>(
        connection: &C,
        group: &str,
        include_retired: bool,
    ) -> Result<Option<PhysicalRouteAdmission>, SocialGraphIndexDlqReceiptError> {
        let retirement_filter = if include_retired {
            ""
        } else {
            " AND NOT EXISTS (SELECT 1 FROM social_graph_index_source_transitions t WHERE t.predecessor_group = r.consumer_group)"
        };
        let backend = connection.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        let row = connection.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT r.route_fingerprint, COALESCE((SELECT MAX(c.generation) FROM social_graph_index_source_admission_changes c WHERE c.consumer_group = r.consumer_group), 0) AS generation FROM social_graph_index_source_routes r WHERE r.consumer_group = {prefix}1{retirement_filter}"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        row.map(|row| {
            Ok(PhysicalRouteAdmission {
                route_fingerprint: row
                    .try_get("", "route_fingerprint")
                    .map_err(storage_error)?,
                generation: row.try_get("", "generation").map_err(storage_error)?,
            })
        })
        .transpose()
    }

    pub async fn physical_route_admission(
        &self,
        group: &str,
    ) -> Result<Option<PhysicalRouteAdmission>, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        Self::physical_route_admission_on(&self.db, group).await
    }

    async fn namespace_retired_on<C: ConnectionTrait>(
        connection: &C,
        group: &str,
    ) -> Result<bool, SocialGraphIndexDlqReceiptError> {
        let backend = connection.get_database_backend();
        let prefix = placeholder_prefix(backend);
        Ok(connection.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT 1 FROM social_graph_index_source_transitions WHERE predecessor_group = {prefix}1"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?.is_some())
    }

    /// The selected namespace may still be closed. This query is an
    /// inspection authority, not permission to open a broker cursor.
    /// Current protocol supports the initial transition only. The record
    /// does not certify publisher readiness or a replay floor.
    pub async fn selected_physical_group(&self) -> Result<String, SocialGraphIndexDlqReceiptError> {
        use crate::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
        let backend = self.db.get_database_backend();
        let prefix = placeholder_prefix(backend);
        let row = self.db.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT successor_group FROM social_graph_index_source_transitions WHERE predecessor_group = {prefix}1"),
            vec![SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned().into()],
        )).await.map_err(storage_error)?;
        row.map(|row| row.try_get("", "successor_group").map_err(storage_error))
            .transpose()
            .map(|group| group.unwrap_or_else(|| SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned()))
    }

    /// Resolve the committed physical namespace once and admit that exact
    /// group. Do not fall back to the predecessor on any admission failure.
    /// The successor remains deliberately refused until global release.
    pub async fn bind_selected_physical_route(
        &self,
        route: &str,
    ) -> Result<(String, i64), SocialGraphIndexDlqReceiptError> {
        let group = self.selected_physical_group().await?;
        let generation = self.bind_physical_route(&group, route).await?;
        self.check_physical_route_admission(&group, route, generation)
            .await?;
        Ok((group, generation))
    }

    /// Recheck immediately before admitting a delivery. A pause followed by
    /// resume does not reauthorize a worker from an earlier generation.
    pub async fn check_physical_route_admission(
        &self,
        group: &str,
        route: &str,
        generation: i64,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        if group.starts_with(SUCCESSOR_GROUP_PREFIX) {
            return self
                .check_released_successor(group, route, generation)
                .await;
        }
        // Observe retirement and admission generation in one statement.
        // Keep the hot delivery path at one SQL read per check.
        let admission = Self::read_physical_route_admission_on(&self.db, group, false)
            .await?
            .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed)?;
        if admission.route_fingerprint != route {
            return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
        }
        if !admission.is_open() || admission.generation != generation {
            return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionClosed);
        }
        Ok(())
    }

    async fn check_released_successor(
        &self,
        group: &str,
        route: &str,
        generation: i64,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        Self::check_released_successor_on(&self.db, group, route, generation).await
    }

    async fn check_released_successor_on(
        db: &impl ConnectionTrait,
        group: &str,
        route: &str,
        generation: i64,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        if db.get_database_backend() != DbBackend::Postgres || generation != 2 {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorReleaseRequired);
        }
        let row = db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM social_graph_index_source_routes s
             JOIN social_graph_index_source_transitions t ON t.successor_group = s.consumer_group
             JOIN iggy_journal_closed_rebind r ON r.target_route = s.route_fingerprint
             JOIN iggy_journal_successor_releases u USING (observation_id)
             JOIN iggy_journal_rebind_observations o USING (observation_id)
             JOIN iggy_journal_checkpoint c ON c.singleton = r.singleton
             WHERE t.predecessor_group = $1 AND s.consumer_group = $2 AND s.route_fingerprint = $3
               AND c.generation = 2 AND c.broker_route = r.target_route
               AND c.admitted_lsn >= r.replay_floor
               AND (SELECT MAX(a.generation) FROM social_graph_index_source_admission_changes a WHERE a.consumer_group = s.consumer_group) = 2
               AND EXISTS (SELECT 1 FROM social_graph_index_source_admission_changes a
                   WHERE a.consumer_group = s.consumer_group AND a.generation = 2 AND a.operator_id = u.operator_id::text)
               AND o.evidence->'owner_pairs' @> jsonb_build_array(jsonb_build_object(
                   'topic', $4::text, 'predecessor_group', $1::text, 'successor_group', $2::text))
               AND NOT EXISTS (SELECT 1 FROM social_graph_index_source_transitions retired WHERE retired.predecessor_group = s.consumer_group)
               AND NOT EXISTS (SELECT 1 FROM iggy_journal_retirement)",
            vec![crate::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned().into(), group.to_owned().into(),
                route.to_owned().into(), crate::index_consumer::SOCIAL_GRAPH_INDEX_TOPIC.to_owned().into()],
        )).await.map_err(storage_error)?;
        if row.is_none() {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorReleaseRequired);
        }
        Ok(())
    }

    /// Append a CAS-guarded pause or same-route resume. This closes new
    /// admissions, not in-flight delivery settlement or broker membership.
    /// The operator must arrange actual quiescence before any route cutover.
    pub async fn change_physical_route_admission(
        &self,
        group: &str,
        route: &str,
        expected_generation: i64,
        open: bool,
        operator: &str,
    ) -> Result<i64, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        validate_identity_part("operator", operator)?;
        validate_fingerprint("route_fingerprint", route)?;
        let generation = expected_generation
            .checked_add(1)
            .filter(|next| expected_generation >= 0 && (*next % 2 == 0) == open)
            .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
        let backend = self.db.get_database_backend();
        if backend != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "physical route admission changes require PostgreSQL".into(),
            ));
        }
        let transaction = self.db.begin().await.map_err(storage_error)?;
        let result = async {
            transaction.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await.map_err(storage_error)?;
            // Acquire the write-compatible table lock before reading the
            // retirement marker. Offline transition holds SHARE ROW
            // EXCLUSIVE on this table until commit, so a concurrent resume
            // cannot read stale retirement state then append an open epoch.
            transaction.execute_unprepared(
                "LOCK TABLE social_graph_index_source_routes IN ROW EXCLUSIVE MODE",
            ).await.map_err(storage_error)?;
            if Self::namespace_retired_on(&transaction, group).await? {
                return Err(SocialGraphIndexDlqReceiptError::NamespaceRetired);
            }
            if group.starts_with(SUCCESSOR_GROUP_PREFIX) {
                return Err(SocialGraphIndexDlqReceiptError::SuccessorReleaseRequired);
            }
            // Serialize changes on the immutable binding row, then observe
            // the committed append-only generation in a new statement.
            transaction.query_one_raw(Statement::from_sql_and_values(
                backend,
                "SELECT consumer_group FROM social_graph_index_source_routes WHERE consumer_group = $1 FOR UPDATE",
                vec![group.to_owned().into()],
            )).await.map_err(storage_error)?
                .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
            let admission = Self::physical_route_admission_on(&transaction, group).await?
                .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
            if admission.route_fingerprint != route {
                return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
            }
            if admission.generation != expected_generation {
                return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict);
            }
            transaction.execute_raw(Statement::from_sql_and_values(
                backend,
                "INSERT INTO social_graph_index_source_admission_changes (consumer_group, generation, operator_id) VALUES ($1, $2, $3)",
                vec![group.to_owned().into(), generation.into(), operator.to_owned().into()],
            )).await.map_err(storage_error)?;
            Ok(())
        }.await;
        match result {
            Ok(()) => {
                transaction.commit().await.map_err(storage_error)?;
                Ok(generation)
            }
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    /// SQL component of offline old-route drain. A successful result says
    /// only that the exact generation is paused and the requested SQL
    /// obligations are settled at this transaction boundary.
    ///
    /// The caller must stop all old workers and publishers, prevent broker
    /// administration, verify the strict broker drain separately, and keep
    /// those constraints in place. No broker I/O or network callbacks here.
    pub async fn verify_paused_receipt_drain_on(
        neutral: &GroupReceipts,
        transaction: &DatabaseTransaction,
        group: &str,
        route: &str,
        generation: i64,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        validate_fingerprint("route_fingerprint", route)?;
        if generation <= 0 || generation % 2 == 0 {
            return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict);
        }
        let backend = transaction.get_database_backend();
        if backend != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "offline receipt drain requires PostgreSQL".into(),
            ));
        }
        // A caller using a previously established repeatable-read snapshot
        // could otherwise miss a receipt committed before these locks.
        let isolation = transaction
            .query_one_raw(Statement::from_string(
                backend,
                "SELECT current_setting('transaction_isolation') AS isolation".to_owned(),
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                SocialGraphIndexDlqReceiptError::Storage(
                    "transaction isolation is unavailable".into(),
                )
            })?;
        let isolation: String = isolation.try_get("", "isolation").map_err(storage_error)?;
        if isolation != "read committed" {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "offline receipt drain requires READ COMMITTED".into(),
            ));
        }
        // Non-waiting write exclusion avoids deadlock with an in-flight
        // owner/neutral transaction. Match offline adoption lock order.
        transaction.execute_unprepared(
            "LOCK TABLE social_graph_index_source_routes, social_graph_index_dlq_receipts, social_graph_index_source_completions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
        ).await.map_err(storage_error)?;
        transaction
            .execute_unprepared(
                "LOCK TABLE social_graph_index_source_admission_changes IN SHARE MODE NOWAIT",
            )
            .await
            .map_err(storage_error)?;
        neutral.lock_on(transaction).await.map_err(storage_error)?;
        if Self::namespace_retired_on(transaction, group).await? {
            return Err(SocialGraphIndexDlqReceiptError::NamespaceRetired);
        }
        let admission = Self::physical_route_admission_on(transaction, group)
            .await?
            .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
        if admission.route_fingerprint != route {
            return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
        }
        if admission.is_open() || admission.generation != generation {
            return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict);
        }
        if transaction.query_one_raw(Statement::from_sql_and_values(
            backend,
            "SELECT 1 FROM social_graph_index_dlq_receipts WHERE consumer_group = $1 AND state <> 'acknowledged' LIMIT 1",
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?.is_some() {
            return Err(SocialGraphIndexDlqReceiptError::OwnerDrainIncomplete);
        }
        if neutral
            .has_pending_on(transaction, group)
            .await
            .map_err(storage_error)?
        {
            return Err(SocialGraphIndexDlqReceiptError::NeutralDrainIncomplete);
        }
        Ok(())
    }

    /// Read-only SQL preflight for operators. For Outbox-backed routes, also
    /// run the canonical, deployment-wide Outbox drain in the same transaction.
    /// That conservative check must not be replaced with consumer retirement
    /// or a custom query that would overlook outstanding obligations.
    pub async fn verify_paused_receipt_drain(
        &self,
        group: &str,
        route: &str,
        generation: i64,
        include_outbox: bool,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let transaction = self.db.begin().await.map_err(storage_error)?;
        let result = async {
            if transaction.get_database_backend() == DbBackend::Postgres {
                transaction.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .await.map_err(storage_error)?;
            }
            Self::verify_paused_receipt_drain_on(&self.neutral, &transaction, group, route, generation).await?;
            if include_outbox {
                rustok_outbox_storage::drain::verify_standalone_drain_in_tx(&transaction)
                    .await.map_err(|error| {
                        tracing::warn!(%error, "Outbox drain preflight refused Social Graph route drain");
                        SocialGraphIndexDlqReceiptError::OutboxDrainIncomplete
                    })?;
            }
            Ok(())
        }.await;
        match result {
            Ok(()) => transaction.commit().await.map_err(storage_error),
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    /// Record a coordinated observation of the canonical Social Graph group.
    /// The caller must maintain an offline window: all old workers, publishers,
    /// offset resets, topology changes and restores excluded. Broker I/O
    /// precedes SQL locks; this is historical evidence, not an atomic broker
    /// lease, transition authority or replay floor.
    pub async fn record_coordinated_drain_observation(
        &self,
        runtime: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
        operator: &str,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        validate_identity_part("operator", operator)?;
        self.observe_coordinated_drain(runtime, route, generation, DrainOperation::Record(operator))
            .await
            .map(|_| ())
    }

    /// Repeat every broker and SQL check and require exact saved evidence.
    /// No insert or overwrite is allowed on the revalidation path.
    pub async fn revalidate_coordinated_drain_observation(
        &self,
        runtime: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        self.observe_coordinated_drain(runtime, route, generation, DrainOperation::Revalidate)
            .await
            .map(|_| ())
    }

    /// Reserve a fresh physical namespace for a desired future route. This
    /// revalidates the old evidence under the same SQL locks as selection.
    /// The target fingerprint is intent, not observed target readiness.
    /// No route binding, broker group, offsets or active namespace is changed.
    pub async fn select_physical_successor(
        &self,
        runtime: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
        target_route: &str,
        operator: &str,
    ) -> Result<PhysicalSuccessorSelection, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("operator", operator)?;
        validate_fingerprint("target_route", target_route)?;
        if route == target_route {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        self.observe_coordinated_drain(
            runtime,
            route,
            generation,
            DrainOperation::SelectSuccessor {
                target_route,
                operator,
            },
        )
        .await?
        .ok_or(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict)
    }

    /// Observe the reserved target independently, then revalidate the old
    /// route and persist the exact target boundary under the old SQL locks.
    /// Both routes must remain quiescent; this is not an activation operation.
    pub async fn admit_successor_target(
        &self,
        predecessor: &rustok_events_embedded::OfflineContractDrainObserver,
        target: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
        operator: &str,
    ) -> Result<PhysicalSuccessorSelection, SocialGraphIndexDlqReceiptError> {
        self.observe_successor_target(predecessor, target, route, generation, operator, false)
            .await
    }

    /// Irreversible SQL-only handover to a closed successor. Do not invoke
    /// until the deployment is prepared to remain offline: source release
    /// and runtime successor admission are deliberately not implemented yet.
    /// No broker writes or publisher route changes occur here.
    pub async fn commit_closed_namespace_transition(
        &self,
        predecessor: &rustok_events_embedded::OfflineContractDrainObserver,
        target: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
        operator: &str,
    ) -> Result<PhysicalSuccessorSelection, SocialGraphIndexDlqReceiptError> {
        self.observe_successor_target(predecessor, target, route, generation, operator, true)
            .await
    }

    async fn observe_successor_target(
        &self,
        predecessor: &rustok_events_embedded::OfflineContractDrainObserver,
        target: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
        operator: &str,
        transition: bool,
    ) -> Result<PhysicalSuccessorSelection, SocialGraphIndexDlqReceiptError> {
        use crate::index_consumer::{SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC};
        validate_identity_part("operator", operator)?;
        validate_fingerprint("route_fingerprint", route)?;
        let group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
        let admission = self
            .physical_route_admission(group)
            .await?
            .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
        if admission.route_fingerprint != route
            || admission.is_open()
            || admission.generation != generation
        {
            return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict);
        }
        let selection = self
            .current_successor_selection(group)
            .await?
            .ok_or(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict)?;
        if selection.predecessor_generation != generation || selection.target_route == route {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        let boundary = target
            .verify_pristine_contract_group(&selection.successor_group, SOCIAL_GRAPH_INDEX_TOPIC)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "Successor pristine target observation failed");
                SocialGraphIndexDlqReceiptError::TargetAdmissionConflict
            })?;
        if boundary.route_fingerprint() != selection.target_route
            || boundary.group_name() != selection.successor_group
            || boundary.topic() != SOCIAL_GRAPH_INDEX_TOPIC
        {
            return Err(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict);
        }
        let boundary = serde_json::to_value(&boundary).map_err(storage_error)?;
        let operation = if transition {
            DrainOperation::TransitionClosed {
                selection,
                boundary,
                operator,
            }
        } else {
            DrainOperation::AdmitTarget {
                selection,
                boundary,
                operator,
            }
        };
        self.observe_coordinated_drain(predecessor, route, generation, operation)
            .await?
            .ok_or(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict)
    }

    async fn observe_coordinated_drain(
        &self,
        runtime: &rustok_events_embedded::OfflineContractDrainObserver,
        route: &str,
        generation: i64,
        operation: DrainOperation<'_>,
    ) -> Result<Option<PhysicalSuccessorSelection>, SocialGraphIndexDlqReceiptError> {
        use crate::index_consumer::{SOCIAL_GRAPH_INDEX_CONSUMER_GROUP, SOCIAL_GRAPH_INDEX_TOPIC};
        let group = SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
        validate_fingerprint("route_fingerprint", route)?;
        let admission = self
            .physical_route_admission(group)
            .await?
            .ok_or(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict)?;
        if admission.route_fingerprint != route {
            return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
        }
        if generation <= 0 || admission.is_open() || admission.generation != generation {
            return Err(SocialGraphIndexDlqReceiptError::RouteAdmissionConflict);
        }
        let boundary = runtime
            .verify_paused_contract_group_drain(group, SOCIAL_GRAPH_INDEX_TOPIC)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "Strict broker drain observation failed");
                SocialGraphIndexDlqReceiptError::CoordinatedDrainIncomplete
            })?;
        if boundary.route_fingerprint() != route
            || boundary.group_name() != group
            || boundary.topic() != SOCIAL_GRAPH_INDEX_TOPIC
        {
            return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
        }
        let broker = serde_json::to_value(&boundary).map_err(storage_error)?;
        let txn = self.db.begin().await.map_err(storage_error)?;
        let result = async {
            if txn.get_database_backend() != DbBackend::Postgres {
                return Err(SocialGraphIndexDlqReceiptError::Storage(
                    "coordinated drain evidence requires PostgreSQL".into(),
                ));
            }
            txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await
                .map_err(storage_error)?;
            // Reject sessions that can acknowledge commit before WAL flush.
            let durable = txn
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT 1 WHERE pg_catalog.current_setting('synchronous_commit') <> 'off'"
                        .to_owned(),
                ))
                .await
                .map_err(storage_error)?
                .is_some();
            if !durable {
                return Err(SocialGraphIndexDlqReceiptError::CoordinatedDrainIncomplete);
            }
            Self::verify_paused_receipt_drain_on(&self.neutral, &txn, group, route, generation)
                .await?;
            Self::verify_owner_receipts_within_boundary_on(
                &txn,
                group,
                boundary.stream(),
                boundary.topic(),
                boundary.offsets(),
            )
            .await?;
            self.neutral
                .verify_boundary_on(
                    &txn,
                    group,
                    boundary.stream(),
                    boundary.topic(),
                    boundary.offsets(),
                )
                .await
                .map_err(|error| match error {
                    ConsumerPoisonReceiptError::IdentityConflict => {
                        SocialGraphIndexDlqReceiptError::DrainBoundaryConflict
                    }
                    other => storage_error(other),
                })?;
            let source = runtime
                .verify_offline_contract_source_drain_on(&txn, route)
                .await
                .map_err(|error| {
                    tracing::warn!(%error, "SQL source drain observation failed");
                    SocialGraphIndexDlqReceiptError::CoordinatedDrainIncomplete
                })?;
            let evidence = serde_json::json!({"broker": broker, "source": source});
            match operation {
                DrainOperation::Record(operator) => {
                    Self::insert_drain_observation_on(&txn, group, generation, operator, evidence)
                        .await?;
                    Ok(None)
                }
                DrainOperation::Revalidate => {
                    Self::require_drain_observation_on(&txn, group, generation, evidence).await?;
                    Ok(None)
                }
                DrainOperation::SelectSuccessor {
                    target_route,
                    operator,
                } => {
                    Self::require_drain_observation_on(&txn, group, generation, evidence).await?;
                    Self::select_successor_on(
                        &self.neutral,
                        &txn,
                        group,
                        generation,
                        target_route,
                        operator,
                    )
                    .await
                    .map(Some)
                }
                DrainOperation::AdmitTarget {
                    selection,
                    boundary,
                    operator,
                } => {
                    Self::require_drain_observation_on(&txn, group, generation, evidence).await?;
                    Self::admit_successor_target_on(
                        &self.neutral,
                        &txn,
                        group,
                        generation,
                        &selection,
                        boundary,
                        operator,
                    )
                    .await?;
                    Ok(Some(selection))
                }
                DrainOperation::TransitionClosed {
                    selection,
                    boundary,
                    operator,
                } => {
                    Self::require_drain_observation_on(&txn, group, generation, evidence).await?;
                    Self::commit_closed_transition_on(
                        &self.neutral,
                        &txn,
                        group,
                        generation,
                        &selection,
                        boundary,
                        operator,
                    )
                    .await?;
                    Ok(Some(selection))
                }
            }
        }
        .await;
        match result {
            Ok(selection) => {
                txn.commit().await.map_err(storage_error)?;
                Ok(selection)
            }
            Err(error) => {
                txn.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    // Only called after exact drain revalidation under receipt/admission
    // write exclusion. The old pause serializes competing selection attempts.
    async fn select_successor_on(
        neutral: &GroupReceipts,
        txn: &DatabaseTransaction,
        group: &str,
        generation: i64,
        target_route: &str,
        operator: &str,
    ) -> Result<PhysicalSuccessorSelection, SocialGraphIndexDlqReceiptError> {
        let existing = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT predecessor_group, predecessor_generation, successor_group, target_route, operator_id FROM social_graph_index_source_successors WHERE predecessor_group = $1 AND predecessor_generation = $2",
            vec![group.to_owned().into(), generation.into()],
        )).await.map_err(storage_error)?;
        let selection = match existing {
            Some(row) => {
                let selected = Self::decode_successor(&row)?;
                if selected.target_route != target_route || selected.operator_id != operator {
                    return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
                }
                selected
            }
            None => PhysicalSuccessorSelection {
                predecessor_group: group.to_owned(),
                predecessor_generation: generation,
                successor_group: format!("{SUCCESSOR_GROUP_PREFIX}{}", Uuid::new_v4().simple()),
                target_route: target_route.to_owned(),
                operator_id: operator.to_owned(),
            },
        };
        // Check again even on retry: a reservation is not a license to adopt
        // history introduced by an external writer or broker administrator.
        if Self::physical_route_admission_on(txn, &selection.successor_group)
            .await?
            .is_some()
            || Self::has_physical_history_on(neutral, txn, &selection.successor_group).await?
        {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_successors (predecessor_group, predecessor_generation, successor_group, target_route, operator_id) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (predecessor_group, predecessor_generation) DO NOTHING",
            vec![selection.predecessor_group.clone().into(), generation.into(),
                selection.successor_group.clone().into(), selection.target_route.clone().into(),
                selection.operator_id.clone().into()],
        )).await.map_err(storage_error)?;
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT predecessor_group, predecessor_generation, successor_group, target_route, operator_id FROM social_graph_index_source_successors WHERE predecessor_group = $1 AND predecessor_generation = $2",
            vec![group.to_owned().into(), generation.into()],
        )).await.map_err(storage_error)?
            .ok_or(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict)?;
        if Self::decode_successor(&row)? != selection {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        Ok(selection)
    }

    // No public method accepts serialized target evidence. The caller has
    // verified the live boundary and locked the old receipt/admission tables.
    async fn admit_successor_target_on(
        neutral: &GroupReceipts,
        txn: &DatabaseTransaction,
        group: &str,
        generation: i64,
        selection: &PhysicalSuccessorSelection,
        boundary: serde_json::Value,
        operator: &str,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        txn.execute_unprepared(
            "LOCK TABLE social_graph_index_source_successors IN SHARE MODE NOWAIT",
        )
        .await
        .map_err(storage_error)?;
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT predecessor_group, predecessor_generation, successor_group, target_route, operator_id FROM social_graph_index_source_successors WHERE predecessor_group = $1 AND predecessor_generation = $2",
            vec![group.to_owned().into(), generation.into()],
        )).await.map_err(storage_error)?
            .ok_or(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict)?;
        if &Self::decode_successor(&row)? != selection
            || Self::physical_route_admission_on(txn, &selection.successor_group)
                .await?
                .is_some()
            || Self::has_physical_history_on(neutral, txn, &selection.successor_group).await?
        {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_target_admissions (successor_group, operator_id, boundary) VALUES ($1, $2, $3::jsonb) ON CONFLICT (successor_group) DO NOTHING",
            vec![selection.successor_group.clone().into(), operator.to_owned().into(), boundary.clone().into()],
        )).await.map_err(storage_error)?;
        let matched = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM social_graph_index_source_target_admissions WHERE successor_group = $1 AND operator_id = $2 AND boundary = $3::jsonb",
            vec![selection.successor_group.clone().into(), operator.to_owned().into(), boundary.into()],
        )).await.map_err(storage_error)?.is_some();
        if !matched {
            return Err(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict);
        }
        Ok(())
    }

    // All receipt and source checks, including live predecessor evidence,
    // have been revalidated under the caller's maintenance locks. This
    // operation requires a previously recorded exact target boundary; it
    // cannot implicitly insert or repair admission evidence.
    async fn commit_closed_transition_on(
        neutral: &GroupReceipts,
        txn: &DatabaseTransaction,
        group: &str,
        generation: i64,
        selection: &PhysicalSuccessorSelection,
        boundary: serde_json::Value,
        operator: &str,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        txn.execute_unprepared(
            "LOCK TABLE social_graph_index_source_successors, social_graph_index_source_target_admissions IN SHARE MODE NOWAIT",
        ).await.map_err(storage_error)?;
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT s.predecessor_group, s.predecessor_generation, s.successor_group, s.target_route, s.operator_id FROM social_graph_index_source_successors s JOIN social_graph_index_source_target_admissions a ON a.successor_group = s.successor_group WHERE s.predecessor_group = $1 AND s.predecessor_generation = $2 AND a.boundary = $3::jsonb",
            vec![group.to_owned().into(), generation.into(), boundary.into()],
        )).await.map_err(storage_error)?
            .ok_or(SocialGraphIndexDlqReceiptError::TargetAdmissionConflict)?;
        if &Self::decode_successor(&row)? != selection
            || Self::namespace_retired_on(txn, group).await?
            || Self::physical_route_admission_on(txn, &selection.successor_group)
                .await?
                .is_some()
            || Self::has_physical_history_on(neutral, txn, &selection.successor_group).await?
        {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        // A successor is never observable as generation zero: binding,
        // initial closed epoch and retirement commit together.
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_routes (consumer_group, route_fingerprint) VALUES ($1, $2)",
            vec![selection.successor_group.clone().into(), selection.target_route.clone().into()],
        )).await.map_err(storage_error)?;
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_admission_changes (consumer_group, generation, operator_id) VALUES ($1, 1, $2)",
            vec![selection.successor_group.clone().into(), operator.to_owned().into()],
        )).await.map_err(storage_error)?;
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_transitions (predecessor_group, predecessor_generation, successor_group, operator_id) VALUES ($1, $2, $3, $4)",
            vec![group.to_owned().into(), generation.into(), selection.successor_group.clone().into(), operator.to_owned().into()],
        )).await.map_err(storage_error)?;
        Ok(())
    }

    /// Historical target evidence is eligible for inspection only while the
    /// predecessor generation remains current. It is not activation authority.
    pub async fn current_successor_target_admission(
        &self,
        group: &str,
    ) -> Result<Option<serde_json::Value>, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "target admission requires PostgreSQL".into(),
            ));
        }
        let row = self.db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT a.boundary FROM social_graph_index_source_target_admissions a JOIN social_graph_index_source_successors s ON s.successor_group = a.successor_group WHERE s.predecessor_group = $1 AND s.predecessor_generation = (SELECT MAX(c.generation) FROM social_graph_index_source_admission_changes c WHERE c.consumer_group = s.predecessor_group) AND NOT EXISTS (SELECT 1 FROM social_graph_index_source_transitions t WHERE t.predecessor_group = s.predecessor_group)",
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        row.map(|row| row.try_get("", "boundary").map_err(storage_error))
            .transpose()
    }

    fn decode_successor(
        row: &QueryResult,
    ) -> Result<PhysicalSuccessorSelection, SocialGraphIndexDlqReceiptError> {
        let selection = PhysicalSuccessorSelection {
            predecessor_group: row
                .try_get("", "predecessor_group")
                .map_err(storage_error)?,
            predecessor_generation: row
                .try_get("", "predecessor_generation")
                .map_err(storage_error)?,
            successor_group: row.try_get("", "successor_group").map_err(storage_error)?,
            target_route: row.try_get("", "target_route").map_err(storage_error)?,
            operator_id: row.try_get("", "operator_id").map_err(storage_error)?,
        };
        validate_identity_part("predecessor_group", &selection.predecessor_group)?;
        validate_identity_part("successor_group", &selection.successor_group)?;
        validate_identity_part("operator", &selection.operator_id)?;
        validate_fingerprint("target_route", &selection.target_route)?;
        let suffix = selection
            .successor_group
            .strip_prefix(SUCCESSOR_GROUP_PREFIX);
        if selection.predecessor_generation <= 0
            || selection.predecessor_generation % 2 == 0
            || selection.predecessor_group == selection.successor_group
            || !suffix.is_some_and(|s| {
                s.len() == 32
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorSelectionConflict);
        }
        Ok(selection)
    }

    /// Inspect the immutable committed selection; the returned fields
    /// are not release authority and must be revalidated under owner fences.
    pub async fn committed_successor_selection(
        &self,
        group: &str,
    ) -> Result<Option<PhysicalSuccessorSelection>, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "committed successor selection requires PostgreSQL".into(),
            ));
        }
        let row = self.db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT s.predecessor_group, s.predecessor_generation, s.successor_group, s.target_route, s.operator_id
             FROM social_graph_index_source_successors s JOIN social_graph_index_source_transitions t
               ON t.predecessor_group = s.predecessor_group AND t.predecessor_generation = s.predecessor_generation
                AND t.successor_group = s.successor_group WHERE s.predecessor_group = $1",
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        row.as_ref().map(Self::decode_successor).transpose()
    }

    /// Only the still-current paused generation can expose a selection.
    /// Resume invalidates it permanently without deleting the historical row.
    pub async fn current_successor_selection(
        &self,
        group: &str,
    ) -> Result<Option<PhysicalSuccessorSelection>, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "successor selection requires PostgreSQL".into(),
            ));
        }
        let row = self.db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT s.predecessor_group, s.predecessor_generation, s.successor_group, s.target_route, s.operator_id FROM social_graph_index_source_successors s WHERE s.predecessor_group = $1 AND s.predecessor_generation = (SELECT MAX(c.generation) FROM social_graph_index_source_admission_changes c WHERE c.consumer_group = s.predecessor_group) AND NOT EXISTS (SELECT 1 FROM social_graph_index_source_transitions t WHERE t.predecessor_group = s.predecessor_group)",
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        row.as_ref().map(Self::decode_successor).transpose()
    }

    // The caller has already excluded owner/neutral receipt mutations.
    // Check grouped physical coordinates rather than loading payloads.
    async fn verify_owner_receipts_within_boundary_on(
        txn: &DatabaseTransaction,
        group: &str,
        stream: &str,
        topic: &str,
        tails: &std::collections::BTreeMap<u32, Option<u64>>,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let rows = txn.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT source_stream, source_topic, CAST(source_partition AS BIGINT) AS partition_number, MAX(source_offset) AS last_offset
             FROM (
                 SELECT source_stream, source_topic, source_partition, source_offset FROM social_graph_index_dlq_receipts WHERE consumer_group = $1
                 UNION ALL
                 SELECT source_stream, source_topic, source_partition, source_offset FROM social_graph_index_source_completions WHERE consumer_group = $1
             ) physical_history GROUP BY source_stream, source_topic, source_partition",
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        for row in rows {
            let stored_stream: String = row.try_get("", "source_stream").map_err(storage_error)?;
            let stored_topic: String = row.try_get("", "source_topic").map_err(storage_error)?;
            let partition: i64 = row.try_get("", "partition_number").map_err(storage_error)?;
            let offset: i64 = row.try_get("", "last_offset").map_err(storage_error)?;
            if stored_stream != stream
                || stored_topic != topic
                || !drain_tail_covers(tails, partition, offset)
            {
                return Err(SocialGraphIndexDlqReceiptError::DrainBoundaryConflict);
            }
        }
        Ok(())
    }

    // The only production caller has already verified broker and SQL source
    // evidence. Keeping insertion private prevents accepting fabricated JSON
    // from a CLI or from deserialized external input.
    async fn insert_drain_observation_on(
        txn: &DatabaseTransaction,
        group: &str,
        generation: i64,
        operator: &str,
        evidence: serde_json::Value,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO social_graph_index_source_drain_observations (consumer_group, generation, operator_id, evidence) VALUES ($1, $2, $3, $4::jsonb) ON CONFLICT (consumer_group, generation) DO NOTHING",
            vec![group.to_owned().into(), generation.into(), operator.to_owned().into(), evidence.clone().into()],
        )).await.map_err(storage_error)?;
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM social_graph_index_source_drain_observations WHERE consumer_group = $1 AND generation = $2 AND operator_id = $3 AND evidence = $4::jsonb",
            vec![group.to_owned().into(), generation.into(), operator.to_owned().into(), evidence.into()],
        )).await.map_err(storage_error)?;
        if row.is_none() {
            return Err(SocialGraphIndexDlqReceiptError::DrainEvidenceConflict);
        }
        Ok(())
    }

    async fn require_drain_observation_on(
        txn: &DatabaseTransaction,
        group: &str,
        generation: i64,
        evidence: serde_json::Value,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let row = txn.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT 1 FROM social_graph_index_source_drain_observations WHERE consumer_group = $1 AND generation = $2 AND evidence = $3::jsonb",
            vec![group.to_owned().into(), generation.into(), evidence.into()],
        )).await.map_err(storage_error)?;
        if row.is_none() {
            return Err(SocialGraphIndexDlqReceiptError::DrainEvidenceConflict);
        }
        Ok(())
    }

    /// Read historical evidence only if the exact admission remains paused.
    /// The record does not prove external conditions stayed unchanged.
    pub async fn current_drain_observation(
        &self,
        group: &str,
    ) -> Result<Option<serde_json::Value>, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "coordinated drain evidence requires PostgreSQL".into(),
            ));
        }
        let row = self.db.query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT d.evidence FROM social_graph_index_source_drain_observations d WHERE d.consumer_group = $1 AND d.generation = (SELECT MAX(c.generation) FROM social_graph_index_source_admission_changes c WHERE c.consumer_group = d.consumer_group) AND NOT EXISTS (SELECT 1 FROM social_graph_index_source_transitions t WHERE t.predecessor_group = d.consumer_group)",
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?;
        row.map(|row| row.try_get("", "evidence").map_err(storage_error))
            .transpose()
    }

    async fn has_physical_history_on(
        neutral: &GroupReceipts,
        transaction: &DatabaseTransaction,
        group: &str,
    ) -> Result<bool, SocialGraphIndexDlqReceiptError> {
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        let prefix = placeholder_prefix(backend);
        let owner_history = transaction.query_one_raw(Statement::from_sql_and_values(
            backend,
            format!("SELECT 1 FROM social_graph_index_dlq_receipts WHERE consumer_group = {prefix}1 UNION ALL SELECT 1 FROM social_graph_index_source_completions WHERE consumer_group = {prefix}1 LIMIT 1"),
            vec![group.to_owned().into()],
        )).await.map_err(storage_error)?.is_some();
        Ok(owner_history
            || neutral
                .has_history_on(transaction, group)
                .await
                .map_err(storage_error)?)
    }

    /// Offline operator attestation, not inferred broker proof. The operator
    /// must stop every writer (including old binaries), prevent broker changes,
    /// and review evidence that ALL legacy physical decisions belong to route.
    /// Never call from runtime startup. A SQL lock cannot establish that external
    /// precondition; it only excludes concurrent receipt mutations during commit.
    /// The route and evidence are inserted atomically and cannot be replaced.
    pub async fn adopt_legacy_physical_route(
        &self,
        group: &str,
        route: &str,
        operator: &str,
        evidence_sha256: &str,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", group)?;
        if group.starts_with(SUCCESSOR_GROUP_PREFIX) {
            return Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated);
        }
        validate_identity_part("operator", operator)?;
        validate_fingerprint("route_fingerprint", route)?;
        validate_fingerprint("evidence_sha256", evidence_sha256)?;
        let backend = self.db.get_database_backend();
        if backend != DbBackend::Postgres {
            return Err(SocialGraphIndexDlqReceiptError::Storage(
                "offline route adoption requires PostgreSQL".into(),
            ));
        }
        let transaction = self.db.begin().await.map_err(storage_error)?;
        let result = async {
            transaction.execute_unprepared("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await.map_err(storage_error)?;
            // Fail rather than wait behind a live SQL writer. No broker I/O
            // or evidence-file reads inside the transaction.
            transaction.execute_unprepared(
                "LOCK TABLE social_graph_index_source_routes, social_graph_index_dlq_receipts, social_graph_index_source_completions IN SHARE ROW EXCLUSIVE MODE NOWAIT",
            ).await.map_err(storage_error)?;
            self.neutral.lock_on(&transaction)
                .await.map_err(storage_error)?;
            let binding = transaction.query_one_raw(Statement::from_sql_and_values(
                backend,
                "SELECT route_fingerprint FROM social_graph_index_source_routes WHERE consumer_group = $1",
                vec![group.to_owned().into()],
            )).await.map_err(storage_error)?;
            if let Some(binding) = binding {
                let stored: String = binding.try_get("", "route_fingerprint").map_err(storage_error)?;
                if stored != route {
                    return Err(SocialGraphIndexDlqReceiptError::RouteConflict);
                }
                // Only a retry of the identical adoption is idempotent.
                let audit = transaction.query_one_raw(Statement::from_sql_and_values(
                    backend,
                    "SELECT operator_id, evidence_sha256 FROM social_graph_index_source_route_adoptions WHERE consumer_group = $1",
                    vec![group.to_owned().into()],
                )).await.map_err(storage_error)?.ok_or(SocialGraphIndexDlqReceiptError::RouteAdoptionConflict)?;
                let stored_operator: String = audit.try_get("", "operator_id").map_err(storage_error)?;
                let stored_evidence: String = audit.try_get("", "evidence_sha256").map_err(storage_error)?;
                if stored_operator != operator || stored_evidence != evidence_sha256 {
                    return Err(SocialGraphIndexDlqReceiptError::RouteAdoptionConflict);
                }
                return Ok(());
            }
            if !Self::has_physical_history_on(&self.neutral, &transaction, group).await? {
                return Err(SocialGraphIndexDlqReceiptError::RouteAdoptionConflict);
            }
            transaction.execute_raw(Statement::from_sql_and_values(
                backend,
                "INSERT INTO social_graph_index_source_routes (consumer_group, route_fingerprint) VALUES ($1, $2)",
                vec![group.to_owned().into(), route.to_owned().into()],
            )).await.map_err(storage_error)?;
            transaction.execute_raw(Statement::from_sql_and_values(
                backend,
                "INSERT INTO social_graph_index_source_route_adoptions (consumer_group, operator_id, evidence_sha256) VALUES ($1, $2, $3)",
                vec![group.to_owned().into(), operator.to_owned().into(), evidence_sha256.to_owned().into()],
            )).await.map_err(storage_error)?;
            Ok(())
        }.await;
        match result {
            Ok(()) => transaction.commit().await.map_err(storage_error),
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    pub async fn find(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<Option<SocialGraphIndexDlqReceipt>, SocialGraphIndexDlqReceiptError> {
        Self::find_on(&self.db, identity).await
    }

    pub(crate) async fn find_on<C: ConnectionTrait>(
        connection: &C,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<Option<SocialGraphIndexDlqReceipt>, SocialGraphIndexDlqReceiptError> {
        let backend = connection.get_database_backend();
        ensure_supported_backend(backend)?;
        let row = connection
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_sql(backend, false),
                receipt_key_values(identity, backend),
            ))
            .await
            .map_err(storage_error)?;
        row.map(|row| decode_and_validate_receipt(&row, identity, backend))
            .transpose()
    }

    /// Read the existing owner decision by physical source, without deriving a
    /// tenant or event UUID from undecodable bytes. Multiple rows or conflicting
    /// bytes at the same coordinates are not safe recovery authority.
    pub(crate) async fn find_by_physical_source(
        &self,
        consumer_group: &str,
        stream: &str,
        topic: &str,
        partition: u32,
        offset: u64,
        payload: &[u8],
    ) -> Result<Option<PhysicalOwnerDlqReceipt>, SocialGraphIndexDlqReceiptError> {
        Self::find_by_physical_source_on(
            &self.db,
            consumer_group,
            stream,
            topic,
            partition,
            offset,
            payload,
        )
        .await
    }

    pub(crate) async fn find_by_physical_source_on<C: ConnectionTrait>(
        connection: &C,
        consumer_group: &str,
        stream: &str,
        topic: &str,
        partition: u32,
        offset: u64,
        payload: &[u8],
    ) -> Result<Option<PhysicalOwnerDlqReceipt>, SocialGraphIndexDlqReceiptError> {
        let backend = connection.get_database_backend();
        ensure_supported_backend(backend)?;
        let rows = connection
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                select_physical_receipt_sql(backend),
                vec![
                    consumer_group.to_owned().into(),
                    stream.to_owned().into(),
                    topic.to_owned().into(),
                    i64::from(partition).into(),
                    source_offset_value(offset)?,
                ],
            ))
            .await
            .map_err(storage_error)?;
        if rows.len() > 1 {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
        }
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let stored_payload: Vec<u8> = row.try_get("", "payload").map_err(storage_error)?;
        if stored_payload.as_slice() != payload {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
        }
        let identity = SocialGraphIndexDlqIdentity::new(
            stored_uuid(row, "tenant_id", backend)?,
            stored_uuid(row, "event_id", backend)?,
            consumer_group,
            stream,
            topic,
            partition,
            offset,
            stored_payload,
        )?;
        let receipt = decode_and_validate_receipt(row, &identity, backend)?;
        Ok(Some(PhysicalOwnerDlqReceipt {
            identity,
            receipt,
            publishing_expired: publishing_claim_expired(row)?,
        }))
    }

    /// Returns terminal owner receipt identities in stable, bounded keyset pages.
    /// Only published/acknowledged receipts are eligible for startup Outbox backfill.
    pub async fn terminal_identities_after(
        &self,
        consumer_group: &str,
        after: Option<(Uuid, Uuid)>,
        limit: usize,
    ) -> Result<Vec<(Uuid, Uuid)>, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("consumer_group", consumer_group)?;
        if !(1..=1_000).contains(&limit) {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "page_limit",
                reason: "must be between 1 and 1000",
            });
        }
        if after.is_some_and(|(tenant_id, event_id)| tenant_id.is_nil() || event_id.is_nil()) {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "after_identity",
                reason: "tenant and event IDs must not be nil",
            });
        }
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let limit =
            i64::try_from(limit).map_err(|_| SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "page_limit",
                reason: "is out of range",
            })?;
        let (sql, values) = match (backend, after) {
            (DbBackend::Postgres, None) => (
                "SELECT tenant_id, event_id FROM social_graph_index_dlq_receipts WHERE consumer_group = $1 AND state IN ('published', 'acknowledged') ORDER BY tenant_id, event_id LIMIT $2",
                vec![consumer_group.to_owned().into(), limit.into()],
            ),
            (DbBackend::Postgres, Some((tenant_id, event_id))) => (
                "SELECT tenant_id, event_id FROM social_graph_index_dlq_receipts WHERE consumer_group = $1 AND state IN ('published', 'acknowledged') AND (tenant_id > $2 OR (tenant_id = $2 AND event_id > $3)) ORDER BY tenant_id, event_id LIMIT $4",
                vec![
                    consumer_group.to_owned().into(),
                    uuid_value(tenant_id, backend),
                    uuid_value(event_id, backend),
                    limit.into(),
                ],
            ),
            (DbBackend::Sqlite, None) => (
                "SELECT tenant_id, event_id FROM social_graph_index_dlq_receipts WHERE consumer_group = ?1 AND state IN ('published', 'acknowledged') ORDER BY tenant_id, event_id LIMIT ?2",
                vec![consumer_group.to_owned().into(), limit.into()],
            ),
            (DbBackend::Sqlite, Some((tenant_id, event_id))) => (
                "SELECT tenant_id, event_id FROM social_graph_index_dlq_receipts WHERE consumer_group = ?1 AND state IN ('published', 'acknowledged') AND (tenant_id > ?2 OR (tenant_id = ?2 AND event_id > ?3)) ORDER BY tenant_id, event_id LIMIT ?4",
                vec![
                    consumer_group.to_owned().into(),
                    uuid_value(tenant_id, backend),
                    uuid_value(event_id, backend),
                    limit.into(),
                ],
            ),
            (backend, _) => {
                return Err(SocialGraphIndexDlqReceiptError::Storage(format!(
                    "Social Graph Index DLQ receipts do not support database backend {backend:?}"
                )));
            }
        };
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(backend, sql, values))
            .await
            .map_err(storage_error)?;
        rows.into_iter()
            .map(|row| {
                Ok((
                    stored_uuid(&row, "tenant_id", backend)?,
                    stored_uuid(&row, "event_id", backend)?,
                ))
            })
            .collect()
    }

    /// Enter the shared physical source fence before Index inbox/owner locks.
    /// This method performs no broker I/O. The caller commits the projection,
    /// Outbox ACK and physical completion together on this transaction.
    pub(crate) async fn admit_projection(
        &self,
        transaction: &DatabaseTransaction,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<Option<SocialGraphIndexDlqReceipt>, SocialGraphIndexDlqReceiptError> {
        self.fence_owner_choice_on(transaction, identity).await?;
        if let Some(existing) = Self::find_by_physical_source_on(
            transaction,
            &identity.consumer_group,
            &identity.source_stream,
            &identity.source_topic,
            identity.source_partition,
            identity.source_offset,
            &identity.payload,
        )
        .await?
        {
            if existing.identity != *identity
                || Self::projection_completed_on(transaction, identity).await?
            {
                return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
            }
            return Ok(Some(existing.receipt));
        }
        // A logical receipt at other coordinates is an identity conflict,
        // not authority to apply a second interpretation of the event.
        Self::find_on(transaction, identity).await
    }

    /// Recover positive authority from the exact physical source, without
    /// interpreting an envelope that no longer decodes.
    pub(crate) async fn find_raw_projection_completion(
        &self,
        group: &str,
        stream: &str,
        topic: &str,
        partition: u32,
        offset: u64,
        payload: &[u8],
    ) -> Result<Option<SocialGraphIndexDlqIdentity>, SocialGraphIndexDlqReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let Some(row) =
            projection_completion_row(&self.db, group, stream, topic, partition, offset).await?
        else {
            return Ok(None);
        };
        let identity = SocialGraphIndexDlqIdentity::new(
            stored_uuid(&row, "tenant_id", backend)?,
            stored_uuid(&row, "event_id", backend)?,
            group,
            stream,
            topic,
            partition,
            offset,
            payload.to_vec(),
        )?;
        verify_projection_completion(&row, &identity, backend)?;
        // Both decisions are mutually exclusive under the production fence.
        // Refuse legacy/corrupt dual authority rather than choosing a winner.
        if self
            .find_by_physical_source(group, stream, topic, partition, offset, payload)
            .await?
            .is_some()
        {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
        }
        Ok(Some(identity))
    }

    /// Check a prior committed physical projection and its exact logical binding.
    pub(crate) async fn projection_completed_on(
        transaction: &DatabaseTransaction,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<bool, SocialGraphIndexDlqReceiptError> {
        let Some(row) = projection_completion_row(
            transaction,
            &identity.consumer_group,
            &identity.source_stream,
            &identity.source_topic,
            identity.source_partition,
            identity.source_offset,
        )
        .await?
        else {
            return Ok(false);
        };
        verify_projection_completion(&row, identity, transaction.get_database_backend())?;
        Ok(true)
    }

    /// Only the projection transaction may record this positive completion.
    pub(crate) async fn record_projection_completion(
        transaction: &DatabaseTransaction,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let backend = transaction.get_database_backend();
        let prefix = placeholder_prefix(backend);
        let sql = format!(
            "INSERT INTO social_graph_index_source_completions (consumer_group, source_stream, source_topic, source_partition, source_offset, tenant_id, event_id, payload_sha256) VALUES ({prefix}1, {prefix}2, {prefix}3, {prefix}4, {prefix}5, {prefix}6, {prefix}7, {prefix}8) ON CONFLICT (consumer_group, source_stream, source_topic, source_partition, source_offset) DO NOTHING"
        );
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                sql,
                vec![
                    identity.consumer_group.clone().into(),
                    identity.source_stream.clone().into(),
                    identity.source_topic.clone().into(),
                    i64::from(identity.source_partition).into(),
                    source_offset_value(identity.source_offset)?,
                    uuid_value(identity.tenant_id, backend),
                    uuid_value(identity.event_id, backend),
                    Sha256::digest(&identity.payload).to_vec().into(),
                ],
            ))
            .await
            .map_err(storage_error)?;
        if !Self::projection_completed_on(transaction, identity).await? {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
        }
        Ok(())
    }

    pub async fn reserve_and_claim(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
        stable_error_code: &str,
        projection_attempt_count: u32,
        publisher_id: Uuid,
        lease_duration: Duration,
    ) -> Result<SocialGraphIndexDlqPublishClaim, SocialGraphIndexDlqReceiptError> {
        validate_identity_part("stable_error_code", stable_error_code)?;
        if projection_attempt_count == 0 {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
                field: "projection_attempt_count",
                reason: "must be positive",
            });
        }
        if publisher_id.is_nil() {
            return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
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
                projection_attempt_count,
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
        identity: &SocialGraphIndexDlqIdentity,
        stable_error_code: &str,
        projection_attempt_count: u32,
        publisher_id: Uuid,
        lease_seconds: u64,
    ) -> Result<SocialGraphIndexDlqPublishClaim, SocialGraphIndexDlqReceiptError> {
        let backend = transaction.get_database_backend();
        ensure_supported_backend(backend)?;
        // Production reservations share Events' physical source fence with the
        // neutral store. SQLite unit fixtures do not install connector tables.
        if backend == DbBackend::Postgres {
            self.fence_owner_choice_on(transaction, identity).await?;
            if projection_completion_row(
                transaction,
                &identity.consumer_group,
                &identity.source_stream,
                &identity.source_topic,
                identity.source_partition,
                identity.source_offset,
            )
            .await?
            .is_some()
            {
                return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
            }
            if let Some(existing) = Self::find_by_physical_source_on(
                transaction,
                &identity.consumer_group,
                &identity.source_stream,
                &identity.source_topic,
                identity.source_partition,
                identity.source_offset,
                &identity.payload,
            )
            .await?
                && existing.identity != *identity
            {
                return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
            }
        }
        let mut insert_values = receipt_key_values(identity, backend);
        insert_values.extend([
            identity.source_stream.clone().into(),
            identity.source_topic.clone().into(),
            i64::from(identity.source_partition).into(),
            source_offset_value(identity.source_offset)?,
            identity.payload.clone().into(),
            stable_error_code.to_owned().into(),
            i64::from(projection_attempt_count).into(),
        ]);
        transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                insert_receipt_sql(backend),
                insert_values,
            ))
            .await
            .map_err(storage_error)?;

        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_sql(backend, true),
                receipt_key_values(identity, backend),
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                SocialGraphIndexDlqReceiptError::Storage(
                    "reserved DLQ receipt disappeared before claim".to_owned(),
                )
            })?;
        let receipt = decode_and_validate_receipt(&row, identity, backend)?;
        if receipt.stable_error_code != stable_error_code {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
        }
        match receipt.state {
            SocialGraphIndexDlqReceiptState::Published => {
                return Ok(SocialGraphIndexDlqPublishClaim::AlreadyPublished);
            }
            SocialGraphIndexDlqReceiptState::Acknowledged => {
                return Ok(SocialGraphIndexDlqPublishClaim::AlreadyAcknowledged);
            }
            SocialGraphIndexDlqReceiptState::Publishing => {
                return if publishing_claim_expired(&row)? {
                    Ok(SocialGraphIndexDlqPublishClaim::ReconciliationRequired)
                } else {
                    Ok(SocialGraphIndexDlqPublishClaim::Busy)
                };
            }
            SocialGraphIndexDlqReceiptState::Reserved => {}
        }

        let mut claim_values = vec![
            uuid_value(publisher_id, backend),
            i64::try_from(lease_seconds)
                .map_err(|_| SocialGraphIndexDlqReceiptError::InvalidIdentity {
                    field: "lease_duration",
                    reason: "is out of range",
                })?
                .into(),
        ];
        claim_values.extend(receipt_key_values(identity, backend));
        let claimed = transaction
            .execute_raw(Statement::from_sql_and_values(
                backend,
                claim_receipt_sql(backend),
                claim_values,
            ))
            .await
            .map_err(storage_error)?;
        if claimed.rows_affected() == 1 {
            return Ok(SocialGraphIndexDlqPublishClaim::Claimed);
        }

        let current = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend,
                select_receipt_sql(backend, true),
                receipt_key_values(identity, backend),
            ))
            .await
            .map_err(storage_error)?
            .ok_or_else(|| {
                SocialGraphIndexDlqReceiptError::Storage(
                    "DLQ receipt disappeared after failed claim".to_owned(),
                )
            })?;
        let claim_expired = publishing_claim_expired(&current)?;
        let current = decode_and_validate_receipt(&current, identity, backend)?;
        Ok(match current.state {
            SocialGraphIndexDlqReceiptState::Published => {
                SocialGraphIndexDlqPublishClaim::AlreadyPublished
            }
            SocialGraphIndexDlqReceiptState::Acknowledged => {
                SocialGraphIndexDlqPublishClaim::AlreadyAcknowledged
            }
            SocialGraphIndexDlqReceiptState::Reserved => SocialGraphIndexDlqPublishClaim::Busy,
            SocialGraphIndexDlqReceiptState::Publishing if claim_expired => {
                SocialGraphIndexDlqPublishClaim::ReconciliationRequired
            }
            SocialGraphIndexDlqReceiptState::Publishing => SocialGraphIndexDlqPublishClaim::Busy,
        })
    }

    pub(crate) async fn mark_published_and_acknowledge_outbox(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
        publisher_id: Uuid,
        envelope: &ContractEventEnvelope,
        physical_group: &str,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        if envelope.id() != identity.event_id
            || envelope.tenant_id() != identity.tenant_id
            || identity.consumer_group != physical_group
        {
            return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
        }
        // The durable Outbox obligation is logical, not a broker-group
        // identifier. Never register or ACK a new obligation on cutover.
        self.finish_publication(
            identity,
            publisher_id,
            Some((
                crate::index_consumer::SOCIAL_GRAPH_INDEX_OUTBOX_CONSUMER_KEY,
                envelope,
            )),
        )
        .await
    }

    pub(crate) async fn mark_published(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
        publisher_id: Uuid,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        self.finish_publication(identity, publisher_id, None).await
    }

    async fn finish_publication(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
        publisher_id: Uuid,
        outbox_source: Option<(&str, &ContractEventEnvelope)>,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let transaction = self.db.begin().await.map_err(storage_error)?;
        let result = async {
            let mut values = vec![uuid_value(publisher_id, backend)];
            values.extend(receipt_key_values(identity, backend));
            values.extend(exact_source_values(identity)?);
            let updated = transaction
                .execute_raw(Statement::from_sql_and_values(
                    backend,
                    mark_published_sql(backend),
                    values,
                ))
                .await
                .map_err(storage_error)?;
            if updated.rows_affected() != 1 {
                let row = transaction
                    .query_one_raw(Statement::from_sql_and_values(
                        backend,
                        select_receipt_sql(backend, true),
                        receipt_key_values(identity, backend),
                    ))
                    .await
                    .map_err(storage_error)?
                    .ok_or(SocialGraphIndexDlqReceiptError::ClaimLost)?;
                let current = decode_and_validate_receipt(&row, identity, backend)?;
                if !matches!(
                    current.state,
                    SocialGraphIndexDlqReceiptState::Published
                        | SocialGraphIndexDlqReceiptState::Acknowledged
                ) {
                    return Err(SocialGraphIndexDlqReceiptError::ClaimLost);
                }
            }

            if let Some((consumer_key, envelope)) = outbox_source {
                OutboxConsumer::acknowledge_contract_envelope_in_transaction(
                    &transaction,
                    consumer_key,
                    envelope,
                )
                .await
                .map_err(storage_error)?;
            }

            let row = transaction
                .query_one_raw(Statement::from_sql_and_values(
                    backend,
                    select_receipt_sql(backend, false),
                    receipt_key_values(identity, backend),
                ))
                .await
                .map_err(storage_error)?
                .ok_or(SocialGraphIndexDlqReceiptError::ClaimLost)?;
            let current = decode_and_validate_receipt(&row, identity, backend)?;
            if !matches!(
                current.state,
                SocialGraphIndexDlqReceiptState::Published
                    | SocialGraphIndexDlqReceiptState::Acknowledged
            ) {
                return Err(SocialGraphIndexDlqReceiptError::ClaimLost);
            }
            Ok(())
        }
        .await;

        match result {
            Ok(()) => transaction.commit().await.map_err(storage_error),
            Err(error) => {
                transaction.rollback().await.map_err(storage_error)?;
                Err(error)
            }
        }
    }

    pub async fn mark_acknowledged(
        &self,
        identity: &SocialGraphIndexDlqIdentity,
    ) -> Result<(), SocialGraphIndexDlqReceiptError> {
        let backend = self.db.get_database_backend();
        ensure_supported_backend(backend)?;
        let mut values = receipt_key_values(identity, backend);
        values.extend(exact_source_values(identity)?);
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
            Some(SocialGraphIndexDlqReceiptState::Acknowledged) => Ok(()),
            _ => Err(SocialGraphIndexDlqReceiptError::ClaimLost),
        }
    }
}

#[async_trait::async_trait]
impl ConsumerPoisonClaimGuard<DatabaseTransaction> for SocialGraphIndexDlqReceiptStore {
    async fn check(
        &self,
        transaction: &DatabaseTransaction,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<ConsumerPoisonIdentity, ConsumerPoisonReceiptError> {
        // Use the caller's transaction, never a second connection or a lock
        // acquired after the connector has already reserved its own receipt.
        // A committed physical Index result excludes a new neutral choice.
        // No decoded identity is invented for an undecodable redelivery.
        if projection_completion_row(
            transaction,
            identity.consumer_group(),
            identity.source_stream(),
            identity.source_topic(),
            identity.source_partition(),
            identity.source_offset(),
        )
        .await
        .map_err(|error| ConsumerPoisonReceiptError::Storage(error.to_string()))?
        .is_some()
        {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        match Self::find_by_physical_source_on(
            transaction,
            identity.consumer_group(),
            identity.source_stream(),
            identity.source_topic(),
            identity.source_partition(),
            identity.source_offset(),
            identity.payload(),
        )
        .await
        {
            Ok(None) => Ok(identity.clone()),
            Ok(Some(_)) => Err(ConsumerPoisonReceiptError::IdentityConflict),
            Err(error) if error.is_retryable() => {
                Err(ConsumerPoisonReceiptError::Storage(error.to_string()))
            }
            Err(_) => Err(ConsumerPoisonReceiptError::IdentityConflict),
        }
    }
}

fn verify_projection_completion(
    row: &QueryResult,
    identity: &SocialGraphIndexDlqIdentity,
    backend: DbBackend,
) -> Result<(), SocialGraphIndexDlqReceiptError> {
    let digest: Vec<u8> = row.try_get("", "payload_sha256").map_err(storage_error)?;
    if digest != Sha256::digest(&identity.payload).to_vec()
        || stored_uuid(row, "tenant_id", backend)? != identity.tenant_id
        || stored_uuid(row, "event_id", backend)? != identity.event_id
    {
        return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
    }
    Ok(())
}

async fn projection_completion_row<C: ConnectionTrait>(
    transaction: &C,
    group: &str,
    stream: &str,
    topic: &str,
    partition: u32,
    offset: u64,
) -> Result<Option<QueryResult>, SocialGraphIndexDlqReceiptError> {
    let backend = transaction.get_database_backend();
    let prefix = placeholder_prefix(backend);
    transaction.query_one_raw(Statement::from_sql_and_values(
        backend,
        format!("SELECT tenant_id, event_id, payload_sha256 FROM social_graph_index_source_completions WHERE consumer_group = {prefix}1 AND source_stream = {prefix}2 AND source_topic = {prefix}3 AND source_partition = {prefix}4 AND source_offset = {prefix}5"),
        vec![group.to_owned().into(), stream.to_owned().into(), topic.to_owned().into(),
            i64::from(partition).into(), source_offset_value(offset)?],
    )).await.map_err(storage_error)
}

fn decode_and_validate_receipt(
    row: &sea_orm::QueryResult,
    identity: &SocialGraphIndexDlqIdentity,
    backend: DbBackend,
) -> Result<SocialGraphIndexDlqReceipt, SocialGraphIndexDlqReceiptError> {
    let stored_stream: String = row.try_get("", "source_stream").map_err(storage_error)?;
    let stored_topic: String = row.try_get("", "source_topic").map_err(storage_error)?;
    let stored_partition: i64 = row.try_get("", "source_partition").map_err(storage_error)?;
    let stored_offset: i64 = row.try_get("", "source_offset").map_err(storage_error)?;
    let stored_payload: Vec<u8> = row.try_get("", "payload").map_err(storage_error)?;
    let stored_tenant = stored_uuid(row, "tenant_id", backend)?;
    let stored_event = stored_uuid(row, "event_id", backend)?;
    let stored_group: String = row.try_get("", "consumer_group").map_err(storage_error)?;
    if stored_tenant != identity.tenant_id
        || stored_event != identity.event_id
        || stored_group != identity.consumer_group
        || stored_stream != identity.source_stream
        || stored_topic != identity.source_topic
        || stored_partition != i64::from(identity.source_partition)
        || stored_offset != source_offset_i64(identity.source_offset)?
        || stored_payload != identity.payload
    {
        return Err(SocialGraphIndexDlqReceiptError::IdentityConflict);
    }
    let state: String = row.try_get("", "state").map_err(storage_error)?;
    let stable_error_code: String = row
        .try_get("", "stable_error_code")
        .map_err(storage_error)?;
    let projection_attempt_count: i64 = row
        .try_get("", "projection_attempt_count")
        .map_err(storage_error)?;
    let projection_attempt_count = u32::try_from(projection_attempt_count).map_err(|_| {
        SocialGraphIndexDlqReceiptError::Storage(
            "stored DLQ projection attempt count is invalid".to_owned(),
        )
    })?;
    Ok(SocialGraphIndexDlqReceipt {
        state: SocialGraphIndexDlqReceiptState::parse(&state)?,
        stable_error_code,
        projection_attempt_count,
    })
}

fn publishing_claim_expired(row: &QueryResult) -> Result<bool, SocialGraphIndexDlqReceiptError> {
    row.try_get("", "publishing_claim_expired")
        .map_err(storage_error)
}

fn drain_tail_covers(
    tails: &std::collections::BTreeMap<u32, Option<u64>>,
    partition: i64,
    offset: i64,
) -> bool {
    u32::try_from(partition)
        .ok()
        .and_then(|p| tails.get(&p).copied().flatten())
        .zip(u64::try_from(offset).ok())
        .is_some_and(|(tail, offset)| offset <= tail)
}

#[cfg(test)]
#[test]
fn drain_tail_requires_known_nonempty_partition_and_representable_offset() {
    let tails = std::collections::BTreeMap::from([(1, Some(0)), (2, Some(10)), (3, None)]);
    assert!(drain_tail_covers(&tails, 1, 0));
    assert!(drain_tail_covers(&tails, 2, 9));
    assert!(drain_tail_covers(&tails, 2, 10));
    for (partition, offset) in [(1, 1), (2, 11), (3, 0), (4, 0), (-1, 0), (2, -1)] {
        assert!(!drain_tail_covers(&tails, partition, offset));
    }
}

fn validate_fingerprint(
    field: &'static str,
    value: &str,
) -> Result<(), SocialGraphIndexDlqReceiptError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field,
            reason: "must be a lowercase SHA-256 fingerprint",
        });
    }
    Ok(())
}

fn validate_identity_part(
    field: &'static str,
    value: &str,
) -> Result<(), SocialGraphIndexDlqReceiptError> {
    if value.is_empty() {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field,
            reason: "must not be empty",
        });
    }
    if value.trim() != value {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field,
            reason: "must not have surrounding whitespace",
        });
    }
    if value.len() > MAX_IDENTITY_BYTES {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field,
            reason: "exceeds the durable receipt limit",
        });
    }
    if value.chars().any(char::is_control) {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field,
            reason: "must not contain control characters",
        });
    }
    Ok(())
}

fn validate_lease_duration(
    lease_duration: Duration,
) -> Result<u64, SocialGraphIndexDlqReceiptError> {
    if lease_duration.subsec_nanos() != 0 {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field: "lease_duration",
            reason: "must be a whole number of seconds",
        });
    }
    let seconds = lease_duration.as_secs();
    if seconds == 0 || seconds > MAX_LEASE_SECONDS {
        return Err(SocialGraphIndexDlqReceiptError::InvalidIdentity {
            field: "lease_duration",
            reason: "must be between 1 and 86400 seconds",
        });
    }
    Ok(seconds)
}

fn ensure_supported_backend(backend: DbBackend) -> Result<(), SocialGraphIndexDlqReceiptError> {
    match backend {
        DbBackend::Postgres => Ok(()),
        DbBackend::Sqlite if cfg!(test) => Ok(()),
        backend => Err(SocialGraphIndexDlqReceiptError::Storage(format!(
            "Social Graph Index DLQ receipts do not support {backend:?}"
        ))),
    }
}

fn storage_error(error: impl std::fmt::Display) -> SocialGraphIndexDlqReceiptError {
    SocialGraphIndexDlqReceiptError::Storage(error.to_string())
}

fn placeholder_prefix(backend: DbBackend) -> &'static str {
    match backend {
        DbBackend::Postgres => "$",
        DbBackend::Sqlite => "?",
        // INVARIANT: ensure_supported_backend rejects any database backend other than Postgres or Sqlite.
        _ => unreachable!("unsupported database backend was validated"),
    }
}

fn uuid_value(value: Uuid, backend: DbBackend) -> SqlValue {
    match backend {
        DbBackend::Postgres => value.into(),
        DbBackend::Sqlite => value.to_string().into(),
        // INVARIANT: ensure_supported_backend rejects any database backend other than Postgres or Sqlite.
        _ => unreachable!("unsupported database backend was validated"),
    }
}

fn stored_uuid(
    row: &sea_orm::QueryResult,
    column: &str,
    backend: DbBackend,
) -> Result<Uuid, SocialGraphIndexDlqReceiptError> {
    match backend {
        DbBackend::Postgres => row.try_get("", column).map_err(storage_error),
        DbBackend::Sqlite => {
            let value: String = row.try_get("", column).map_err(storage_error)?;
            Uuid::parse_str(&value).map_err(storage_error)
        }
        // INVARIANT: ensure_supported_backend rejects any database backend other than Postgres or Sqlite.
        _ => unreachable!("unsupported database backend was validated"),
    }
}

fn source_offset_i64(offset: u64) -> Result<i64, SocialGraphIndexDlqReceiptError> {
    i64::try_from(offset).map_err(|_| SocialGraphIndexDlqReceiptError::InvalidIdentity {
        field: "source_offset",
        reason: "exceeds the durable receipt range",
    })
}

fn source_offset_value(offset: u64) -> Result<SqlValue, SocialGraphIndexDlqReceiptError> {
    Ok(source_offset_i64(offset)?.into())
}

fn receipt_key_values(identity: &SocialGraphIndexDlqIdentity, backend: DbBackend) -> Vec<SqlValue> {
    vec![
        uuid_value(identity.tenant_id, backend),
        identity.consumer_group.clone().into(),
        uuid_value(identity.event_id, backend),
    ]
}

// A logical owner key locates the receipt; exact physical source authorizes
// its transition. Never mutate first and validate only when no rows changed.
fn exact_source_values(
    identity: &SocialGraphIndexDlqIdentity,
) -> Result<Vec<SqlValue>, SocialGraphIndexDlqReceiptError> {
    Ok(vec![
        identity.source_stream.clone().into(),
        identity.source_topic.clone().into(),
        i64::from(identity.source_partition).into(),
        source_offset_value(identity.source_offset)?,
        identity.payload.clone().into(),
    ])
}

fn insert_receipt_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "INSERT INTO social_graph_index_dlq_receipts (tenant_id, consumer_group, event_id, source_stream, source_topic, source_partition, source_offset, payload, stable_error_code, projection_attempt_count, state) VALUES ({prefix}1, {prefix}2, {prefix}3, {prefix}4, {prefix}5, {prefix}6, {prefix}7, {prefix}8, {prefix}9, {prefix}10, 'reserved') ON CONFLICT (tenant_id, consumer_group, event_id) DO NOTHING"
    )
}

const RECEIPT_SELECT: &str = "SELECT tenant_id, consumer_group, event_id, source_stream, source_topic, \
         CAST(source_partition AS BIGINT) AS source_partition, source_offset, payload, stable_error_code, \
         CAST(projection_attempt_count AS BIGINT) AS projection_attempt_count, state, \
         COALESCE(state = 'publishing' AND lease_expires_at <= CURRENT_TIMESTAMP, FALSE) \
         AS publishing_claim_expired \
         FROM social_graph_index_dlq_receipts";

fn select_receipt_sql(backend: DbBackend, lock: bool) -> String {
    let prefix = placeholder_prefix(backend);
    let lock = if lock && backend == DbBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    format!(
        "{RECEIPT_SELECT} WHERE tenant_id = {prefix}1 AND consumer_group = {prefix}2 AND event_id = {prefix}3 LIMIT 1{lock}"
    )
}

fn select_physical_receipt_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "{RECEIPT_SELECT} WHERE consumer_group = {prefix}1 AND source_stream = {prefix}2 AND source_topic = {prefix}3 AND source_partition = {prefix}4 AND source_offset = {prefix}5 LIMIT 2"
    )
}

fn claim_receipt_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    let lease_expires = lease_expires_expression(backend, 2);
    format!(
        "UPDATE social_graph_index_dlq_receipts SET state = 'publishing', publisher_id = {prefix}1, lease_expires_at = {lease_expires}, updated_at = CURRENT_TIMESTAMP WHERE tenant_id = {prefix}3 AND consumer_group = {prefix}4 AND event_id = {prefix}5 AND state = 'reserved'"
    )
}

fn mark_published_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "UPDATE social_graph_index_dlq_receipts SET state = 'published', published_at = COALESCE(published_at, CURRENT_TIMESTAMP), publisher_id = NULL, lease_expires_at = NULL, updated_at = CURRENT_TIMESTAMP WHERE publisher_id = {prefix}1 AND tenant_id = {prefix}2 AND consumer_group = {prefix}3 AND event_id = {prefix}4 AND source_stream = {prefix}5 AND source_topic = {prefix}6 AND source_partition = {prefix}7 AND source_offset = {prefix}8 AND payload = {prefix}9 AND state = 'publishing'"
    )
}

fn mark_acknowledged_sql(backend: DbBackend) -> String {
    let prefix = placeholder_prefix(backend);
    format!(
        "UPDATE social_graph_index_dlq_receipts SET state = 'acknowledged', acknowledged_at = COALESCE(acknowledged_at, CURRENT_TIMESTAMP), updated_at = CURRENT_TIMESTAMP WHERE tenant_id = {prefix}1 AND consumer_group = {prefix}2 AND event_id = {prefix}3 AND source_stream = {prefix}4 AND source_topic = {prefix}5 AND source_partition = {prefix}6 AND source_offset = {prefix}7 AND payload = {prefix}8 AND state IN ('published', 'acknowledged')"
    )
}

fn lease_expires_expression(backend: DbBackend, parameter: usize) -> String {
    let prefix = placeholder_prefix(backend);
    match backend {
        DbBackend::Postgres => {
            format!("CURRENT_TIMESTAMP + ({prefix}{parameter} * INTERVAL '1 second')")
        }
        DbBackend::Sqlite => {
            format!("datetime('now', '+' || {prefix}{parameter} || ' seconds')")
        }
        // INVARIANT: ensure_supported_backend rejects any database backend other than Postgres or Sqlite.
        _ => unreachable!("unsupported database backend was validated"),
    }
}

#[cfg(test)]
mod tests {
    use rustok_events::{ContractEventEnvelope, SocialGraphRelationEvent};
    use rustok_outbox_storage::{OutboxConsumer, OutboxTransport, SysEventsMigration};
    use sea_orm::{Database, TransactionTrait};
    use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};

    use super::*;

    fn identity(tenant_id: Uuid, event_id: Uuid, payload: Vec<u8>) -> SocialGraphIndexDlqIdentity {
        SocialGraphIndexDlqIdentity::new(
            tenant_id,
            event_id,
            "rustok-social-graph-index",
            "rustok",
            "domain",
            1,
            42,
            payload,
        )
        .unwrap()
    }

    async fn sqlite_store() -> (DatabaseConnection, SocialGraphIndexDlqReceiptStore) {
        let (db, store) = standalone_sqlite_store().await;
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        (db, store)
    }

    async fn standalone_sqlite_store() -> (DatabaseConnection, SocialGraphIndexDlqReceiptStore) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE social_graph_index_dlq_receipts (\
                tenant_id TEXT NOT NULL,\
                consumer_group TEXT NOT NULL,\
                event_id TEXT NOT NULL,\
                source_stream TEXT NOT NULL,\
                source_topic TEXT NOT NULL,\
                source_partition INTEGER NOT NULL,\
                source_offset INTEGER NOT NULL,\
                payload BLOB NOT NULL,\
                stable_error_code TEXT NOT NULL,\
                projection_attempt_count INTEGER NOT NULL,\
                state TEXT NOT NULL,\
                publisher_id TEXT,\
                lease_expires_at TEXT,\
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,\
                published_at TEXT,\
                acknowledged_at TEXT,\
                PRIMARY KEY (tenant_id, consumer_group, event_id)\
            );",
        )
        .await
        .unwrap();
        (
            db.clone(),
            SocialGraphIndexDlqReceiptStore::new(
                db,
                std::sync::Arc::new(
                    rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction,
                ),
            ),
        )
    }

    #[tokio::test]
    async fn selected_namespace_admission_never_falls_back_to_predecessor() {
        use crate::index_consumer::SOCIAL_GRAPH_INDEX_CONSUMER_GROUP;
        let (db, store) = standalone_sqlite_store().await;
        // Minimal read-side fixture, not a substitute for the PostgreSQL
        // transition protocol. Model an already bound original namespace.
        db.execute_unprepared(
            "CREATE TABLE social_graph_index_source_routes (
                consumer_group TEXT PRIMARY KEY, route_fingerprint TEXT NOT NULL
             );
             CREATE TABLE social_graph_index_source_admission_changes (
                consumer_group TEXT NOT NULL, generation INTEGER NOT NULL
             );
             CREATE TABLE social_graph_index_source_transitions (
                predecessor_group TEXT PRIMARY KEY, successor_group TEXT NOT NULL
             );",
        )
        .await
        .unwrap();
        let route = "a".repeat(64);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO social_graph_index_source_routes VALUES ($1, $2)",
            vec![
                SOCIAL_GRAPH_INDEX_CONSUMER_GROUP.to_owned().into(),
                route.clone().into(),
            ],
        ))
        .await
        .unwrap();
        let (group, generation) = store.bind_selected_physical_route(&route).await.unwrap();
        assert_eq!(group, SOCIAL_GRAPH_INDEX_CONSUMER_GROUP);
        assert_eq!(generation, 0);

        let successor = format!("{SUCCESSOR_GROUP_PREFIX}{}", Uuid::new_v4().simple());
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO social_graph_index_source_transitions VALUES ($1, $2)",
            vec![group.clone().into(), successor.clone().into()],
        ))
        .await
        .unwrap();
        assert_eq!(store.selected_physical_group().await.unwrap(), successor);
        assert!(matches!(
            store.bind_selected_physical_route(&route).await,
            Err(SocialGraphIndexDlqReceiptError::SuccessorNotActivated)
        ));
        assert!(
            store
                .check_physical_route_admission(&group, &route, generation)
                .await
                .is_err()
        );
    }

    fn relation_envelope() -> ContractEventEnvelope {
        ContractEventEnvelope::new(
            Uuid::from_u128(1),
            None,
            SocialGraphRelationEvent::RelationStateChanged {
                relation_id: Uuid::from_u128(2),
                source_user_id: Uuid::from_u128(3),
                target_user_id: Uuid::from_u128(4),
                relation_kind: "follow".to_string(),
                active: true,
                revision: 1,
            },
        )
        .unwrap()
    }

    async fn publish_source(db: &DatabaseConnection, envelope: &ContractEventEnvelope) {
        let transaction = db.begin().await.unwrap();
        OutboxTransport::new(db.clone())
            .write_contract_to_outbox(&transaction, envelope.clone())
            .await
            .unwrap();
        transaction.commit().await.unwrap();
    }

    async fn register_consumer(db: &DatabaseConnection, event_type: &str) {
        OutboxConsumer::new(db.clone())
            .register_required_event_types("rustok-social-graph-index", &[event_type.to_string()])
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn raw_projection_completion_requires_exact_physical_source_and_bytes() {
        let (db, store) = standalone_sqlite_store().await;
        db.execute_unprepared(
            "CREATE TABLE social_graph_index_source_completions (
                consumer_group TEXT NOT NULL, source_stream TEXT NOT NULL,
                source_topic TEXT NOT NULL, source_partition INTEGER NOT NULL,
                source_offset INTEGER NOT NULL, tenant_id TEXT NOT NULL,
                event_id TEXT NOT NULL, payload_sha256 BLOB NOT NULL,
                PRIMARY KEY (consumer_group, source_stream, source_topic, source_partition, source_offset)
            )",
        ).await.unwrap();
        let original = identity(Uuid::new_v4(), Uuid::new_v4(), vec![1, 2, 3]);
        let transaction = db.begin().await.unwrap();
        SocialGraphIndexDlqReceiptStore::record_projection_completion(&transaction, &original)
            .await
            .unwrap();
        transaction.commit().await.unwrap();

        let found = store
            .find_raw_projection_completion(
                &original.consumer_group,
                &original.source_stream,
                &original.source_topic,
                original.source_partition,
                original.source_offset,
                &original.payload,
            )
            .await
            .unwrap();
        assert_eq!(found, Some(original.clone()));
        assert!(
            store
                .find_raw_projection_completion(
                    &original.consumer_group,
                    &original.source_stream,
                    &original.source_topic,
                    original.source_partition,
                    original.source_offset + 1,
                    &original.payload,
                )
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            store
                .find_raw_projection_completion(
                    &original.consumer_group,
                    &original.source_stream,
                    &original.source_topic,
                    original.source_partition,
                    original.source_offset,
                    &[1, 2, 4],
                )
                .await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)
        ));

        // SQLite deliberately permits injecting a contradictory owner decision;
        // the production PostgreSQL fence prevents this state.
        store
            .reserve_and_claim(
                &original,
                "fixture.poison",
                1,
                Uuid::new_v4(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        assert!(matches!(
            store
                .find_raw_projection_completion(
                    &original.consumer_group,
                    &original.source_stream,
                    &original.source_topic,
                    original.source_partition,
                    original.source_offset,
                    &original.payload,
                )
                .await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)
        ));
    }

    #[test]
    fn identity_rejects_missing_partition_and_payload() {
        let tenant_id = Uuid::new_v4();
        let event_id = Uuid::new_v4();
        assert!(
            SocialGraphIndexDlqIdentity::new(
                tenant_id,
                event_id,
                "group",
                "stream",
                "topic",
                0,
                1,
                vec![1],
            )
            .is_err()
        );
        assert!(
            SocialGraphIndexDlqIdentity::new(
                tenant_id,
                event_id,
                "group",
                "stream",
                "topic",
                1,
                1,
                Vec::new(),
            )
            .is_err()
        );
    }

    #[test]
    fn receipt_states_are_closed() {
        assert_eq!(
            SocialGraphIndexDlqReceiptState::parse("published").unwrap(),
            SocialGraphIndexDlqReceiptState::Published
        );
        assert!(SocialGraphIndexDlqReceiptState::parse("unknown").is_err());
    }

    #[tokio::test]
    async fn physical_recovery_requires_exact_bytes_and_a_single_owner() {
        let (_db, store) = standalone_sqlite_store().await;
        let original = identity(Uuid::new_v4(), Uuid::new_v4(), vec![0xff, 0x01]);
        let publisher = Uuid::new_v4();
        assert_eq!(
            store
                .reserve_and_claim(
                    &original,
                    "fixture.poison",
                    1,
                    publisher,
                    Duration::from_secs(30)
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::Claimed,
        );
        let recovered = store
            .find_by_physical_source(
                &original.consumer_group,
                "rustok",
                "domain",
                1,
                42,
                &original.payload,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(recovered.identity, original);
        assert_eq!(
            recovered.receipt.state,
            SocialGraphIndexDlqReceiptState::Publishing
        );
        assert!(!recovered.publishing_expired);
        assert!(matches!(
            store
                .find_by_physical_source(
                    &original.consumer_group,
                    "rustok",
                    "domain",
                    1,
                    42,
                    &[0xff]
                )
                .await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict),
        ));
        assert!(
            store
                .find_by_physical_source("other-group", "rustok", "domain", 1, 42, &[])
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .find_by_physical_source(&original.consumer_group, "rustok", "domain", 1, 43, &[])
                .await
                .unwrap()
                .is_none()
        );
        store.mark_published(&original, publisher).await.unwrap();
        let recovered = store
            .find_by_physical_source(
                &original.consumer_group,
                "rustok",
                "domain",
                1,
                42,
                &original.payload,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            recovered.receipt.state,
            SocialGraphIndexDlqReceiptState::Published
        );

        let other = identity(Uuid::new_v4(), Uuid::new_v4(), original.payload.clone());
        store
            .reserve_and_claim(
                &other,
                "fixture.poison",
                1,
                Uuid::new_v4(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        assert!(matches!(
            store
                .find_by_physical_source(
                    &original.consumer_group,
                    "rustok",
                    "domain",
                    1,
                    42,
                    &original.payload
                )
                .await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict),
        ));
    }

    #[tokio::test]
    async fn terminal_receipt_identities_are_keyset_paginated_and_state_scoped() {
        let (db, store) = sqlite_store().await;
        let tenant_a = Uuid::from_u128(10);
        let tenant_b = Uuid::from_u128(20);
        let event_a = Uuid::from_u128(101);
        let event_b = Uuid::from_u128(102);
        let event_c = Uuid::from_u128(103);
        db.execute_unprepared(&format!(
            "INSERT INTO social_graph_index_dlq_receipts              (tenant_id, consumer_group, event_id, source_stream, source_topic, source_partition, source_offset, payload, stable_error_code, projection_attempt_count, state, published_at)              VALUES              ('{tenant_a}', 'rustok-social-graph-index', '{event_a}', 'rustok', 'domain', 1, 1, X'01', 'poison', 1, 'published', CURRENT_TIMESTAMP),              ('{tenant_a}', 'rustok-social-graph-index', '{event_b}', 'rustok', 'domain', 1, 2, X'02', 'poison', 1, 'acknowledged', CURRENT_TIMESTAMP),              ('{tenant_b}', 'rustok-social-graph-index', '{event_c}', 'rustok', 'domain', 1, 3, X'03', 'poison', 1, 'reserved', NULL)"
        ))
        .await
        .expect("insert terminal and non-terminal receipts");

        let first = store
            .terminal_identities_after("rustok-social-graph-index", None, 1)
            .await
            .expect("first terminal receipt page");
        assert_eq!(first, vec![(tenant_a, event_a)]);
        let second = store
            .terminal_identities_after("rustok-social-graph-index", first.last().copied(), 2)
            .await
            .expect("second terminal receipt page");
        assert_eq!(second, vec![(tenant_a, event_b)]);
        assert!(
            store
                .terminal_identities_after("other-consumer", None, 10)
                .await
                .expect("other consumer has no terminal receipts")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn standalone_dlq_publication_preserves_terminal_receipt_without_outbox() {
        let (db, store) = standalone_sqlite_store().await;
        let envelope = relation_envelope();
        let identity = identity(envelope.tenant_id(), envelope.id(), vec![1, 2, 3]);
        let publisher_id = Uuid::new_v4();
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    1,
                    publisher_id,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::Claimed
        );
        assert!(matches!(
            store.mark_published(&identity, Uuid::new_v4()).await,
            Err(SocialGraphIndexDlqReceiptError::ClaimLost)
        ));
        store.mark_published(&identity, publisher_id).await.unwrap();
        let restarted = SocialGraphIndexDlqReceiptStore::new(
            db.clone(),
            std::sync::Arc::new(rustok_iggy_connector::migrations::NativeConsumerPoisonTransaction),
        );
        assert_eq!(
            restarted.find(&identity).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Published
        );
        assert!(
            !SchemaManager::new(&db)
                .has_table("sys_events")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn receipt_claim_publish_and_acknowledge_are_idempotent() {
        let (db, store) = sqlite_store().await;
        let envelope = relation_envelope();
        publish_source(&db, &envelope).await;
        register_consumer(&db, envelope.event_type()).await;
        let identity = identity(envelope.tenant_id(), envelope.id(), vec![1, 2, 3]);
        let first_publisher = Uuid::new_v4();
        let second_publisher = Uuid::new_v4();
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    3,
                    first_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::Claimed
        );
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    3,
                    second_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::Busy
        );
        store
            .mark_published_and_acknowledge_outbox(
                &identity,
                first_publisher,
                &envelope,
                "rustok-social-graph-index",
            )
            .await
            .unwrap();
        let ack_count = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap();
        assert_eq!(ack_count, 1);
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    3,
                    second_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::AlreadyPublished
        );
        store.mark_acknowledged(&identity).await.unwrap();
        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    3,
                    second_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::AlreadyAcknowledged
        );
    }

    #[tokio::test]
    async fn expired_publishing_claim_requires_reconciliation_without_reclaim() {
        let (db, store) = sqlite_store().await;
        let envelope = relation_envelope();
        let identity = identity(envelope.tenant_id(), envelope.id(), vec![7, 8, 9]);
        let original_publisher = Uuid::new_v4();
        let replacement_publisher = Uuid::new_v4();

        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    1,
                    original_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::Claimed
        );

        let backend = db.get_database_backend();
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "UPDATE social_graph_index_dlq_receipts \
             SET lease_expires_at = datetime('now', '-1 seconds') \
             WHERE tenant_id = ?1 AND consumer_group = ?2 AND event_id = ?3",
            receipt_key_values(&identity, backend),
        ))
        .await
        .unwrap();

        assert_eq!(
            store
                .reserve_and_claim(
                    &identity,
                    "social_graph.index.envelope_invalid",
                    1,
                    replacement_publisher,
                    Duration::from_secs(30),
                )
                .await
                .unwrap(),
            SocialGraphIndexDlqPublishClaim::ReconciliationRequired,
            "an expired ambiguous send must never authorize another publication"
        );
        assert_eq!(
            store.find(&identity).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Publishing
        );
        assert!(matches!(
            store.mark_published(&identity, replacement_publisher).await,
            Err(SocialGraphIndexDlqReceiptError::ClaimLost)
        ));

        store
            .mark_published(&identity, original_publisher)
            .await
            .expect("the original publisher may settle its still-fenced claim");
    }

    #[tokio::test]
    async fn published_receipt_and_outbox_ack_roll_back_together() {
        let (db, store) = sqlite_store().await;
        let envelope = relation_envelope();
        publish_source(&db, &envelope).await;
        let identity = identity(envelope.tenant_id(), envelope.id(), vec![4, 5, 6]);
        let publisher = Uuid::new_v4();
        store
            .reserve_and_claim(
                &identity,
                "social_graph.index.envelope_invalid",
                1,
                publisher,
                Duration::from_secs(30),
            )
            .await
            .unwrap();

        assert!(
            store
                .mark_published_and_acknowledge_outbox(
                    &identity,
                    publisher,
                    &envelope,
                    "rustok-social-graph-index",
                )
                .await
                .is_err(),
            "missing consumer registration must abort terminal settlement"
        );
        assert_eq!(
            store.find(&identity).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Publishing,
            "the receipt update must roll back with a rejected Outbox ACK"
        );

        register_consumer(&db, envelope.event_type()).await;
        store
            .mark_published_and_acknowledge_outbox(
                &identity,
                publisher,
                &envelope,
                "rustok-social-graph-index",
            )
            .await
            .unwrap();
        assert_eq!(
            store.find(&identity).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Published
        );
        let ack_count = db
            .query_one_raw(Statement::from_string(
                db.get_database_backend(),
                "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap();
        assert_eq!(ack_count, 1);
    }

    #[tokio::test]
    async fn receipt_acknowledgement_cannot_change_a_conflicting_physical_source() {
        let (_, store) = standalone_sqlite_store().await;
        let original = identity(Uuid::new_v4(), Uuid::new_v4(), vec![1, 2, 3]);
        let publisher = Uuid::new_v4();
        store
            .reserve_and_claim(
                &original,
                "fixture.poison",
                1,
                publisher,
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        let mut conflicting = original.clone();
        conflicting.payload = vec![9];
        assert!(matches!(
            store.mark_published(&conflicting, publisher).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict),
        ));
        assert_eq!(
            store.find(&original).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Publishing
        );
        store.mark_published(&original, publisher).await.unwrap();
        assert!(matches!(
            store.mark_acknowledged(&conflicting).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict),
        ));
        assert_eq!(
            store.find(&original).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Published
        );
        store.mark_acknowledged(&original).await.unwrap();
        assert_eq!(
            store.find(&original).await.unwrap().unwrap().state,
            SocialGraphIndexDlqReceiptState::Acknowledged
        );
    }

    #[tokio::test]
    async fn receipt_rejects_same_key_with_different_source_bytes() {
        let (_, store) = sqlite_store().await;
        let tenant_id = Uuid::new_v4();
        let event_id = Uuid::new_v4();
        let original = identity(tenant_id, event_id, vec![1, 2, 3]);
        store
            .reserve_and_claim(
                &original,
                "social_graph.index.envelope_invalid",
                1,
                Uuid::new_v4(),
                Duration::from_secs(30),
            )
            .await
            .unwrap();
        let conflicting = identity(tenant_id, event_id, vec![9, 9, 9]);
        assert!(matches!(
            store.find(&conflicting).await,
            Err(SocialGraphIndexDlqReceiptError::IdentityConflict)
        ));
    }
}

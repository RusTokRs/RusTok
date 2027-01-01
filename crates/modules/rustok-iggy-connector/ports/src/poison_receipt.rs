//! Durable neutral poison receipt identity and selected runtime contract.
use std::time::Duration;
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
    pub fn parse(value: &str) -> Result<Self, ConsumerPoisonReceiptError> {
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
#[derive(Clone, PartialEq, Eq)]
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
    pub identity: ConsumerPoisonIdentity,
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

impl std::fmt::Debug for ConsumerPoisonIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsumerPoisonIdentity")
            .field("delivery_id", &self.delivery_id)
            .field("consumer_group", &self.consumer_group)
            .field("source_stream", &self.source_stream)
            .field("source_topic", &self.source_topic)
            .field("source_partition", &self.source_partition)
            .field("source_offset", &self.source_offset)
            .field("payload_len", &self.payload.len())
            .finish()
    }
}

impl ConsumerPoisonReceipt {
    pub fn validate(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        if &self.identity != identity
            || (self.publication_id != identity.publication_id()
                && self.publication_id != identity.delivery_id())
        {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        validate_identity_part("stable_error_code", &self.stable_error_code)?;
        if self.first_delivery_attempt_count == 0 {
            return Err(ConsumerPoisonReceiptError::InvalidIdentity {
                field: "first_delivery_attempt_count",
                reason: "must be positive",
            });
        }
        Ok(())
    }
}

/// A lookup proof includes the exact requested identity even when no row exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerPoisonLookupProjection {
    pub identity: ConsumerPoisonIdentity,
    pub receipt: Option<ConsumerPoisonReceipt>,
}

impl ConsumerPoisonLookupProjection {
    pub fn into_selected(
        self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<Option<ConsumerPoisonReceipt>, ConsumerPoisonReceiptError> {
        if &self.identity != identity {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        if let Some(receipt) = &self.receipt {
            receipt.validate(identity)?;
        }
        Ok(self.receipt)
    }
}

/// Receipt proof for a claim attempt. Only a matching newly claimed
/// publishing receipt authorizes the caller to send to the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerPoisonClaimProjection {
    pub claim: ConsumerPoisonPublishClaim,
    pub receipt: ConsumerPoisonReceipt,
    pub publisher_id: Uuid,
}

impl ConsumerPoisonClaimProjection {
    pub fn validate(
        &self,
        identity: &ConsumerPoisonIdentity,
        publisher_id: Uuid,
    ) -> Result<(), ConsumerPoisonReceiptError> {
        self.receipt.validate(identity)?;
        if publisher_id.is_nil() || self.publisher_id != publisher_id {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        use ConsumerPoisonPublishClaim as Claim;
        use ConsumerPoisonReceiptState as State;
        let valid = match self.claim {
            Claim::Claimed => {
                self.receipt.state == State::Publishing
                    && self.receipt.publication_id == identity.publication_id()
            }
            Claim::Busy => matches!(self.receipt.state, State::Reserved | State::Publishing),
            Claim::ReconciliationRequired => self.receipt.state == State::Publishing,
            Claim::AlreadyPublished => self.receipt.state == State::Published,
            Claim::AlreadyAcknowledged => self.receipt.state == State::Acknowledged,
        };
        if !valid {
            return Err(ConsumerPoisonReceiptError::IdentityConflict);
        }
        Ok(())
    }
}

/// An owner-specific decision check, run on the reservation transaction after
/// the shared physical-source fence and before any neutral receipt row locks.
/// Implementations may only read their own durable decision state and return
/// the exact admitted identity. A substituted admission cannot authorize reservation.
#[async_trait::async_trait]
pub trait ConsumerPoisonClaimGuard<Transaction: Sync>: Send + Sync {
    async fn check(
        &self,
        transaction: &Transaction,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<ConsumerPoisonIdentity, ConsumerPoisonReceiptError>;
}

pub type SharedConsumerPoisonClaimGuard<Transaction> =
    std::sync::Arc<dyn ConsumerPoisonClaimGuard<Transaction>>;

/// Selected, durable connector receipt authority. None of these operations
/// publish a broker message or acknowledge the physical source cursor.
/// The owner must serialize reservation and the owner decision guard in the
/// same transaction. Expiry alone never authorizes a second external send.
#[async_trait::async_trait]
pub trait ConsumerPoisonReceiptPort: Send + Sync {
    async fn find(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<ConsumerPoisonLookupProjection, ConsumerPoisonReceiptError>;
    async fn reserve_and_claim(
        &self,
        identity: &ConsumerPoisonIdentity,
        stable_error_code: &str,
        observed_delivery_attempt_count: u32,
        publisher_id: Uuid,
        lease_duration: Duration,
    ) -> Result<ConsumerPoisonClaimProjection, ConsumerPoisonReceiptError>;
    async fn mark_published(
        &self,
        identity: &ConsumerPoisonIdentity,
        publisher_id: Uuid,
    ) -> Result<(), ConsumerPoisonReceiptError>;
    async fn mark_acknowledged(
        &self,
        identity: &ConsumerPoisonIdentity,
    ) -> Result<(), ConsumerPoisonReceiptError>;
}

pub type SharedConsumerPoisonReceiptPort = std::sync::Arc<dyn ConsumerPoisonReceiptPort>;
pub fn validate_identity_part(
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

pub fn validate_lease_duration(
    lease_duration: Duration,
) -> Result<u64, ConsumerPoisonReceiptError> {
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

pub fn source_offset_i64(offset: u64) -> Result<i64, ConsumerPoisonReceiptError> {
    i64::try_from(offset).map_err(|_| ConsumerPoisonReceiptError::InvalidIdentity {
        field: "source_offset",
        reason: "exceeds the durable receipt range",
    })
}

/// Stable broker message identity for a new neutral poison publication.
/// The physical delivery ID remains unchanged; independent groups must not
/// share the broker's duplicate-suppression identity.
pub fn consumer_poison_publication_id(delivery_id: Uuid, consumer_group: &str) -> Uuid {
    let name = format!("rustok.iggy.consumer_poison.dlq:{consumer_group}");
    Uuid::new_v5(&delivery_id, name.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claim_proof_binds_source_bytes_group_publisher_and_state() {
        let source = ConsumerPoisonIdentity::new(
            Uuid::from_u128(1),
            "group",
            "stream",
            "topic",
            1,
            9,
            vec![0xff],
        )
        .unwrap();
        let publisher_id = Uuid::from_u128(2);
        let proof = ConsumerPoisonClaimProjection {
            claim: ConsumerPoisonPublishClaim::Claimed,
            publisher_id,
            receipt: ConsumerPoisonReceipt {
                identity: source.clone(),
                state: ConsumerPoisonReceiptState::Publishing,
                publication_id: source.publication_id(),
                stable_error_code: "fixture.decode".into(),
                first_delivery_attempt_count: 1,
            },
        };
        proof.validate(&source, publisher_id).unwrap();
        let absent = ConsumerPoisonLookupProjection {
            identity: source.clone(),
            receipt: None,
        };
        assert!(absent.clone().into_selected(&source).unwrap().is_none());
        assert!(proof.validate(&source, Uuid::from_u128(3)).is_err());
        let changed = ConsumerPoisonIdentity::new(
            source.delivery_id(),
            "group",
            "stream",
            "topic",
            1,
            9,
            vec![0xfe],
        )
        .unwrap();
        assert!(proof.validate(&changed, publisher_id).is_err());
        assert!(absent.into_selected(&changed).is_err());
        let mut wrong = proof.clone();
        wrong.receipt.state = ConsumerPoisonReceiptState::Published;
        assert!(wrong.validate(&source, publisher_id).is_err());
        wrong.claim = ConsumerPoisonPublishClaim::AlreadyPublished;
        wrong.receipt.publication_id = source.delivery_id(); // historical ID is not a new send
        wrong.validate(&source, publisher_id).unwrap();
        wrong.receipt.first_delivery_attempt_count = 0;
        assert!(wrong.validate(&source, publisher_id).is_err());
    }
}

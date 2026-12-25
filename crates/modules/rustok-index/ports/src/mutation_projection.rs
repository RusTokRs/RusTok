//! Index-owned portable mutation delivery and leased native transaction contract.
use crate::{
    DomainError, FieldName, IndexMutation, IndexSchema, LinkName, SchemaFingerprint,
    SchemaIdentity, SchemaRef, SchemaVersion,
};
use async_trait::async_trait;
use std::sync::Arc;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SchemaRegistryError {
    #[error(transparent)]
    InvalidSchema(#[from] DomainError),

    #[error("schema registration batch must not be empty")]
    EmptyRegistrationBatch,

    #[error("schema batch contains duplicate reference: {0}")]
    DuplicateBatchReference(SchemaRef),

    #[error(
        "schema {reference} already exists with fingerprint {existing}; incoming fingerprint is {incoming}"
    )]
    VersionConflict {
        reference: SchemaRef,
        existing: SchemaFingerprint,
        incoming: SchemaFingerprint,
    },

    #[error(
        "schema version must increase for {identity}: latest is {latest:?}, attempted {attempted:?}"
    )]
    NonMonotonicVersion {
        identity: SchemaIdentity,
        latest: SchemaVersion,
        attempted: SchemaVersion,
    },

    #[error("schema {source_schema} link {link} targets unknown schema {target}")]
    UnknownTargetSchema {
        source_schema: SchemaRef,
        link: LinkName,
        target: SchemaRef,
    },

    #[error("schema {source_schema} link {link} targets unknown field {field} on {target}")]
    UnknownTargetField {
        source_schema: SchemaRef,
        link: LinkName,
        target: SchemaRef,
        field: FieldName,
    },

    #[error(
        "schema {source_schema} link {link} joins incompatible fields {source_field} and {target_field}"
    )]
    LinkFieldTypeMismatch {
        source_schema: SchemaRef,
        link: LinkName,
        source_field: FieldName,
        target_field: FieldName,
    },

    #[error("schema is not registered: {0}")]
    SchemaNotFound(SchemaRef),

    #[error("no registered link path exists from {from} to {to}")]
    LinkPathNotFound { from: SchemaRef, to: SchemaRef },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RecordValidationError {
    #[error("schema is not registered: {0}")]
    SchemaNotFound(SchemaRef),
    #[error("record tenant id must not be nil")]
    NilTenantId,
    #[error("record entity id must not be nil")]
    NilEntityId,
    #[error("schema {0} requires a locale")]
    LocaleRequired(SchemaRef),
    #[error("schema {0} does not permit a locale")]
    LocaleForbidden(SchemaRef),
    #[error("record source version must be greater than zero")]
    ZeroSourceVersion,
    #[error("record contains unknown field {field} for schema {schema}")]
    UnknownField { schema: SchemaRef, field: FieldName },
    #[error("record is missing required field {field} for schema {schema}")]
    MissingRequiredField { schema: SchemaRef, field: FieldName },
    #[error("field {field} for schema {schema} contains an invalid value shape or type")]
    InvalidFieldValue { schema: SchemaRef, field: FieldName },
    #[error("record contains duplicate link {link} for schema {schema}")]
    DuplicateLink { schema: SchemaRef, link: LinkName },
    #[error("record contains unknown link {link} for schema {schema}")]
    UnknownLink { schema: SchemaRef, link: LinkName },
    #[error("single-cardinality link {link} for schema {schema} has multiple targets")]
    LinkCardinalityExceeded { schema: SchemaRef, link: LinkName },
    #[error("link {link} for schema {schema} targets {actual} instead of {expected}")]
    LinkTargetSchemaMismatch {
        schema: SchemaRef,
        link: LinkName,
        expected: SchemaRef,
        actual: SchemaRef,
    },
    #[error("link {link} for schema {schema} contains duplicate target {target}")]
    DuplicateLinkTarget {
        schema: SchemaRef,
        link: LinkName,
        target: String,
    },
    #[error("link {link} target locale is invalid for schema {target_schema}")]
    InvalidLinkTargetLocale {
        link: LinkName,
        target_schema: SchemaRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SchemaRegistrationError {
    #[error("schema registration tenant id must not be nil")]
    NilTenantId,
    #[error("invalid Index schema registration contract: {0}")]
    InvalidSchema(String),
    #[error("schema {reference} is already registered with another contract")]
    VersionConflict { reference: SchemaRef },
    #[error(
        "schema version must increase for {identity}: latest is {latest:?}, attempted {attempted:?}"
    )]
    NonMonotonicVersion {
        identity: SchemaIdentity,
        latest: SchemaVersion,
        attempted: SchemaVersion,
    },
    #[error("schema is retired and cannot be registered again: {0}")]
    SchemaRetired(SchemaRef),
    #[error("schema registration storage operation failed")]
    Storage(String),
}

pub const MAX_MUTATION_SOURCE_NAME_BYTES: usize = 128;
pub const MAX_MUTATION_DELIVERY_ID_BYTES: usize = 191;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutationDelivery {
    source_name: String,
    delivery_id: String,
    mutation: IndexMutation,
}

impl MutationDelivery {
    pub fn new(
        source_name: impl Into<String>,
        delivery_id: impl Into<String>,
        mutation: IndexMutation,
    ) -> Result<Self, MutationStorageError> {
        let source_name = source_name.into();
        let delivery_id = delivery_id.into();
        validate_mutation_delivery_part(
            "source name",
            &source_name,
            MAX_MUTATION_SOURCE_NAME_BYTES,
        )?;
        validate_mutation_delivery_part(
            "delivery id",
            &delivery_id,
            MAX_MUTATION_DELIVERY_ID_BYTES,
        )?;
        Ok(Self {
            source_name,
            delivery_id,
            mutation,
        })
    }

    pub fn from_event(
        source_name: impl Into<String>,
        mutation: IndexMutation,
    ) -> Result<Self, MutationStorageError> {
        let delivery_id = mutation.event_id().to_string();
        Self::new(source_name, delivery_id, mutation)
    }

    pub fn source_name(&self) -> &str {
        &self.source_name
    }

    pub fn delivery_id(&self) -> &str {
        &self.delivery_id
    }

    pub fn mutation(&self) -> &IndexMutation {
        &self.mutation
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationApplyOutcome {
    Applied {
        source_version: u64,
    },
    Duplicate {
        source_version: u64,
    },
    StaleIgnored {
        incoming_source_version: u64,
        current_source_version: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MutationStorageError {
    #[error(transparent)]
    Validation(#[from] RecordValidationError),
    #[error("invalid mutation delivery {field}: {reason}")]
    InvalidDelivery {
        field: &'static str,
        reason: &'static str,
    },
    #[error("mutation delivery identity was reused for a different payload")]
    DeliveryConflict,
    #[error("source published different Index content at the same revision")]
    SourceRevisionConflict,
    #[error("durable Index job no longer owns the mutation lease")]
    JobLeaseLost,
    #[error("mutation delivery is already in non-terminal state {state}")]
    DeliveryInProgress { state: String },
    #[error("mutation delivery was rejected previously")]
    DeliveryRejected,
    #[error("stored source version is invalid: {value}")]
    InvalidStoredSourceVersion { value: String },
    #[error("source version {source_version} exceeds the SQLite contract-test range")]
    SqliteSourceVersionOutOfRange { source_version: u64 },
    #[error("mutation payload serialization failed: {0}")]
    Serialization(String),
    #[error("mutation storage operation failed")]
    Storage(String),
    #[error("mutation lost entity-key serialization")]
    ConcurrentMutationConflict,
    #[error("mutation inbox completion lost ownership")]
    InboxCompletionLost,
}

pub fn validate_mutation_delivery_part(
    field: &'static str,
    value: &str,
    max_bytes: usize,
) -> Result<(), MutationStorageError> {
    if value.is_empty() {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "must not be empty",
        });
    }
    if value.trim() != value {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "must not contain leading or trailing whitespace",
        });
    }
    if value.len() > max_bytes {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "exceeds the storage limit",
        });
    }
    if value.chars().any(char::is_control) {
        return Err(MutationStorageError::InvalidDelivery {
            field,
            reason: "must not contain control characters",
        });
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IndexProjectionFactoryError {
    #[error(transparent)]
    Registry(#[from] SchemaRegistryError),
    #[error(transparent)]
    Storage(#[from] MutationStorageError),
}

/// Selected owner projector for one published schema and replay source.
/// The caller supplies its native transaction for atomic cross-owner effects;
/// the Index implementation owns schema validation, mutation and inbox storage.
#[async_trait]
pub trait IndexMutationProjectionPort<T: Sync>: Send + Sync {
    async fn register_tenant_schema(&self, tenant_id: Uuid) -> Result<(), SchemaRegistrationError>;
    async fn apply(
        &self,
        delivery: &MutationDelivery,
    ) -> Result<MutationApplyOutcome, MutationStorageError>;
    async fn apply_on(
        &self,
        transaction: &T,
        delivery: &MutationDelivery,
    ) -> Result<MutationApplyOutcome, MutationStorageError>;
    async fn has_terminal_delivery(
        &self,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError>;
    async fn has_terminal_delivery_on(
        &self,
        transaction: &T,
        delivery: &MutationDelivery,
    ) -> Result<bool, MutationStorageError>;
    async fn terminal_delivery_identities_after(
        &self,
        after: Option<(Uuid, String)>,
        limit: usize,
    ) -> Result<Vec<(Uuid, String)>, MutationStorageError>;
}

/// Native provider factory selected by the host's typed module registry.
pub type IndexMutationProjectionFactoryFn<C, T> =
    fn(
        C,
        IndexSchema,
        String,
    ) -> Result<Arc<dyn IndexMutationProjectionPort<T>>, IndexProjectionFactoryError>;
pub struct IndexMutationProjectionFactory<C, T: Sync>(pub IndexMutationProjectionFactoryFn<C, T>);
impl<C, T: Sync> Clone for IndexMutationProjectionFactory<C, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<C, T: Sync> Copy for IndexMutationProjectionFactory<C, T> {}

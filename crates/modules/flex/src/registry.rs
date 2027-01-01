//! Field-definition routing by `entity_type` for Flex APIs.
//! Registry is generic and does not depend on concrete domain modules.

use std::{collections::HashMap, sync::Arc};

use async_trait::async_trait;
use sea_orm::{DatabaseConnection, DatabaseTransaction, TransactionTrait};
use serde_json::Value as JsonValue;
use uuid::Uuid;

use rustok_core::field_schema::{
    FieldDefinition, FieldType, FlexError, ValidationRule, is_valid_field_key,
    validate_definition_evolution, validate_definition_shape,
};
use rustok_events::{DomainEvent, EventEnvelope};

pub use flex_ports::{FieldDefinitionView, FieldDefinitionViewSource};
pub use rustok_api::impl_field_definition_source;
pub use rustok_core::field_schema::{
    FieldDefinitionError, FieldDefinitionSource, field_definition_from_source,
};

pub use flex_ports::{CreateFieldDefinitionCommand, UpdateFieldDefinitionCommand};

/// Validate the same portable definition used by the runtime before any row is written.
pub fn validate_attached_definition_create(
    input: &CreateFieldDefinitionCommand,
) -> Result<(), FlexError> {
    validate_field_definition_key(&input.field_key)?;
    validate_definition_shape(&FieldDefinition {
        field_key: input.field_key.clone(),
        field_type: input.field_type,
        label: input.label.clone(),
        description: input.description.clone(),
        is_localized: input.is_localized,
        is_required: input.is_required,
        default_value: input.default_value.clone(),
        validation: input.validation.clone(),
        position: input.position.unwrap_or(0),
        is_active: true,
    })
}

/// Validate the complete candidate under the same lock used for its mutation.
pub fn validate_attached_definition_update(
    source: &impl FieldDefinitionSource,
    input: &UpdateFieldDefinitionCommand,
) -> Result<(), FlexError> {
    if input.verify_existing_values {
        return Err(FlexError::InvalidFieldKey(
            "selected owner has no complete stored-value verification provider".into(),
        ));
    }
    let (before, after) = attached_definition_update_candidate(source, input)?;
    validate_definition_evolution(&before, &after)
}

pub(crate) fn attached_definition_update_candidate(
    source: &impl FieldDefinitionSource,
    input: &UpdateFieldDefinitionCommand,
) -> Result<(FieldDefinition, FieldDefinition), FlexError> {
    let before =
        rustok_core::field_schema::decode_field_definition_for_repair(source).map_err(|error| {
            FlexError::Database(format!("invalid persisted field definition: {error}"))
        })?;
    let mut after = before.clone();
    if let Some(value) = &input.label {
        after.label = value.clone();
    }
    if let Some(value) = &input.description {
        after.description = Some(value.clone());
    }
    if let Some(value) = input.is_localized {
        after.is_localized = value;
    }
    if let Some(value) = input.is_required {
        after.is_required = value;
    }
    if let Some(value) = &input.default_value {
        after.default_value = Some(value.clone());
    }
    if let Some(value) = &input.validation {
        after.validation = Some(value.clone());
    }
    if let Some(value) = input.position {
        after.position = value;
    }
    if let Some(value) = input.is_active {
        after.is_active = value;
    }
    Ok((before, after))
}

/// Persist the exact owner event inside the admitted schema mutation transaction.
pub async fn persist_field_definition_event(
    events: &dyn rustok_core::events::TransactionalEventWriter,
    transaction: &DatabaseTransaction,
    event: EventEnvelope,
) -> Result<(), FlexError> {
    let event_type = event.event_type.clone();
    events
        .write_event(transaction, event)
        .await
        .map_err(|error| {
            tracing::error!(%error, event_type, "Failed to persist field-definition event");
            FlexError::Database(format!("failed to persist field-definition event: {error}"))
        })
}

/// Validate a field key before an adapter opens a transaction or queries state.
///
/// The key format rule belongs to Flex. Adapters delegate here so an invalid key
/// is rejected without acquiring a database transaction.
pub fn validate_field_definition_key(field_key: &str) -> Result<(), FlexError> {
    if is_valid_field_key(field_key) {
        Ok(())
    } else {
        Err(FlexError::InvalidFieldKey(field_key.to_string()))
    }
}

/// Bound retained inactive definitions as well as the reordering/control plane.
pub use flex_ports::MAX_TOTAL_ATTACHED_FIELDS;

/// Validate the shape of a reorder request before an adapter loads owner state.
/// The supplied identifiers must be unique and bounded.
pub fn validate_field_definition_reorder_request(ids: &[Uuid]) -> Result<(), FlexError> {
    if ids.len() > MAX_TOTAL_ATTACHED_FIELDS {
        return Err(FlexError::InvalidFieldKey(format!(
            "field-definition reorder exceeds {MAX_TOTAL_ATTACHED_FIELDS} ids"
        )));
    }
    let unique = ids
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    if unique.len() == ids.len() {
        Ok(())
    } else {
        Err(FlexError::InvalidFieldKey(
            "field-definition reorder contains duplicate ids".to_string(),
        ))
    }
}

/// Validate that a reorder request addresses every scoped definition exactly once.
///
/// `existing_ids` is the locked, tenant-scoped definition set. A missing
/// identifier is reported as [`FlexError::NotFound`]; a partial or foreign list
/// cannot produce a total order and is rejected as a malformed request.
pub fn validate_field_definition_reorder_coverage(
    ids: &[Uuid],
    existing_ids: &std::collections::HashSet<Uuid>,
) -> Result<(), FlexError> {
    let requested = ids
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    if let Some(missing_id) = requested.difference(existing_ids).next() {
        return Err(FlexError::NotFound(*missing_id));
    }
    if requested == *existing_ids {
        Ok(())
    } else {
        Err(FlexError::InvalidFieldKey(
            "field-definition reorder must include every definition exactly once".to_string(),
        ))
    }
}

/// Validate owner-owned create guardrails for attached field definitions.
pub fn validate_field_definition_create(
    entity_type: &str,
    field_key: &str,
    has_duplicate_key: bool,
    active_count: u64,
    max_fields: usize,
) -> Result<(), FlexError> {
    if !is_valid_field_key(field_key) {
        return Err(FlexError::InvalidFieldKey(field_key.to_string()));
    }

    if has_duplicate_key {
        return Err(FlexError::DuplicateFieldKey(field_key.to_string()));
    }

    validate_field_definition_capacity(entity_type, active_count, max_fields)
}

/// Existing over-limit data must be reported, never silently truncated.
pub fn validate_field_definition_total_read(
    entity_type: &str,
    count: usize,
) -> Result<(), FlexError> {
    if count > MAX_TOTAL_ATTACHED_FIELDS {
        return Err(FlexError::TooManyFields {
            entity_type: entity_type.to_owned(),
            max: MAX_TOTAL_ATTACHED_FIELDS,
        });
    }
    Ok(())
}

/// A create and a transition from inactive to active consume the same capacity.
/// The caller holds the definition generation fence while counting and writing.
pub fn validate_field_definition_capacity(
    entity_type: &str,
    active_count: u64,
    max_fields: usize,
) -> Result<(), FlexError> {
    if active_count >= max_fields as u64 {
        return Err(FlexError::TooManyFields {
            entity_type: entity_type.to_string(),
            max: max_fields,
        });
    }

    Ok(())
}

/// Strictly advance the persisted definition timestamp at database microsecond precision.
pub fn next_field_definition_timestamp(
    previous: chrono::DateTime<chrono::FixedOffset>,
) -> Result<chrono::DateTime<chrono::FixedOffset>, FlexError> {
    let next = previous
        .timestamp_micros()
        .checked_add(1)
        .ok_or_else(|| FlexError::Database("Flex definition timestamp exhausted".into()))?;
    let micros = next.max(chrono::Utc::now().timestamp_micros());
    chrono::DateTime::<chrono::Utc>::from_timestamp_micros(micros)
        .map(|time| time.fixed_offset())
        .ok_or_else(|| FlexError::Database("Flex definition timestamp exhausted".into()))
}

/// Resolve explicit position or append after current active definitions.
pub fn field_definition_position_or_next(position: Option<i32>, active_count: u64) -> i32 {
    position.unwrap_or(active_count as i32)
}

/// Stable persisted string form for a field definition type.
pub fn field_definition_type_name(field_type: FieldType) -> String {
    field_type.as_str().to_string()
}

pub fn field_definition_label_json(label: &HashMap<String, String>) -> JsonValue {
    serde_json::to_value(label).unwrap_or_default()
}

pub fn field_definition_description_json(description: &HashMap<String, String>) -> JsonValue {
    serde_json::to_value(description).unwrap_or_default()
}

pub fn field_definition_validation_json(validation: &ValidationRule) -> JsonValue {
    serde_json::to_value(validation).unwrap_or_default()
}

pub fn field_definition_cache_invalidation_target(event: &DomainEvent) -> Option<(Uuid, &str)> {
    match event {
        DomainEvent::FieldDefinitionCreated {
            tenant_id,
            entity_type,
            ..
        }
        | DomainEvent::FieldDefinitionUpdated {
            tenant_id,
            entity_type,
            ..
        }
        | DomainEvent::FieldDefinitionDeleted {
            tenant_id,
            entity_type,
            ..
        } => Some((*tenant_id, entity_type.as_str())),
        _ => None,
    }
}

pub fn field_definition_created_event(
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    entity_type: &str,
    field_key: String,
    field_type: String,
) -> EventEnvelope {
    EventEnvelope::new(
        tenant_id,
        actor_id,
        DomainEvent::FieldDefinitionCreated {
            tenant_id,
            entity_type: entity_type.to_string(),
            field_key,
            field_type,
        },
    )
}

pub fn field_definition_updated_event(
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    entity_type: &str,
    field_key: String,
) -> EventEnvelope {
    EventEnvelope::new(
        tenant_id,
        actor_id,
        DomainEvent::FieldDefinitionUpdated {
            tenant_id,
            entity_type: entity_type.to_string(),
            field_key,
        },
    )
}

pub fn field_definition_deleted_event(
    tenant_id: Uuid,
    actor_id: Option<Uuid>,
    entity_type: &str,
    field_key: String,
) -> EventEnvelope {
    EventEnvelope::new(
        tenant_id,
        actor_id,
        DomainEvent::FieldDefinitionDeleted {
            tenant_id,
            entity_type: entity_type.to_string(),
            field_key,
        },
    )
}

/// Implement conversion from Flex field-definition commands into an adapter input pair.
#[macro_export]
macro_rules! impl_field_definition_command_conversions {
    ($create:ty, $update:ty) => {
        impl From<$crate::CreateFieldDefinitionCommand> for $create {
            fn from(input: $crate::CreateFieldDefinitionCommand) -> Self {
                Self {
                    field_key: input.field_key,
                    field_type: input.field_type,
                    label: input.label,
                    description: input.description,
                    is_localized: input.is_localized,
                    is_required: input.is_required,
                    default_value: input.default_value,
                    validation: input.validation,
                    position: input.position,
                }
            }
        }

        impl From<$crate::UpdateFieldDefinitionCommand> for $update {
            fn from(input: $crate::UpdateFieldDefinitionCommand) -> Self {
                Self {
                    label: input.label,
                    description: input.description,
                    is_localized: input.is_localized,
                    is_required: input.is_required,
                    default_value: input.default_value,
                    validation: input.validation,
                    position: input.position,
                    is_active: input.is_active,
                    verify_existing_values: input.verify_existing_values,
                }
            }
        }
    };
}

/// Runtime contract for read/reorder operations on field definitions.
/// Opens the actual owner write transaction. The serving host must supply
/// its Modules lifecycle authority; detached persistence is explicit.
#[async_trait]
pub trait FieldDefinitionWriteAdmission: Send + Sync {
    async fn begin(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        entity_type: &str,
    ) -> Result<DatabaseTransaction, FlexError>;
}

/// Isolated persistence for detached embedders and tests only.
pub struct DetachedFieldDefinitionWriteAdmission;

#[async_trait]
impl FieldDefinitionWriteAdmission for DetachedFieldDefinitionWriteAdmission {
    async fn begin(
        &self,
        db: &DatabaseConnection,
        _tenant_id: Uuid,
        _entity_type: &str,
    ) -> Result<DatabaseTransaction, FlexError> {
        db.begin()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))
    }
}

#[async_trait]
pub trait FieldDefinitionService: Send + Sync {
    /// Entity type key (for example: `"user"`, `"product"`).
    fn entity_type(&self) -> &'static str;

    async fn list_all(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<Vec<FieldDefinitionView>, FlexError>;

    /// Read at most MAX_FLEX_ATTACHED_FIELDS + 1 active rows for a schema.
    /// The extra row is overflow evidence, never a silently truncated schema.
    async fn list_active(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<Vec<FieldDefinitionView>, FlexError>;

    async fn find_by_id(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<FieldDefinitionView>, FlexError>;

    /// Lock and observe the complete directory, including inactive rows.
    async fn list_for_update_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<Vec<FieldDefinitionView>, FlexError>;

    /// Apply the complete permutation and persist a field-updated event for
    /// each changed row in the same borrowed transaction.
    async fn reorder_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        ids: &[Uuid],
    ) -> Result<(Vec<FieldDefinitionView>, Vec<EventEnvelope>), FlexError>;

    async fn reorder(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<FieldDefinitionView>, FlexError> {
        validate_field_definition_reorder_request(ids)?;
        let txn = self.begin_definition_write(db, tenant_id).await?;
        let (rows, _) = self
            .reorder_in_admitted_tx(&txn, tenant_id, None, ids)
            .await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(rows)
    }

    /// Open the actual selected owner transaction, holding its definition
    /// generation fence. The caller either commits once or rolls back.
    async fn begin_create(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        input: &CreateFieldDefinitionCommand,
    ) -> Result<DatabaseTransaction, FlexError>;

    /// Execute the canonical create in the already admitted transaction.
    /// The receipt coordinator can persist the exact result before commit.
    async fn create_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: CreateFieldDefinitionCommand,
    ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError>;

    /// Detached owner callers share the same executor and Outbox write;
    /// they do not provide public command replay guarantees.
    async fn create(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: CreateFieldDefinitionCommand,
    ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
        let txn = self.begin_create(db, tenant_id, &input).await?;
        let result = self
            .create_in_admitted_tx(&txn, tenant_id, actor_id, input)
            .await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(result)
    }

    /// Open the actual definition write transaction and hold the shared generation fence.
    async fn begin_definition_write(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<DatabaseTransaction, FlexError>;

    /// Exact predecessor from the already admitted owner transaction.
    async fn read_for_update_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<FieldDefinitionView>, FlexError>;

    async fn update_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        id: Uuid,
        input: UpdateFieldDefinitionCommand,
    ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError>;

    /// Detached owner callers retain one executor and commit once.
    async fn update(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        id: Uuid,
        input: UpdateFieldDefinitionCommand,
    ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
        let txn = self.begin_definition_write(db, tenant_id).await?;
        let result = self
            .update_in_admitted_tx(&txn, tenant_id, actor_id, id, input)
            .await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(result)
    }

    /// Deactivate the definition and persist its event in the same borrowed transaction.
    async fn deactivate_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        id: Uuid,
    ) -> Result<EventEnvelope, FlexError>;

    async fn deactivate(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        id: Uuid,
    ) -> Result<EventEnvelope, FlexError> {
        let txn = self.begin_definition_write(db, tenant_id).await?;
        let event = self
            .deactivate_in_admitted_tx(&txn, tenant_id, actor_id, id)
            .await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(event)
    }
}

/// Registry that resolves `entity_type -> service`.
#[derive(Clone)]
pub struct FieldDefRegistry {
    services: HashMap<&'static str, Arc<dyn FieldDefinitionService>>,
    donor_descriptors: HashMap<&'static str, flex_ports::FlexDonorDescriptor>,
    versioned_tables: HashMap<String, crate::FlexVersionedSchemaTables>,
}

impl Default for FieldDefRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl FieldDefRegistry {
    pub fn new() -> Self {
        Self {
            services: HashMap::new(),
            donor_descriptors: HashMap::new(),
            versioned_tables: HashMap::new(),
        }
    }

    /// An attached definition has exactly one owner adapter. Registration
    /// never replaces an existing owner or accepts an invalid donor key.
    pub fn register(
        &mut self,
        service: Arc<dyn FieldDefinitionService>,
    ) -> rustok_core::Result<()> {
        let entity_type = service.entity_type();
        if !crate::is_valid_flex_entity_type(entity_type) {
            return Err(rustok_core::Error::Validation(
                "Invalid Flex field-definition donor identifier".into(),
            ));
        }
        match self.services.entry(entity_type) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(service);
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => Err(rustok_core::Error::Validation(
                format!("Flex field-definition donor `{entity_type}` is already registered"),
            )),
        }
    }

    pub fn register_declared(
        &mut self,
        descriptor: flex_ports::FlexDonorDescriptor,
        service: Arc<dyn FieldDefinitionService>,
    ) -> rustok_core::Result<()> {
        let mut verified = flex_ports::FlexDonorRegistry::default();
        verified
            .declare(descriptor)
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        if service.entity_type() != descriptor.entity_type {
            return Err(rustok_core::Error::Validation(
                "Flex definition owner mismatch".into(),
            ));
        }
        let versioned = descriptor
            .versioned
            .map(|binding| {
                crate::FlexVersionedSchemaTables::new(
                    descriptor.entity_type,
                    binding.definitions_table,
                    binding.revisions_table,
                )
            })
            .transpose()
            .map_err(|error| rustok_core::Error::Validation(error.to_string()))?;
        self.register(service)?;
        if let Some(tables) = versioned {
            self.register_versioned_tables(tables)?;
        }
        self.donor_descriptors
            .insert(descriptor.entity_type, descriptor);
        Ok(())
    }

    pub fn register_versioned_tables(
        &mut self,
        tables: crate::FlexVersionedSchemaTables,
    ) -> rustok_core::Result<()> {
        let entity_type = tables.entity_type().to_owned();
        if !self.services.contains_key(entity_type.as_str())
            || self.versioned_tables.contains_key(&entity_type)
        {
            return Err(rustok_core::Error::Validation(
                "Unregistered or duplicate versioned schema binding".into(),
            ));
        }
        self.versioned_tables.insert(entity_type, tables);
        Ok(())
    }
    pub(crate) fn versioned_tables(
        &self,
        entity_type: &str,
    ) -> Option<&crate::FlexVersionedSchemaTables> {
        self.versioned_tables.get(entity_type)
    }

    pub fn donor_descriptor(&self, entity_type: &str) -> Option<flex_ports::FlexDonorDescriptor> {
        self.donor_descriptors.get(entity_type).copied()
    }

    pub fn get(&self, entity_type: &str) -> Result<Arc<dyn FieldDefinitionService>, FlexError> {
        self.services
            .get(entity_type)
            .cloned()
            .ok_or_else(|| FlexError::UnknownEntityType(entity_type.to_string()))
    }
}

#[cfg(test)]
mod field_definition_policy_tests {
    use super::*;

    #[test]
    fn definition_timestamp_strictly_advances_even_when_clock_is_behind() {
        let prior = chrono::DateTime::parse_from_rfc3339("2099-01-01T00:00:00.123456789Z").unwrap();
        let next = next_field_definition_timestamp(prior).unwrap();
        assert!(next > prior);
        assert_eq!(next.timestamp_micros(), prior.timestamp_micros() + 1);
        assert!(next_field_definition_timestamp(next).unwrap() > next);
    }

    #[test]
    fn field_definition_key_validation_rejects_malformed_keys() {
        assert!(validate_field_definition_key("valid_key_1").is_ok());
        for invalid in ["", "Invalid", "1leading", "has-dash", &"a".repeat(129)] {
            match validate_field_definition_key(invalid) {
                Err(FlexError::InvalidFieldKey(key)) => assert_eq!(key, invalid),
                other => panic!("expected InvalidFieldKey for {invalid:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn total_definition_and_reorder_capacity_is_bounded_without_truncation() {
        assert!(validate_field_definition_total_read("example", MAX_TOTAL_ATTACHED_FIELDS).is_ok());
        assert!(
            validate_field_definition_total_read("example", MAX_TOTAL_ATTACHED_FIELDS + 1).is_err()
        );
        assert!(
            validate_field_definition_capacity(
                "example",
                MAX_TOTAL_ATTACHED_FIELDS as u64,
                MAX_TOTAL_ATTACHED_FIELDS
            )
            .is_err()
        );
        let ids: Vec<_> = (0..MAX_TOTAL_ATTACHED_FIELDS + 1)
            .map(|_| Uuid::new_v4())
            .collect();
        assert!(validate_field_definition_reorder_request(&ids).is_err());
    }

    #[test]
    fn reorder_request_rejects_duplicate_ids_before_state_reads() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        assert!(validate_field_definition_reorder_request(&[first, second]).is_ok());
        match validate_field_definition_reorder_request(&[first, first, second]) {
            Err(FlexError::InvalidFieldKey(message)) => {
                assert!(message.contains("duplicate ids"), "{message}");
            }
            other => panic!("expected InvalidFieldKey for duplicates, got {other:?}"),
        }
    }

    #[test]
    fn reorder_coverage_distinguishes_unknown_from_partial_requests() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let unknown = Uuid::new_v4();
        let existing = std::collections::HashSet::from([first, second]);

        assert!(validate_field_definition_reorder_coverage(&[second, first], &existing).is_ok());
        assert!(matches!(
            validate_field_definition_reorder_coverage(&[first, unknown], &existing),
            Err(FlexError::NotFound(id)) if id == unknown
        ));
        match validate_field_definition_reorder_coverage(&[first], &existing) {
            Err(FlexError::InvalidFieldKey(message)) => {
                assert!(message.contains("exactly once"), "{message}");
            }
            other => panic!("expected InvalidFieldKey for a partial list, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod persisted_definition_tests {
    use super::*;

    struct Source {
        field_type: String,
        label: JsonValue,
        description: Option<JsonValue>,
        validation: Option<JsonValue>,
    }

    impl FieldDefinitionSource for Source {
        fn field_key(&self) -> &str {
            "custom_field"
        }
        fn field_type(&self) -> &str {
            &self.field_type
        }
        fn label(&self) -> &JsonValue {
            &self.label
        }
        fn description(&self) -> Option<&JsonValue> {
            self.description.as_ref()
        }
        fn is_localized(&self) -> bool {
            false
        }
        fn is_required(&self) -> bool {
            false
        }
        fn default_value(&self) -> Option<&JsonValue> {
            None
        }
        fn validation(&self) -> Option<&JsonValue> {
            self.validation.as_ref()
        }
        fn position(&self) -> i32 {
            0
        }
        fn is_active(&self) -> bool {
            true
        }
    }

    fn source() -> Source {
        Source {
            field_type: "text".to_string(),
            label: serde_json::json!({ "en": "Custom field" }),
            description: None,
            validation: None,
        }
    }

    #[test]
    fn persisted_field_conversion_refuses_semantically_invalid_schema() {
        let mut value = source();
        value.validation = Some(serde_json::json!({"min": 10, "max": 1}));
        assert!(matches!(
            field_definition_from_source(&value),
            Err(FieldDefinitionError::InvalidShape { .. })
        ));
        assert!(rustok_core::field_schema::decode_field_definition_for_repair(&value).is_ok());
    }

    #[test]
    fn persisted_field_conversion_fails_on_unknown_type() {
        let mut source = source();
        source.field_type = "future_unknown_type".to_string();
        let err = field_definition_from_source(&source)
            .expect_err("unknown type must not drop the definition");
        assert!(matches!(err, FieldDefinitionError::UnknownFieldType { .. }));
        assert!(err.to_string().contains("unknown persisted field type"));
    }

    #[test]
    fn persisted_field_conversion_fails_on_malformed_label() {
        let mut source = source();
        source.label = serde_json::json!(["not", "a", "label-map"]);
        let err = field_definition_from_source(&source)
            .expect_err("invalid label must not become an empty map");
        assert!(matches!(err, FieldDefinitionError::InvalidLabel { .. }));
        assert!(err.to_string().contains("persisted field label is invalid"));
    }

    #[test]
    fn persisted_field_conversion_fails_on_malformed_validation() {
        let mut source = source();
        source.validation = Some(serde_json::json!({ "min": "not-a-number" }));
        let err = field_definition_from_source(&source)
            .expect_err("invalid validation must not be dropped");
        assert!(matches!(
            err,
            FieldDefinitionError::InvalidValidation { .. }
        ));
        assert!(
            err.to_string()
                .contains("persisted field validation is invalid")
        );
    }
}

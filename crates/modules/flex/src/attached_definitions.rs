//! Generic attached field-definition persistence for reusable Flex donors.
//!
//! Historical donors keep their existing definition tables while they migrate.
//! New donors can use this Flex-owned store instead of introducing another
//! `<module>_field_definitions` service stack.

use std::{collections::HashSet, sync::Arc};

use async_trait::async_trait;
use chrono::Utc;
use sea_orm::entity::prelude::*;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
};
use uuid::Uuid;

use rustok_core::{
    events::TransactionalEventWriter,
    field_schema::{
        CustomFieldsSchema, FlexError, StoredFieldValueVerification,
        definition_evolution_requires_value_verification,
    },
};
use rustok_events::EventEnvelope;

use crate::is_valid_flex_entity_type;
use crate::registry::{
    CreateFieldDefinitionCommand, DetachedFieldDefinitionWriteAdmission, FieldDefinitionService,
    FieldDefinitionSource, FieldDefinitionView, FieldDefinitionViewSource,
    FieldDefinitionWriteAdmission, UpdateFieldDefinitionCommand, field_definition_created_event,
    field_definition_deleted_event, field_definition_description_json,
    field_definition_from_source, field_definition_label_json, field_definition_position_or_next,
    field_definition_type_name, field_definition_updated_event, field_definition_validation_json,
    validate_field_definition_create,
};

pub const GENERIC_ATTACHED_FIELD_DEFINITIONS_TABLE: &str = "flex_attached_field_definitions";
pub const MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT: usize = flex_ports::MAX_FLEX_ATTACHED_FIELDS;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "flex_attached_field_definitions")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub field_key: String,
    pub field_type: String,
    pub label: Json,
    pub description: Option<Json>,
    pub is_localized: bool,
    pub is_required: bool,
    pub default_value: Option<Json>,
    pub validation: Option<Json>,
    pub position: i32,
    pub is_active: bool,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

impl FieldDefinitionSource for Model {
    fn field_key(&self) -> &str {
        &self.field_key
    }
    fn field_type(&self) -> &str {
        &self.field_type
    }
    fn label(&self) -> &serde_json::Value {
        &self.label
    }
    fn description(&self) -> Option<&serde_json::Value> {
        self.description.as_ref()
    }
    fn is_localized(&self) -> bool {
        self.is_localized
    }
    fn is_required(&self) -> bool {
        self.is_required
    }
    fn default_value(&self) -> Option<&serde_json::Value> {
        self.default_value.as_ref()
    }
    fn validation(&self) -> Option<&serde_json::Value> {
        self.validation.as_ref()
    }
    fn position(&self) -> i32 {
        self.position
    }
    fn is_active(&self) -> bool {
        self.is_active
    }
}

impl FieldDefinitionViewSource for Model {
    fn id(&self) -> Uuid {
        self.id
    }
    fn field_key(&self) -> &str {
        &self.field_key
    }
    fn field_type(&self) -> &str {
        &self.field_type
    }
    fn label(&self) -> &serde_json::Value {
        &self.label
    }
    fn description(&self) -> Option<&serde_json::Value> {
        self.description.as_ref()
    }
    fn is_localized(&self) -> bool {
        self.is_localized
    }
    fn is_required(&self) -> bool {
        self.is_required
    }
    fn default_value(&self) -> Option<&serde_json::Value> {
        self.default_value.as_ref()
    }
    fn validation(&self) -> Option<&serde_json::Value> {
        self.validation.as_ref()
    }
    fn position(&self) -> i32 {
        self.position
    }
    fn is_active(&self) -> bool {
        self.is_active
    }
    fn created_at(&self) -> String {
        self.created_at.to_rfc3339()
    }
    fn updated_at(&self) -> String {
        self.updated_at.to_rfc3339()
    }
}

/// Reusable registry adapter for a namespaced attached donor.
#[derive(Clone)]
pub struct GenericAttachedFieldDefinitionService {
    entity_type: &'static str,
    events: Arc<dyn TransactionalEventWriter>,
    write_admission: Arc<dyn FieldDefinitionWriteAdmission>,
    flex_owned_values: bool,
}

impl GenericAttachedFieldDefinitionService {
    pub fn new(entity_type: &'static str, events: Arc<dyn TransactionalEventWriter>) -> Self {
        assert!(
            is_valid_flex_entity_type(entity_type),
            "static Flex entity type must satisfy the namespaced entity-type contract"
        );
        Self {
            entity_type,
            events,
            write_admission: Arc::new(DetachedFieldDefinitionWriteAdmission),
            flex_owned_values: false,
        }
    }

    /// A selected declaration, never a client-provided storage choice.
    pub fn for_declared_donor(
        descriptor: &flex_ports::FlexDonorDescriptor,
        events: Arc<dyn TransactionalEventWriter>,
    ) -> Self {
        let mut service = Self::new(descriptor.entity_type, events);
        service.flex_owned_values = descriptor.storage == flex_ports::FlexDonorStorage::FlexValues;
        service
    }

    pub fn with_write_admission(
        mut self,
        admission: Arc<dyn FieldDefinitionWriteAdmission>,
    ) -> Self {
        self.write_admission = admission;
        self
    }

    pub fn entity_type_name(&self) -> &'static str {
        self.entity_type
    }

    pub async fn get_schema(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<CustomFieldsSchema, FlexError> {
        load_generic_attached_schema(db, tenant_id, self.entity_type).await
    }

    async fn find_scoped<C: ConnectionTrait>(
        &self,
        db: &C,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<Model>, FlexError> {
        Entity::find_by_id(id)
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type))
            .one(db)
            .await
            .map_err(database_error)
    }

    async fn locked_directory_rows(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<Vec<Model>, FlexError> {
        let query = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type))
            .order_by_asc(Column::Id)
            .limit((crate::registry::MAX_TOTAL_ATTACHED_FIELDS + 1) as u64);
        let definitions = match txn.get_database_backend() {
            sea_orm::DatabaseBackend::Postgres | sea_orm::DatabaseBackend::MySql => {
                query.lock_exclusive().all(txn).await
            }
            _ => query.all(txn).await,
        }
        .map_err(database_error)?;
        crate::registry::validate_field_definition_total_read(self.entity_type, definitions.len())?;
        Ok(definitions)
    }

    async fn find_scoped_for_update<C: ConnectionTrait>(
        &self,
        txn: &C,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<Model>, FlexError> {
        let query = Entity::find_by_id(id)
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type));
        match txn.get_database_backend() {
            sea_orm::DatabaseBackend::Postgres | sea_orm::DatabaseBackend::MySql => {
                query.lock_exclusive().one(txn).await
            }
            _ => query.one(txn).await,
        }
        .map_err(database_error)
    }
}

#[async_trait]
impl FieldDefinitionService for GenericAttachedFieldDefinitionService {
    fn entity_type(&self) -> &'static str {
        self.entity_type
    }

    async fn list_all(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<Vec<FieldDefinitionView>, FlexError> {
        let rows = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type))
            .order_by_asc(Column::Position)
            .order_by_asc(Column::FieldKey)
            .limit((crate::registry::MAX_TOTAL_ATTACHED_FIELDS + 1) as u64)
            .all(db)
            .await
            .map_err(database_error)?;
        crate::registry::validate_field_definition_total_read(self.entity_type, rows.len())?;
        Ok(rows.iter().map(FieldDefinitionView::from_source).collect())
    }

    async fn list_active(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<Vec<FieldDefinitionView>, FlexError> {
        read_active_definition_rows(db, tenant_id, self.entity_type)
            .await
            .map(|rows| rows.iter().map(FieldDefinitionView::from_source).collect())
    }

    async fn find_by_id(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<FieldDefinitionView>, FlexError> {
        self.find_scoped(db, tenant_id, id)
            .await
            .map(|row| row.as_ref().map(FieldDefinitionView::from_source))
    }

    async fn list_for_update_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<Vec<FieldDefinitionView>, FlexError> {
        self.locked_directory_rows(txn, tenant_id)
            .await
            .map(|rows| rows.iter().map(FieldDefinitionView::from_source).collect())
    }

    async fn reorder_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        ids: &[Uuid],
    ) -> Result<(Vec<FieldDefinitionView>, Vec<EventEnvelope>), FlexError> {
        crate::registry::validate_field_definition_reorder_request(ids)?;
        let definitions = self.locked_directory_rows(txn, tenant_id).await?;
        let existing_ids = definitions
            .iter()
            .map(|definition| definition.id)
            .collect::<HashSet<_>>();
        crate::registry::validate_field_definition_reorder_coverage(ids, &existing_ids)?;

        let mut definitions_by_id = definitions
            .into_iter()
            .map(|definition| (definition.id, definition))
            .collect::<std::collections::HashMap<_, _>>();
        let mut rows = Vec::with_capacity(ids.len());
        let mut events = Vec::with_capacity(ids.len());
        for (position, id) in ids.iter().copied().enumerate() {
            let Some(definition) = definitions_by_id.remove(&id) else {
                // Coverage validation above proved the id is in the locked set.
                return Err(FlexError::NotFound(id));
            };
            let next_timestamp =
                crate::registry::next_field_definition_timestamp(definition.updated_at)?;
            let mut active: ActiveModel = definition.into();
            active.position = Set(position as i32);
            active.updated_at = Set(next_timestamp);
            let definition = active.update(txn).await.map_err(database_error)?;
            let event = field_definition_updated_event(
                tenant_id,
                actor_id,
                self.entity_type,
                definition.field_key.clone(),
            );
            crate::registry::persist_field_definition_event(
                self.events.as_ref(),
                txn,
                event.clone(),
            )
            .await?;
            events.push(event);
            rows.push(FieldDefinitionView::from_source(&definition));
        }
        Ok((rows, events))
    }

    async fn begin_create(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
        input: &CreateFieldDefinitionCommand,
    ) -> Result<DatabaseTransaction, FlexError> {
        crate::registry::validate_attached_definition_create(input)?;
        let txn = self
            .write_admission
            .begin(db, tenant_id, self.entity_type)
            .await?;
        crate::lock_field_definition_generation_in_tx(&txn).await?;
        Ok(txn)
    }

    async fn create_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: CreateFieldDefinitionCommand,
    ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
        let existing = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type))
            .filter(Column::FieldKey.eq(&input.field_key))
            .one(txn)
            .await
            .map_err(database_error)?;
        let active_count = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type))
            .filter(Column::IsActive.eq(true))
            .count(txn)
            .await
            .map_err(database_error)?;

        validate_field_definition_create(
            self.entity_type,
            &input.field_key,
            existing.is_some(),
            active_count,
            MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT,
        )?;

        let total_count = Entity::find()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(self.entity_type))
            .count(txn)
            .await
            .map_err(database_error)?;
        crate::registry::validate_field_definition_capacity(
            self.entity_type,
            total_count,
            crate::registry::MAX_TOTAL_ATTACHED_FIELDS,
        )?;
        let field_type = field_definition_type_name(input.field_type);
        let now = Utc::now().fixed_offset();
        let field_key = input.field_key.clone();
        let insert = ActiveModel {
            id: Set(rustok_core::generate_id()),
            tenant_id: Set(tenant_id),
            entity_type: Set(self.entity_type.to_string()),
            field_key: Set(field_key.clone()),
            field_type: Set(field_type.clone()),
            label: Set(field_definition_label_json(&input.label)),
            description: Set(input
                .description
                .as_ref()
                .map(field_definition_description_json)),
            is_localized: Set(input.is_localized),
            is_required: Set(input.is_required),
            default_value: Set(input.default_value),
            validation: Set(input
                .validation
                .as_ref()
                .map(field_definition_validation_json)),
            position: Set(field_definition_position_or_next(
                input.position,
                active_count,
            )),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(txn)
        .await;

        let row = match insert {
            Ok(row) => row,
            Err(error) if is_unique_constraint(&error) => {
                return Err(FlexError::DuplicateFieldKey(field_key));
            }
            Err(error) => return Err(database_error(error)),
        };
        let event = field_definition_created_event(
            tenant_id,
            actor_id,
            self.entity_type,
            field_key,
            field_type,
        );
        crate::registry::persist_field_definition_event(self.events.as_ref(), txn, event.clone())
            .await?;
        Ok((FieldDefinitionView::from_source(&row), event))
    }

    async fn begin_definition_write(
        &self,
        db: &DatabaseConnection,
        tenant_id: Uuid,
    ) -> Result<DatabaseTransaction, FlexError> {
        let txn = self
            .write_admission
            .begin(db, tenant_id, self.entity_type)
            .await?;
        crate::lock_field_definition_generation_in_tx(&txn).await?;
        Ok(txn)
    }

    async fn read_for_update_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        id: Uuid,
    ) -> Result<Option<FieldDefinitionView>, FlexError> {
        self.find_scoped_for_update(txn, tenant_id, id)
            .await
            .map(|row| row.as_ref().map(FieldDefinitionView::from_source))
    }

    async fn update_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        id: Uuid,
        input: UpdateFieldDefinitionCommand,
    ) -> Result<(FieldDefinitionView, EventEnvelope), FlexError> {
        let row = self
            .find_scoped_for_update(txn, tenant_id, id)
            .await?
            .ok_or(FlexError::NotFound(id))?;
        if input.verify_existing_values {
            if !self.flex_owned_values {
                return Err(FlexError::InvalidFieldKey(
                    "selected owner has no complete stored-value verification provider".into(),
                ));
            }
            let (before, after) =
                crate::registry::attached_definition_update_candidate(&row, &input)?;
            // Refuse identity/scope/required changes even when the stored rows pass.
            definition_evolution_requires_value_verification(&before, &after)?;
            verify_flex_owned_values(txn, tenant_id, self.entity_type, after).await?;
        } else {
            crate::registry::validate_attached_definition_update(&row, &input)?;
        }
        if input.is_active == Some(true) && !row.is_active {
            let count = Entity::find()
                .filter(Column::TenantId.eq(tenant_id))
                .filter(Column::EntityType.eq(self.entity_type))
                .filter(Column::IsActive.eq(true))
                .count(txn)
                .await
                .map_err(database_error)?;
            crate::registry::validate_field_definition_capacity(
                self.entity_type,
                count,
                MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT,
            )?;
        }
        let field_key = row.field_key.clone();
        let next_timestamp = crate::registry::next_field_definition_timestamp(row.updated_at)?;
        let mut active: ActiveModel = row.into();
        if let Some(label) = input.label {
            active.label = Set(field_definition_label_json(&label));
        }
        if let Some(description) = input.description {
            active.description = Set(Some(field_definition_description_json(&description)));
        }
        if let Some(is_localized) = input.is_localized {
            active.is_localized = Set(is_localized);
        }
        if let Some(is_required) = input.is_required {
            active.is_required = Set(is_required);
        }
        if let Some(default_value) = input.default_value {
            active.default_value = Set(Some(default_value));
        }
        if let Some(validation) = input.validation {
            active.validation = Set(Some(field_definition_validation_json(&validation)));
        }
        if let Some(position) = input.position {
            active.position = Set(position);
        }
        if let Some(is_active) = input.is_active {
            active.is_active = Set(is_active);
        }
        active.updated_at = Set(next_timestamp);
        let row = active.update(txn).await.map_err(database_error)?;
        let event =
            field_definition_updated_event(tenant_id, actor_id, self.entity_type, field_key);
        crate::registry::persist_field_definition_event(self.events.as_ref(), txn, event.clone())
            .await?;
        Ok((FieldDefinitionView::from_source(&row), event))
    }

    async fn deactivate_in_admitted_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        id: Uuid,
    ) -> Result<EventEnvelope, FlexError> {
        let row = self
            .find_scoped_for_update(txn, tenant_id, id)
            .await?
            .ok_or(FlexError::NotFound(id))?;
        let field_key = row.field_key.clone();
        let next_timestamp = crate::registry::next_field_definition_timestamp(row.updated_at)?;
        let mut active: ActiveModel = row.into();
        active.is_active = Set(false);
        active.updated_at = Set(next_timestamp);
        active.update(txn).await.map_err(database_error)?;
        let event =
            field_definition_deleted_event(tenant_id, actor_id, self.entity_type, field_key);
        crate::registry::persist_field_definition_event(self.events.as_ref(), txn, event.clone())
            .await?;
        Ok(event)
    }
}

/// Read all exact shared and localized storage while the definition generation
/// fence is held. No guesses about missing donor entities and no value rewrites.
async fn verify_flex_owned_values(
    txn: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    entity_type: &str,
    candidate: rustok_core::field_schema::FieldDefinition,
) -> Result<(), FlexError> {
    let field_key = candidate.field_key.clone();
    let mut verification = StoredFieldValueVerification::new(vec![candidate])?;
    use crate::attached as localized;
    use crate::attached_storage as shared;
    let page_size = StoredFieldValueVerification::PAGE_SIZE;
    // A donor may hard-delete its values without the schema fence (cleanup
    // must never invert the owner/schema lock order). Inserts and updates are
    // fenced. Keyset pagination is essential: an OFFSET can skip a surviving
    // invalid row if another transaction deletes an earlier row.
    let mut after = None;
    loop {
        let mut query = shared::Entity::find()
            .filter(shared::Column::TenantId.eq(tenant_id))
            .filter(shared::Column::EntityType.eq(entity_type))
            .order_by_asc(shared::Column::Id)
            .limit(page_size);
        if let Some(id) = after {
            query = query.filter(shared::Column::Id.gt(id));
        }
        let rows = query.all(txn).await.map_err(database_error)?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            after = Some(row.id);
            verification.observe(&row.data, false)?;
        }
    }
    // Read all locales, even disabled and archived values, and verify wrong
    // storage scope too. The field key and tenant/donor scope are bound.
    let mut after = None;
    loop {
        let mut query = localized::Entity::find()
            .filter(localized::Column::TenantId.eq(tenant_id))
            .filter(localized::Column::EntityType.eq(entity_type))
            .filter(localized::Column::FieldKey.eq(field_key.as_str()))
            .order_by_asc(localized::Column::Id)
            .limit(page_size);
        if let Some(id) = after {
            query = query.filter(localized::Column::Id.gt(id));
        }
        let rows = query.all(txn).await.map_err(database_error)?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            after = Some(row.id);
            let data =
                serde_json::Value::Object([(field_key.clone(), row.value)].into_iter().collect());
            verification.observe(&data, true)?;
        }
    }
    Ok(())
}

/// Resolve the active definitions for a donor without constructing a writer.
pub async fn load_generic_attached_schema<C>(
    db: &C,
    tenant_id: Uuid,
    entity_type: &str,
) -> Result<CustomFieldsSchema, FlexError>
where
    C: ConnectionTrait,
{
    let rows = read_active_definition_rows(db, tenant_id, entity_type).await?;
    if rows.len() > MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT {
        return Err(FlexError::TooManyFields {
            entity_type: entity_type.to_owned(),
            max: MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT,
        });
    }
    let definitions = rows
        .iter()
        .map(field_definition_from_source)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            FlexError::Database(format!(
                "invalid persisted attached field definition: {error}"
            ))
        })?;
    Ok(CustomFieldsSchema::new(definitions))
}

pub(crate) async fn read_active_definition_rows<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    entity_type: &str,
) -> Result<Vec<Model>, FlexError> {
    if !is_valid_flex_entity_type(entity_type) {
        return Err(FlexError::UnknownEntityType(entity_type.to_owned()));
    }
    Entity::find()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::EntityType.eq(entity_type))
        .filter(Column::IsActive.eq(true))
        .order_by_asc(Column::Position)
        .order_by_asc(Column::FieldKey)
        .limit((MAX_GENERIC_ATTACHED_FIELDS_PER_TENANT + 1) as u64)
        .all(connection)
        .await
        .map_err(database_error)
}

fn database_error(error: sea_orm::DbErr) -> FlexError {
    FlexError::Database(error.to_string())
}

fn is_unique_constraint(error: &sea_orm::DbErr) -> bool {
    matches!(
        error.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    )
}

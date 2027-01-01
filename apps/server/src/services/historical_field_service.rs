//! Single persistence adapter for the four historical donor definition tables.
//! New donors use Flex's generic definition store, never a new copy of this adapter.
//! The host supplies the legacy model/table and the selected admission authority.

macro_rules! define_historical_field_service {
    ($service:ident, $model:ident, $donor:literal) => {
        use sea_orm::{
            ActiveModelTrait, ActiveValue::Set, ColumnTrait, DatabaseConnection, EntityTrait,
            PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
        };
        use uuid::Uuid;

        use rustok_core::events::TransactionalEventWriter;
        use rustok_core::field_schema::{CustomFieldsSchema, FlexError};
        use rustok_events::EventEnvelope;

        use crate::models::$model::{
            ActiveModel, Column, CreateFieldDefinitionInput, Entity, MAX_FIELDS_PER_TENANT, Model,
            UpdateFieldDefinitionInput,
        };

        /// Historical attached field-definition persistence adapter.
        pub struct $service;

        impl $service {
            // ── Schema loading ────────────────────────────────────────────────────

            /// Load the active schema for a tenant from the database.
            ///
            /// The returned [`CustomFieldsSchema`] can be used directly with
            /// `validate()`, `apply_defaults()`, and `strip_unknown()`.
            pub async fn get_schema<C>(
                db: &C,
                tenant_id: Uuid,
            ) -> Result<CustomFieldsSchema, FlexError>
            where
                C: sea_orm::ConnectionTrait,
            {
                let rows = Self::list_active(db, tenant_id).await?;
                if rows.len() > MAX_FIELDS_PER_TENANT {
                    // The extra row is retained to detect overflow, never silently truncated.
                    flex::registry::validate_field_definition_capacity(
                        $donor, rows.len() as u64, MAX_FIELDS_PER_TENANT,
                    )?;
                }
                let definitions = rows
                    .into_iter()
                    .map(|row| row.into_field_definition())
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| {
                        FlexError::Database(format!(
                            "invalid persisted {} field definition: {error}",
                            $donor
                        ))
                    })?;

                Ok(CustomFieldsSchema::new(definitions))
            }

            // ── CRUD ─────────────────────────────────────────────────────────────

            /// Registers an attached field definition scoped to the given tenant.
            ///
            /// Enforces:
            /// - field_key format (`^[a-z][a-z0-9_]{0,127}$`)
            /// - no duplicate key for this tenant
            /// - max [`MAX_FIELDS_PER_TENANT`] active definitions
            ///
            /// Returns the created row and an event envelope ready for publishing.
            #[tracing::instrument(
                                skip(db, events, input),
                                fields(tenant_id = %tenant_id, field_key = %input.field_key),
                                err
                            )]
            pub async fn create(
                db: &DatabaseConnection,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                input: CreateFieldDefinitionInput,
            ) -> Result<(Model, EventEnvelope), FlexError> {
                Self::create_with_admission(
                    db,
                    events,
                    tenant_id,
                    actor_id,
                    input,
                    &flex::registry::DetachedFieldDefinitionWriteAdmission,
                )
                .await
            }

            pub(crate) async fn create_with_admission(
                db: &DatabaseConnection,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                input: CreateFieldDefinitionInput,
                admission: &dyn flex::registry::FieldDefinitionWriteAdmission,
            ) -> Result<(Model, EventEnvelope), FlexError> {
                let txn = Self::begin_create_with_admission(db, tenant_id, &input, admission).await?;
                let result = Self::create_in_admitted_tx(&txn, events, tenant_id, actor_id, input).await?;
                txn.commit().await.map_err(|error| FlexError::Database(error.to_string()))?;
                Ok(result)
            }

            pub(crate) async fn begin_create_with_admission(
                db: &DatabaseConnection,
                tenant_id: Uuid,
                input: &CreateFieldDefinitionInput,
                admission: &dyn flex::registry::FieldDefinitionWriteAdmission,
            ) -> Result<sea_orm::DatabaseTransaction, FlexError> {
                // The field-key format rule belongs to Flex; delegating it here rejects a
                // malformed key before this adapter opens a transaction or reads state.
                flex::registry::validate_attached_definition_create(input)?;
                let txn = admission.begin(db, tenant_id, $donor).await?;
                // Serialize the count-and-insert guard on databases with row-level locks.
                // SQLite has no SELECT FOR UPDATE; its write transaction remains the fallback.
                let tenant_query = crate::models::tenants::Entity::find_by_id(tenant_id);
                match db.get_database_backend() {
                    sea_orm::DatabaseBackend::Postgres | sea_orm::DatabaseBackend::MySql => {
                        tenant_query.lock_exclusive().one(&txn).await
                    }
                    _ => tenant_query.one(&txn).await,
                }
                .map_err(|error| FlexError::Database(error.to_string()))?
                .ok_or(FlexError::NotFound(tenant_id))?;
                flex::lock_field_definition_generation_in_tx(&txn).await?;
                Ok(txn)
            }

            pub(crate) async fn create_in_admitted_tx(
                txn: &sea_orm::DatabaseTransaction,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                input: CreateFieldDefinitionInput,
            ) -> Result<(Model, EventEnvelope), FlexError> {
                let existing = Entity::find()
                    .filter(Column::TenantId.eq(tenant_id))
                    .filter(Column::FieldKey.eq(&input.field_key))
                    .one(txn)
                    .await
                    .map_err(|e| FlexError::Database(e.to_string()))?;

                let count = Entity::find()
                    .filter(Column::TenantId.eq(tenant_id))
                    .filter(Column::IsActive.eq(true))
                    .count(txn)
                    .await
                    .map_err(|e| FlexError::Database(e.to_string()))?;

                flex::validate_field_definition_create(
                    $donor,
                    &input.field_key,
                    existing.is_some(),
                    count,
                    MAX_FIELDS_PER_TENANT,
                )?;

                let total_count = Entity::find()
                    .filter(Column::TenantId.eq(tenant_id))
                    .count(txn).await
                    .map_err(|error| FlexError::Database(error.to_string()))?;
                flex::registry::validate_field_definition_capacity(
                    $donor, total_count, flex::registry::MAX_TOTAL_ATTACHED_FIELDS,
                )?;
                let next_position = flex::field_definition_position_or_next(input.position, count);
                let field_type_str = flex::field_definition_type_name(input.field_type);

                let model = ActiveModel {
                    id: Set(rustok_core::generate_id()),
                    tenant_id: Set(tenant_id),
                    field_key: Set(input.field_key.clone()),
                    field_type: Set(field_type_str.clone()),
                    label: Set(flex::field_definition_label_json(&input.label)),
                    description: Set(input
                        .description
                        .as_ref()
                        .map(flex::field_definition_description_json)),
                    is_localized: Set(input.is_localized),
                    is_required: Set(input.is_required),
                    default_value: Set(input.default_value.clone()),
                    validation: Set(input
                        .validation
                        .as_ref()
                        .map(flex::field_definition_validation_json)),
                    position: Set(next_position),
                    is_active: Set(true),
                    created_at: sea_orm::ActiveValue::NotSet,
                    updated_at: sea_orm::ActiveValue::NotSet,
                }
                .insert(txn)
                .await
                .map_err(|e| FlexError::Database(e.to_string()))?;

                let event = flex::field_definition_created_event(
                    tenant_id,
                    actor_id,
                    $donor,
                    input.field_key,
                    field_type_str,
                );

                crate::services::field_definition_event::persist(events, txn, event.clone())
                    .await?;
                Ok((model, event))
            }

            /// Update an existing field definition.
            ///
            /// Returns the updated row and an event envelope.
            #[tracing::instrument(
                                skip(db, events, input),
                                fields(tenant_id = %tenant_id, id = %id),
                                err
                            )]
            pub async fn update(
                db: &DatabaseConnection,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
                input: UpdateFieldDefinitionInput,
            ) -> Result<(Model, EventEnvelope), FlexError> {
                Self::update_with_admission(
                    db,
                    events,
                    tenant_id,
                    actor_id,
                    id,
                    input,
                    &flex::registry::DetachedFieldDefinitionWriteAdmission,
                )
                .await
            }

            pub(crate) async fn update_with_admission(
                db: &DatabaseConnection,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
                input: UpdateFieldDefinitionInput,
                admission: &dyn flex::registry::FieldDefinitionWriteAdmission,
            ) -> Result<(Model, EventEnvelope), FlexError> {
                let txn = Self::begin_definition_write_with_admission(db, tenant_id, admission).await?;
                let result = Self::update_in_admitted_tx(&txn, events, tenant_id, actor_id, id, input).await?;
                txn.commit().await.map_err(|error| FlexError::Database(error.to_string()))?;
                Ok(result)
            }

            pub(crate) async fn begin_definition_write_with_admission(
                db: &DatabaseConnection, tenant_id: Uuid,
                admission: &dyn flex::registry::FieldDefinitionWriteAdmission,
            ) -> Result<sea_orm::DatabaseTransaction, FlexError> {
                let txn = admission.begin(db, tenant_id, $donor).await?;
                flex::lock_field_definition_generation_in_tx(&txn).await?;
                Ok(txn)
            }

            pub(crate) async fn read_for_update_in_tx(
                txn: &sea_orm::DatabaseTransaction, tenant_id: Uuid, id: Uuid,
            ) -> Result<Option<Model>, FlexError> {
                use sea_orm::ConnectionTrait;
                let query = Entity::find_by_id(id).filter(Column::TenantId.eq(tenant_id));
                match txn.get_database_backend() {
                    sea_orm::DatabaseBackend::Postgres | sea_orm::DatabaseBackend::MySql => query.lock_exclusive().one(txn).await,
                    _ => query.one(txn).await,
                }.map_err(|error| FlexError::Database(error.to_string()))
            }

            pub(crate) async fn update_in_admitted_tx(
                txn: &sea_orm::DatabaseTransaction, events: &dyn TransactionalEventWriter,
                tenant_id: Uuid, actor_id: Option<Uuid>, id: Uuid, input: UpdateFieldDefinitionInput,
            ) -> Result<(Model, EventEnvelope), FlexError> {
                let row = Self::read_for_update_in_tx(txn, tenant_id, id).await?.ok_or(FlexError::NotFound(id))?;
                flex::registry::validate_attached_definition_update(&row, &input)?;
                if input.is_active == Some(true) && !row.is_active {
                    let count = Entity::find()
                        .filter(Column::TenantId.eq(tenant_id))
                        .filter(Column::IsActive.eq(true))
                        .count(txn)
                        .await
                        .map_err(|error| FlexError::Database(error.to_string()))?;
                    flex::registry::validate_field_definition_capacity(
                        $donor,
                        count,
                        MAX_FIELDS_PER_TENANT,
                    )?;
                }
                let field_key = row.field_key.clone();
                let next_timestamp = flex::registry::next_field_definition_timestamp(row.updated_at)?;
                let mut model: ActiveModel = row.into();

                if let Some(label) = input.label {
                    model.label = Set(flex::field_definition_label_json(&label));
                }
                if let Some(desc) = input.description {
                    model.description = Set(Some(flex::field_definition_description_json(&desc)));
                }
                if let Some(is_localized) = input.is_localized {
                    model.is_localized = Set(is_localized);
                }
                if let Some(req) = input.is_required {
                    model.is_required = Set(req);
                }
                if let Some(dv) = input.default_value {
                    model.default_value = Set(Some(dv));
                }
                if let Some(val) = input.validation {
                    model.validation = Set(Some(flex::field_definition_validation_json(&val)));
                }
                if let Some(pos) = input.position {
                    model.position = Set(pos);
                }
                if let Some(active) = input.is_active {
                    model.is_active = Set(active);
                }

                model.updated_at = Set(next_timestamp);
                let updated = model
                    .update(txn)
                    .await
                    .map_err(|e| FlexError::Database(e.to_string()))?;

                let event = flex::field_definition_updated_event(
                    tenant_id,
                    actor_id,
                    $donor,
                    field_key.clone(),
                );

                crate::services::field_definition_event::persist(events, txn, event.clone())
                    .await?;
                Ok((updated, event))
            }

            /// Soft-delete a field definition (sets `is_active = false`).
            ///
            /// Existing aggregate values are preserved.
            pub async fn deactivate(
                db: &DatabaseConnection,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
            ) -> Result<EventEnvelope, FlexError> {
                Self::deactivate_with_admission(
                    db,
                    events,
                    tenant_id,
                    actor_id,
                    id,
                    &flex::registry::DetachedFieldDefinitionWriteAdmission,
                )
                .await
            }

            pub(crate) async fn deactivate_with_admission(
                db: &DatabaseConnection,
                events: &dyn TransactionalEventWriter,
                tenant_id: Uuid,
                actor_id: Option<Uuid>,
                id: Uuid,
                admission: &dyn flex::registry::FieldDefinitionWriteAdmission,
            ) -> Result<EventEnvelope, FlexError> {
                let txn = Self::begin_definition_write_with_admission(db, tenant_id, admission).await?;
                let event = Self::deactivate_in_admitted_tx(&txn, events, tenant_id, actor_id, id).await?;
                txn.commit().await.map_err(|error| FlexError::Database(error.to_string()))?;
                Ok(event)
            }

            pub(crate) async fn deactivate_in_admitted_tx(
                txn: &sea_orm::DatabaseTransaction, events: &dyn TransactionalEventWriter,
                tenant_id: Uuid, actor_id: Option<Uuid>, id: Uuid,
            ) -> Result<EventEnvelope, FlexError> {
                let row = Self::read_for_update_in_tx(txn, tenant_id, id).await?.ok_or(FlexError::NotFound(id))?;
                let field_key = row.field_key.clone();
                let next_timestamp = flex::registry::next_field_definition_timestamp(row.updated_at)?;
                let mut model: ActiveModel = row.into();
                model.is_active = Set(false);
                model.updated_at = Set(next_timestamp);
                model
                    .update(txn)
                    .await
                    .map_err(|e| FlexError::Database(e.to_string()))?;

                let event =
                    flex::field_definition_deleted_event(tenant_id, actor_id, $donor, field_key);

                crate::services::field_definition_event::persist(events, txn, event.clone())
                    .await?;
                Ok(event)
            }

            /// Detached owner reorder shares the event-writing native executor.
            pub async fn reorder(
                db: &DatabaseConnection, events: &dyn TransactionalEventWriter, tenant_id: Uuid, ids: &[Uuid],
            ) -> Result<Vec<Model>, FlexError> {
                flex::validate_field_definition_reorder_request(ids)?;
                let txn = Self::begin_definition_write_with_admission(
                    db, tenant_id, &flex::registry::DetachedFieldDefinitionWriteAdmission,
                ).await?;
                let (rows, _) = Self::reorder_in_admitted_tx(&txn, events, tenant_id, None, ids).await?;
                txn.commit().await.map_err(|error| FlexError::Database(error.to_string()))?;
                Ok(rows)
            }

            pub(crate) async fn list_for_update_in_tx(
                txn: &sea_orm::DatabaseTransaction, tenant_id: Uuid,
            ) -> Result<Vec<Model>, FlexError> {
                use sea_orm::ConnectionTrait;
                let query = Entity::find()
                    .filter(Column::TenantId.eq(tenant_id))
                    .order_by_asc(Column::Id)
                    .limit((flex::registry::MAX_TOTAL_ATTACHED_FIELDS + 1) as u64);
                let rows = match txn.get_database_backend() {
                    sea_orm::DatabaseBackend::Postgres | sea_orm::DatabaseBackend::MySql => {
                        query.lock_exclusive().all(txn).await
                    }
                    _ => query.all(txn).await,
                }
                .map_err(|error| FlexError::Database(error.to_string()))?;
                flex::registry::validate_field_definition_total_read($donor, rows.len())?;
                Ok(rows)
            }

            pub(crate) async fn reorder_in_admitted_tx(
                txn: &sea_orm::DatabaseTransaction, events: &dyn TransactionalEventWriter, tenant_id: Uuid, actor_id: Option<Uuid>, ids: &[Uuid],
            ) -> Result<(Vec<Model>, Vec<EventEnvelope>), FlexError> {
                flex::validate_field_definition_reorder_request(ids)?;
                let rows = Self::list_for_update_in_tx(txn, tenant_id).await?;
                let existing_ids = rows
                    .iter()
                    .map(|row| row.id)
                    .collect::<std::collections::HashSet<_>>();
                flex::validate_field_definition_reorder_coverage(ids, &existing_ids)?;

                let mut rows_by_id = rows
                    .into_iter()
                    .map(|row| (row.id, row))
                    .collect::<std::collections::HashMap<_, _>>();
                let mut result = Vec::with_capacity(ids.len());
                let mut envelopes = Vec::with_capacity(ids.len());
                for (position, id) in ids.iter().copied().enumerate() {
                    let Some(row) = rows_by_id.remove(&id) else {
                        // Coverage validation above proved the id is in the locked set.
                        return Err(FlexError::NotFound(id));
                    };
                    let next_timestamp = flex::registry::next_field_definition_timestamp(row.updated_at)?;
                    let mut model: ActiveModel = row.into();
                    model.position = Set(position as i32);
                    model.updated_at = Set(next_timestamp);
                    let updated = model
                        .update(txn)
                        .await
                        .map_err(|error| FlexError::Database(error.to_string()))?;
                    let event = flex::field_definition_updated_event(tenant_id, actor_id, $donor, updated.field_key.clone());
                    crate::services::field_definition_event::persist(events, txn, event.clone()).await?;
                    envelopes.push(event);
                    result.push(updated);
                }

                Ok((result, envelopes))
            }

            /// List all definitions (including inactive) for a tenant, ordered by position.
            pub async fn list_all(
                db: &DatabaseConnection,
                tenant_id: Uuid,
            ) -> Result<Vec<Model>, FlexError> {
                let rows = Entity::find()
                    .filter(Column::TenantId.eq(tenant_id))
                    .order_by_asc(Column::Position)
                    .order_by_asc(Column::FieldKey)
                    .limit((flex::registry::MAX_TOTAL_ATTACHED_FIELDS + 1) as u64)
                    .all(db)
                    .await
                    .map_err(|e| FlexError::Database(e.to_string()))?;
                flex::registry::validate_field_definition_total_read($donor, rows.len())?;
                Ok(rows)
            }

            /// Bounded active schema read, including one overflow sentinel row.
            pub async fn list_active<C: sea_orm::ConnectionTrait>(
                db: &C,
                tenant_id: Uuid,
            ) -> Result<Vec<Model>, FlexError> {
                Entity::find_active_by_tenant(db, tenant_id)
                    .await
                    .map_err(|error| FlexError::Database(error.to_string()))
            }

            /// Find a single definition by id (tenant-scoped).
            pub async fn find_by_id(
                db: &DatabaseConnection,
                tenant_id: Uuid,
                id: Uuid,
            ) -> Result<Option<Model>, FlexError> {
                Entity::find_by_id(id)
                    .filter(Column::TenantId.eq(tenant_id))
                    .one(db)
                    .await
                    .map_err(|e| FlexError::Database(e.to_string()))
            }
        }
    };
}
pub(crate) use define_historical_field_service;

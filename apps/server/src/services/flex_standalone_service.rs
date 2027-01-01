//! Canonical SeaORM-backed adapter implementation of `flex::FlexStandaloneService`.
//!
//! Owns transactional parent/localized persistence and Translation change evidence in the same
//! database transaction and serialization law.

use std::collections::{HashMap, HashSet};

use async_trait::async_trait;
use flex::{
    FlexSchemaTranslationChangeLifecycle, FlexSchemaTranslationError,
    flex_schema_translation_deleted_revision, record_flex_schema_translation_change_in_tx,
    validate_create_entry_command, validate_create_schema_command,
    validate_optional_standalone_uuid, validate_standalone_uuid, validate_update_entry_command,
    validate_update_schema_command,
};
use rustok_api::{
    PLATFORM_FALLBACK_LOCALE, build_locale_candidates, locale_tags_match, normalize_locale_tag,
};
use rustok_core::events::TransactionalEventWriter;
use rustok_core::field_schema::{
    CustomFieldsSchema, FieldDefinition, FlexError, StoredFieldValueVerification,
};
use rustok_tenant_ports::SharedTenantLocalePolicyTransactionPort;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    DatabaseTransaction, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, QuerySelect,
    TransactionTrait,
};
use serde_json::Value as JsonValue;
use std::sync::Arc;
use uuid::Uuid;

use crate::models::{
    flex_entries, flex_entry_localized_values, flex_schema_translations, flex_schemas,
};
use crate::services::flex_schema_translation_owner::resource_revision;

pub struct FlexStandaloneSeaOrmService {
    db: DatabaseConnection,
    events: Arc<dyn TransactionalEventWriter>,
    write_admission: StandaloneWriteAdmission,
    locales: Option<SharedTenantLocalePolicyTransactionPort<DatabaseTransaction>>,
}

enum StandaloneWriteAdmission {
    // Explicit isolated persistence adapter for detached embedders and tests.
    Detached,
    // A serving adapter must never fall back to detached admission.
    Serving(Option<rustok_core::ModuleRegistry>),
}

struct PreparedStandaloneEntryWrite {
    shared_data: JsonValue,
    localized_data: Option<JsonValue>,
}

impl FlexStandaloneSeaOrmService {
    /// Detached persistence adapter. Serving REST/GraphQL must use
    /// `new_governed` to bind the host's static module authority.
    pub fn new(
        db: DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        locales: Option<SharedTenantLocalePolicyTransactionPort<DatabaseTransaction>>,
    ) -> Self {
        Self {
            db,
            events,
            write_admission: StandaloneWriteAdmission::Detached,
            locales,
        }
    }

    pub(crate) fn new_governed(
        db: DatabaseConnection,
        events: Arc<dyn TransactionalEventWriter>,
        registry: Option<rustok_core::ModuleRegistry>,
        locales: Option<SharedTenantLocalePolicyTransactionPort<DatabaseTransaction>>,
    ) -> Self {
        Self {
            db,
            events,
            write_admission: StandaloneWriteAdmission::Serving(registry),
            locales,
        }
    }

    async fn begin_write(&self, tenant_id: Uuid) -> Result<DatabaseTransaction, FlexError> {
        let registry = match &self.write_admission {
            StandaloneWriteAdmission::Detached => {
                return self
                    .db
                    .begin()
                    .await
                    .map_err(|error| FlexError::Database(error.to_string()));
            }
            StandaloneWriteAdmission::Serving(Some(registry)) => registry,
            StandaloneWriteAdmission::Serving(None) => {
                return Err(FlexError::Database(
                    "Flex write authority is unavailable".into(),
                ));
            }
        };
        super::effective_module_policy::begin_governed_flex_write(
            &self.db, registry, tenant_id, None, false,
        )
        .await
    }

    async fn tenant_default_locale_on(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<String, FlexError> {
        let provider = self
            .locales
            .as_ref()
            .ok_or_else(|| FlexError::Database("Tenant locale authority is unavailable".into()))?;
        let projection = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            provider.read_on(txn, tenant_id),
        )
        .await
        .map_err(|_| FlexError::Database("Tenant locale authority timed out".into()))?
        .map_err(|error| FlexError::Database(error.to_string()))?;
        let policy = projection
            .into_validated_policy(tenant_id)
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(policy.default_locale.as_str().to_owned())
    }

    async fn get_schema_or_not_found(
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        schema_id: Uuid,
    ) -> Result<flex_schemas::Model, FlexError> {
        flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .one(txn)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?
            .ok_or(FlexError::NotFound(schema_id))
    }

    pub fn select_schema_translation<'a>(
        translations: &'a [flex_schema_translations::Model],
        preferred_locale: &str,
    ) -> Option<&'a flex_schema_translations::Model> {
        select_schema_translation(translations, preferred_locale)
    }

    async fn load_schema_translation_map(
        txn: &DatabaseTransaction,
        schema_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<flex_schema_translations::Model>>, FlexError> {
        if schema_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let rows = flex_schema_translations::Entity::find()
            .filter(flex_schema_translations::Column::SchemaId.is_in(schema_ids.iter().copied()))
            .order_by_asc(flex_schema_translations::Column::SchemaId)
            .order_by_asc(flex_schema_translations::Column::Locale)
            .all(txn)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;

        let mut by_schema_id: HashMap<Uuid, Vec<flex_schema_translations::Model>> = HashMap::new();
        for row in rows {
            by_schema_id.entry(row.schema_id).or_default().push(row);
        }

        Ok(by_schema_id)
    }

    pub fn select_entry_localization<'a>(
        items: &'a [flex_entry_localized_values::Model],
        preferred_locale: &str,
        schema: &CustomFieldsSchema,
    ) -> Option<&'a flex_entry_localized_values::Model> {
        let active_localized: HashSet<&str> = schema
            .active_definitions()
            .into_iter()
            .filter(|field| field.is_localized)
            .map(|field| field.field_key.as_str())
            .collect();
        if active_localized.is_empty() {
            return None;
        }
        // An archive-only locale is not a usable live translation. A malformed
        // selected row is still passed through so the view returns an error.
        let eligible = |item: &flex_entry_localized_values::Model| {
            item.data.as_object().is_none_or(|values| {
                values
                    .keys()
                    .any(|key| active_localized.contains(key.as_str()))
            })
        };
        let candidates = build_locale_candidates(
            [Some(preferred_locale), Some(PLATFORM_FALLBACK_LOCALE)],
            true,
        );

        for candidate in candidates {
            if let Some(row) = items
                .iter()
                .find(|item| eligible(item) && locale_tags_match(&item.locale, &candidate))
            {
                return Some(row);
            }
        }

        items.iter().find(|item| eligible(item))
    }

    pub fn select_exact_entry_localization<'a>(
        items: &'a [flex_entry_localized_values::Model],
        locale: &str,
    ) -> Option<&'a flex_entry_localized_values::Model> {
        items
            .iter()
            .find(|item| locale_tags_match(&item.locale, locale))
    }

    async fn load_entry_localization_map<C: ConnectionTrait>(
        db: &C,
        tenant_id: Uuid,
        entry_ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Vec<flex_entry_localized_values::Model>>, FlexError> {
        if entry_ids.is_empty() {
            return Ok(HashMap::new());
        }

        let rows = flex_entry_localized_values::Entity::find()
            .filter(flex_entry_localized_values::Column::TenantId.eq(tenant_id))
            .filter(flex_entry_localized_values::Column::EntryId.is_in(entry_ids.iter().copied()))
            .order_by_asc(flex_entry_localized_values::Column::EntryId)
            .order_by_asc(flex_entry_localized_values::Column::Locale)
            .all(db)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;

        let mut by_entry_id: HashMap<Uuid, Vec<flex_entry_localized_values::Model>> =
            HashMap::new();
        for row in rows {
            by_entry_id.entry(row.entry_id).or_default().push(row);
        }

        Ok(by_entry_id)
    }
}

#[async_trait]
impl flex::FlexStandaloneService for FlexStandaloneSeaOrmService {
    async fn list_schemas(&self, tenant_id: Uuid) -> Result<Vec<flex::FlexSchemaView>, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        let txn = super::read_snapshot::begin_read_snapshot(&self.db)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        let preferred_locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let rows = flex_schemas::Entity::find()
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .order_by_asc(flex_schemas::Column::Slug)
            .all(&txn)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;

        let schema_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let translations = Self::load_schema_translation_map(&txn, &schema_ids).await?;

        let views = rows
            .into_iter()
            .map(|row| {
                let translation = translations
                    .get(&row.id)
                    .and_then(|items| Self::select_schema_translation(items, &preferred_locale));
                flex::standalone_schema_view_from_source(&row, translation)
            })
            .collect::<Result<Vec<_>, _>>()?;
        txn.commit()
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        Ok(views)
    }

    async fn find_schema(
        &self,
        tenant_id: Uuid,
        schema_id: Uuid,
    ) -> Result<Option<flex::FlexSchemaView>, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;
        let txn = super::read_snapshot::begin_read_snapshot(&self.db)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        let preferred_locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let row = flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .one(&txn)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;

        let Some(row) = row else {
            txn.commit()
                .await
                .map_err(|e| FlexError::Database(e.to_string()))?;
            return Ok(None);
        };

        let translations = Self::load_schema_translation_map(&txn, &[row.id]).await?;
        let translation = translations
            .get(&row.id)
            .and_then(|items| Self::select_schema_translation(items, &preferred_locale));

        let view = flex::standalone_schema_view_from_source(&row, translation)?;
        txn.commit()
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        Ok(Some(view))
    }

    async fn create_schema(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: flex::CreateFlexSchemaCommand,
    ) -> Result<flex::FlexSchemaView, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_optional_standalone_uuid(actor_id, "actor_id")?;
        validate_create_schema_command(&input)?;

        let txn = self.begin_write(tenant_id).await?;
        let locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let schema_id = rustok_core::generate_id();
        let row = flex_schemas::ActiveModel {
            id: Set(schema_id),
            tenant_id: Set(tenant_id),
            slug: Set(input.slug),
            fields_config: Set(flex::serialize_standalone_fields_config(
                input.fields_config,
            )?),
            settings: Set(input.settings.unwrap_or_else(|| serde_json::json!({}))),
            is_active: Set(input.is_active.unwrap_or(true)),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&txn)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;
        let translation = upsert_schema_translation_on(
            &txn,
            row.id,
            &locale,
            &row.slug,
            Some(input.name),
            input.description,
        )
        .await?;
        let translations = load_schema_translations_on(&txn, row.id).await?;
        let revision = resource_revision(&row, &translations);
        let event = flex::flex_schema_created_event(tenant_id, actor_id, row.id, row.slug.clone());
        record_flex_schema_translation_change_in_tx(
            &txn,
            event.id,
            tenant_id,
            row.id,
            &revision,
            FlexSchemaTranslationChangeLifecycle::from_is_active(row.is_active),
        )
        .await
        .map_err(journal_error)?;
        let view = flex::standalone_schema_view_from_source(&row, Some(&translation))?;
        crate::services::field_definition_event::persist(self.events.as_ref(), &txn, event).await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;

        Ok(view)
    }

    async fn update_schema(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        schema_id: Uuid,
        input: flex::UpdateFlexSchemaCommand,
    ) -> Result<flex::FlexSchemaView, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_optional_standalone_uuid(actor_id, "actor_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;
        validate_update_schema_command(&input)?;

        let txn = self.begin_write(tenant_id).await?;
        let locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let row = flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(schema_id))?;
        let translations_before = load_schema_translations_on(&txn, schema_id).await?;
        let before_revision = resource_revision(&row, &translations_before);
        if let Some(fields_config) = &input.fields_config {
            let before = flex::parse_standalone_fields_config(row.fields_config.clone())?;
            // Schema row is locked before any entry writer can lock its entry;
            // a genuinely empty schema can be redesigned without data migration.
            let has_entries = flex_entries::Entity::find()
                .filter(flex_entries::Column::TenantId.eq(tenant_id))
                .filter(flex_entries::Column::SchemaId.eq(schema_id))
                .select_only()
                .column(flex_entries::Column::Id)
                .into_tuple::<Uuid>()
                .one(&txn)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?
                .is_some();
            let verification = flex::standalone::plan_standalone_schema_evolution(
                &before,
                fields_config,
                has_entries,
                input.verify_existing_values,
            )?;
            if !verification.is_empty() {
                verify_standalone_existing_values(&txn, tenant_id, schema_id, verification).await?;
            }
        }
        let mut model: flex_schemas::ActiveModel = row.into();

        if let Some(fields_config) = input.fields_config {
            model.fields_config = Set(flex::serialize_standalone_fields_config(fields_config)?);
        }
        if let Some(settings) = input.settings {
            model.settings = Set(settings);
        }
        if let Some(is_active) = input.is_active {
            model.is_active = Set(is_active);
        }
        let updated = model
            .update(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;

        if input.name.is_some() || input.description.is_some() {
            upsert_schema_translation_on(
                &txn,
                updated.id,
                &locale,
                &updated.slug,
                input.name,
                input.description,
            )
            .await?;
        }
        let translations_after = load_schema_translations_on(&txn, updated.id).await?;
        let after_revision = resource_revision(&updated, &translations_after);
        let event =
            flex::flex_schema_updated_event(tenant_id, actor_id, updated.id, updated.slug.clone());
        if before_revision != after_revision {
            record_flex_schema_translation_change_in_tx(
                &txn,
                event.id,
                tenant_id,
                updated.id,
                &after_revision,
                FlexSchemaTranslationChangeLifecycle::from_is_active(updated.is_active),
            )
            .await
            .map_err(journal_error)?;
        }

        let translation = select_schema_translation(&translations_after, &locale).cloned();
        let view = flex::standalone_schema_view_from_source(&updated, translation.as_ref())?;
        crate::services::field_definition_event::persist(self.events.as_ref(), &txn, event).await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(view)
    }

    async fn delete_schema(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        schema_id: Uuid,
    ) -> Result<(), FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_optional_standalone_uuid(actor_id, "actor_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;

        let txn = self.begin_write(tenant_id).await?;
        flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(schema_id))?;

        let event = flex::flex_schema_deleted_event(tenant_id, actor_id, schema_id);
        flex_schemas::Entity::delete_by_id(schema_id)
            .exec(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        let revision = flex_schema_translation_deleted_revision(event.id, schema_id);
        record_flex_schema_translation_change_in_tx(
            &txn,
            event.id,
            tenant_id,
            schema_id,
            &revision,
            FlexSchemaTranslationChangeLifecycle::Deleted,
        )
        .await
        .map_err(journal_error)?;
        crate::services::field_definition_event::persist(self.events.as_ref(), &txn, event).await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(())
    }

    async fn list_entries(
        &self,
        tenant_id: Uuid,
        schema_id: Uuid,
    ) -> Result<Vec<flex::FlexEntryView>, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;
        let txn = super::read_snapshot::begin_read_snapshot(&self.db)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        let preferred_locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let schema = Self::get_schema_or_not_found(&txn, tenant_id, schema_id).await?;
        let custom_fields_schema = schema.build_custom_fields_schema()?;

        let rows = flex_entries::Entity::find()
            .filter(flex_entries::Column::TenantId.eq(tenant_id))
            .filter(flex_entries::Column::SchemaId.eq(schema_id))
            .order_by_asc(flex_entries::Column::CreatedAt)
            .order_by_asc(flex_entries::Column::Id)
            .all(&txn)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;

        let entry_ids: Vec<Uuid> = rows.iter().map(|row| row.id).collect();
        let localized = Self::load_entry_localization_map(&txn, tenant_id, &entry_ids).await?;

        let views = rows
            .into_iter()
            .map(|row| {
                let localized_data = localized
                    .get(&row.id)
                    .and_then(|items| {
                        Self::select_entry_localization(
                            items,
                            &preferred_locale,
                            &custom_fields_schema,
                        )
                    })
                    .map(|item| &item.data);
                flex::standalone_entry_view_from_source(&row, localized_data, &custom_fields_schema)
            })
            .collect::<Result<Vec<_>, _>>()?;
        txn.commit()
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        Ok(views)
    }

    async fn find_entry(
        &self,
        tenant_id: Uuid,
        schema_id: Uuid,
        entry_id: Uuid,
    ) -> Result<Option<flex::FlexEntryView>, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;
        validate_standalone_uuid(entry_id, "entry_id")?;
        let txn = super::read_snapshot::begin_read_snapshot(&self.db)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        let preferred_locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let schema = Self::get_schema_or_not_found(&txn, tenant_id, schema_id).await?;
        let custom_fields_schema = schema.build_custom_fields_schema()?;
        let row = flex_entries::Entity::find_by_id(entry_id)
            .filter(flex_entries::Column::TenantId.eq(tenant_id))
            .filter(flex_entries::Column::SchemaId.eq(schema_id))
            .one(&txn)
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;

        let Some(row) = row else {
            txn.commit()
                .await
                .map_err(|e| FlexError::Database(e.to_string()))?;
            return Ok(None);
        };

        let localized = Self::load_entry_localization_map(&txn, tenant_id, &[row.id]).await?;
        let localized_data = localized
            .get(&row.id)
            .and_then(|items| {
                Self::select_entry_localization(items, &preferred_locale, &custom_fields_schema)
            })
            .map(|item| &item.data);

        let view =
            flex::standalone_entry_view_from_source(&row, localized_data, &custom_fields_schema)?;
        txn.commit()
            .await
            .map_err(|e| FlexError::Database(e.to_string()))?;
        Ok(Some(view))
    }

    async fn create_entry(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        input: flex::CreateFlexEntryCommand,
    ) -> Result<flex::FlexEntryView, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_optional_standalone_uuid(actor_id, "actor_id")?;
        validate_create_entry_command(&input)?;

        let txn = self.begin_write(tenant_id).await?;
        let locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let schema = flex_schemas::Entity::find_by_id(input.schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(input.schema_id))?;
        if !schema.is_active {
            return Err(FlexError::InvalidFieldKey(
                "cannot write an inactive Flex schema".into(),
            ));
        }
        let custom_fields_schema = schema.build_custom_fields_schema()?;
        flex::standalone::validate_standalone_entry_patch(&custom_fields_schema, &input.data)?;
        let PreparedStandaloneEntryWrite {
            shared_data,
            localized_data,
        } = prepare_entry_write(&custom_fields_schema, input.data)?;

        let row = flex_entries::ActiveModel {
            id: Set(rustok_core::generate_id()),
            tenant_id: Set(tenant_id),
            schema_id: Set(input.schema_id),
            entity_type: Set(input.entity_type),
            entity_id: Set(input.entity_id),
            data: Set(shared_data),
            status: Set(input.status.unwrap_or_else(|| "draft".to_string())),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&txn)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;
        let localized_data =
            upsert_entry_localization_on(&txn, row.id, tenant_id, &locale, localized_data).await?;
        crate::services::field_definition_event::persist(
            self.events.as_ref(),
            &txn,
            flex::flex_entry_created_event(
                tenant_id,
                actor_id,
                row.schema_id,
                row.id,
                row.entity_type.clone(),
                row.entity_id,
            ),
        )
        .await?;
        let view = flex::standalone_entry_view_from_source(
            &row,
            localized_data.as_ref(),
            &custom_fields_schema,
        )?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;

        Ok(view)
    }

    async fn update_entry(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        schema_id: Uuid,
        entry_id: Uuid,
        input: flex::UpdateFlexEntryCommand,
    ) -> Result<flex::FlexEntryView, FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_optional_standalone_uuid(actor_id, "actor_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;
        validate_standalone_uuid(entry_id, "entry_id")?;
        validate_update_entry_command(&input)?;

        let txn = self.begin_write(tenant_id).await?;
        let locale = self.tenant_default_locale_on(&txn, tenant_id).await?;
        let schema = flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(schema_id))?;
        if !schema.is_active {
            return Err(FlexError::InvalidFieldKey(
                "cannot write an inactive Flex schema".into(),
            ));
        }
        let row = flex_entries::Entity::find_by_id(entry_id)
            .filter(flex_entries::Column::TenantId.eq(tenant_id))
            .filter(flex_entries::Column::SchemaId.eq(schema_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(entry_id))?;

        let existing_row = row.clone();
        let mut model: flex_entries::ActiveModel = row.into();
        let custom_fields_schema = schema.build_custom_fields_schema()?;
        let mut resolved_localized_data: Option<JsonValue> = None;

        if let Some(data) = input.data {
            flex::standalone::validate_standalone_entry_patch(&custom_fields_schema, &data)?;
            let existing_localized =
                Self::load_entry_localization_map(&txn, tenant_id, &[entry_id]).await?;
            let existing_localized_data = existing_localized
                .get(&entry_id)
                .and_then(|items| Self::select_exact_entry_localization(items, &locale))
                .map(|item| item.data.clone())
                .unwrap_or_else(|| serde_json::json!({}));
            // Standalone patches use the same bounded exact-locale merge as
            // attached donors. Historical orphan/archived values stay in their
            // original storage bucket rather than being stripped on an edit.
            let prepared = rustok_core::field_schema::attached_values::prepare_attached_values_update_from_values(
                custom_fields_schema.clone(), &locale, &existing_row.data, existing_localized_data,
                Some(data),
            )?;
            model.data = Set(prepared.metadata.unwrap_or_else(|| serde_json::json!({})));
            if let Some(localized_data) = prepared.localized_values {
                resolved_localized_data = upsert_entry_localization_on(
                    &txn,
                    entry_id,
                    tenant_id,
                    &locale,
                    Some(localized_data),
                )
                .await?;
            }
        }

        if let Some(status) = input.status {
            model.status = Set(status);
        }

        let updated = model
            .update(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if resolved_localized_data.is_none() {
            let localized =
                Self::load_entry_localization_map(&txn, tenant_id, &[updated.id]).await?;
            resolved_localized_data = localized
                .get(&updated.id)
                .and_then(|items| Self::select_exact_entry_localization(items, &locale))
                .map(|item| item.data.clone());
        }
        crate::services::field_definition_event::persist(
            self.events.as_ref(),
            &txn,
            flex::flex_entry_updated_event(tenant_id, actor_id, updated.schema_id, updated.id),
        )
        .await?;
        let view = flex::standalone_entry_view_from_source(
            &updated,
            resolved_localized_data.as_ref(),
            &custom_fields_schema,
        )?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;

        Ok(view)
    }

    async fn delete_entry(
        &self,
        tenant_id: Uuid,
        actor_id: Option<Uuid>,
        schema_id: Uuid,
        entry_id: Uuid,
    ) -> Result<(), FlexError> {
        validate_standalone_uuid(tenant_id, "tenant_id")?;
        validate_optional_standalone_uuid(actor_id, "actor_id")?;
        validate_standalone_uuid(schema_id, "schema_id")?;
        validate_standalone_uuid(entry_id, "entry_id")?;

        let txn = self.begin_write(tenant_id).await?;
        flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(schema_id))?;
        let row = flex_entries::Entity::find_by_id(entry_id)
            .filter(flex_entries::Column::TenantId.eq(tenant_id))
            .filter(flex_entries::Column::SchemaId.eq(schema_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?
            .ok_or(FlexError::NotFound(entry_id))?;

        flex_entries::Entity::delete_by_id(row.id)
            .exec(&txn)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        crate::services::field_definition_event::persist(
            self.events.as_ref(),
            &txn,
            flex::flex_entry_deleted_event(tenant_id, actor_id, row.schema_id, row.id),
        )
        .await?;
        txn.commit()
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        Ok(())
    }
}

async fn load_schema_translations_on<C>(
    db: &C,
    schema_id: Uuid,
) -> Result<Vec<flex_schema_translations::Model>, FlexError>
where
    C: ConnectionTrait,
{
    flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.eq(schema_id))
        .order_by_asc(flex_schema_translations::Column::Locale)
        .all(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))
}

async fn upsert_schema_translation_on<C>(
    db: &C,
    schema_id: Uuid,
    locale: &str,
    slug_fallback: &str,
    name: Option<String>,
    description: Option<String>,
) -> Result<flex_schema_translations::Model, FlexError>
where
    C: ConnectionTrait,
{
    let existing = flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.eq(schema_id))
        .filter(flex_schema_translations::Column::Locale.eq(locale))
        .one(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;
    match existing {
        Some(row) => {
            let mut model: flex_schema_translations::ActiveModel = row.into();
            if let Some(name) = name {
                model.name = Set(name);
            }
            if let Some(description) = description {
                model.description = Set(Some(description));
            }
            model
                .update(db)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))
        }
        None => flex_schema_translations::ActiveModel {
            schema_id: Set(schema_id),
            locale: Set(locale.to_string()),
            name: Set(name.unwrap_or_else(|| slug_fallback.to_string())),
            description: Set(description),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string())),
    }
}

async fn upsert_entry_localization_on(
    db: &DatabaseTransaction,
    entry_id: Uuid,
    tenant_id: Uuid,
    locale: &str,
    data: Option<JsonValue>,
) -> Result<Option<JsonValue>, FlexError> {
    let locale =
        normalize_locale_tag(locale).ok_or_else(|| FlexError::InvalidLocale(locale.to_string()))?;
    if data.as_ref().is_some_and(|value| !value.is_object()) {
        return Err(FlexError::InvalidFieldKey(
            "standalone localized data must be an object".into(),
        ));
    }
    let existing = flex_entry_localized_values::Entity::find()
        .filter(flex_entry_localized_values::Column::EntryId.eq(entry_id))
        .filter(flex_entry_localized_values::Column::TenantId.eq(tenant_id))
        .filter(flex_entry_localized_values::Column::Locale.eq(locale.as_str()))
        .one(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;

    let Some(data) = data.filter(|value| !is_empty_object(value)) else {
        if let Some(row) = existing {
            let model: flex_entry_localized_values::ActiveModel = row.into();
            model
                .delete(db)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?;
        }
        return Ok(None);
    };

    match existing {
        Some(row) => {
            let mut model: flex_entry_localized_values::ActiveModel = row.into();
            model.data = Set(data.clone());
            model.tenant_id = Set(tenant_id);
            model
                .update(db)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?;
        }
        None => {
            flex_entry_localized_values::ActiveModel {
                entry_id: Set(entry_id),
                locale: Set(locale),
                tenant_id: Set(tenant_id),
                data: Set(data.clone()),
                created_at: sea_orm::ActiveValue::NotSet,
                updated_at: sea_orm::ActiveValue::NotSet,
            }
            .insert(db)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        }
    }
    Ok(Some(data))
}

/// Complete exact-storage scan protected by the schema row lock. All native
/// entry writers (including Translation) must acquire that lock first.
async fn verify_standalone_existing_values(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    schema_id: Uuid,
    candidates: Vec<FieldDefinition>,
) -> Result<(), FlexError> {
    let mut verification = StoredFieldValueVerification::new(candidates)?;
    let page_size = StoredFieldValueVerification::PAGE_SIZE;
    let entries = flex_entries::Entity::find()
        .filter(flex_entries::Column::TenantId.eq(tenant_id))
        .filter(flex_entries::Column::SchemaId.eq(schema_id))
        .order_by_asc(flex_entries::Column::Id)
        .paginate(txn, page_size);
    let mut page = 0;
    loop {
        let rows = entries
            .fetch_page(page)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            verification.observe(&row.data, false)?;
        }
        page += 1;
    }
    let scoped_entries = sea_orm::sea_query::Query::select()
        .column(flex_entries::Column::Id)
        .from(flex_entries::Entity)
        .and_where(flex_entries::Column::TenantId.eq(tenant_id))
        .and_where(flex_entries::Column::SchemaId.eq(schema_id))
        .to_owned();
    let localized = flex_entry_localized_values::Entity::find()
        .filter(flex_entry_localized_values::Column::TenantId.eq(tenant_id))
        .filter(flex_entry_localized_values::Column::EntryId.in_subquery(scoped_entries))
        .order_by_asc(flex_entry_localized_values::Column::EntryId)
        .order_by_asc(flex_entry_localized_values::Column::Locale)
        .paginate(txn, page_size);
    let mut page = 0;
    loop {
        let rows = localized
            .fetch_page(page)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        if rows.is_empty() {
            break;
        }
        for row in rows {
            verification.observe(&row.data, true)?;
        }
        page += 1;
    }
    Ok(())
}

fn prepare_entry_write(
    custom_fields_schema: &CustomFieldsSchema,
    data: JsonValue,
) -> Result<PreparedStandaloneEntryWrite, FlexError> {
    let localized_keys = flex::standalone_localized_field_keys(custom_fields_schema);
    let normalized = flex::normalize_and_validate_standalone_entry(custom_fields_schema, data)?;
    let (shared, localized) = flex::split_standalone_entry_data(&normalized, &localized_keys);
    Ok(PreparedStandaloneEntryWrite {
        shared_data: JsonValue::Object(shared),
        localized_data: if localized.is_empty() {
            None
        } else {
            Some(JsonValue::Object(localized))
        },
    })
}

fn is_empty_object(value: &JsonValue) -> bool {
    value.as_object().is_some_and(|object| object.is_empty())
}

fn select_schema_translation<'a>(
    translations: &'a [flex_schema_translations::Model],
    preferred_locale: &str,
) -> Option<&'a flex_schema_translations::Model> {
    let candidates = build_locale_candidates(
        [Some(preferred_locale), Some(PLATFORM_FALLBACK_LOCALE)],
        true,
    );
    for candidate in candidates {
        if let Some(row) = translations
            .iter()
            .find(|translation| locale_tags_match(&translation.locale, &candidate))
        {
            return Some(row);
        }
    }
    translations.first()
}

fn journal_error(error: FlexSchemaTranslationError) -> FlexError {
    FlexError::Database(format!(
        "Flex schema translation change journal failed: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use super::FlexStandaloneSeaOrmService;
    use crate::models::{
        flex_entries, flex_entry_localized_values, flex_schema_translations, flex_schemas, tenants,
    };
    use chrono::Utc;
    use flex::FlexStandaloneService;
    use rustok_core::field_schema::{FieldDefinition, FieldType};
    use rustok_test_utils::db::setup_test_db;
    use sea_orm::{
        ActiveModelTrait, ColumnTrait, ConnectionTrait, DatabaseConnection, EntityTrait,
        QueryFilter, Set,
    };
    use sea_orm_migration::MigrationTrait;
    use serde_json::json;
    use std::collections::{HashMap, HashSet};
    use uuid::Uuid;

    fn translation(locale: &str, name: &str) -> flex_schema_translations::Model {
        let now = Utc::now().fixed_offset();
        flex_schema_translations::Model {
            schema_id: Uuid::new_v4(),
            locale: locale.to_string(),
            name: name.to_string(),
            description: None,
            created_at: now,
            updated_at: now,
        }
    }

    async fn setup_standalone_test_db() -> DatabaseConnection {
        let db = setup_test_db().await;

        db.execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS tenants (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                slug TEXT NOT NULL UNIQUE,
                domain TEXT,
                settings JSON NOT NULL DEFAULT '{}',
                default_locale TEXT NOT NULL DEFAULT 'en',
                is_active INTEGER NOT NULL DEFAULT 1,
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS tenant_locales (
                tenant_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                name TEXT NOT NULL,
                native_name TEXT NOT NULL,
                is_default INTEGER NOT NULL,
                is_enabled INTEGER NOT NULL,
                fallback_locale TEXT,
                policy_revision INTEGER NOT NULL,
                PRIMARY KEY (tenant_id, locale)
            );
            CREATE TABLE IF NOT EXISTS flex_schemas (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                slug TEXT NOT NULL,
                name TEXT NOT NULL DEFAULT '',
                description TEXT,
                fields_config JSON NOT NULL DEFAULT '[]',
                settings JSON NOT NULL DEFAULT '{}',
                is_active INTEGER NOT NULL DEFAULT 1,
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS flex_schema_translations (
                schema_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                name TEXT NOT NULL,
                description TEXT,
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                PRIMARY KEY (schema_id, locale)
            );
            CREATE TABLE IF NOT EXISTS flex_entries (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                schema_id TEXT NOT NULL,
                entity_type TEXT,
                entity_id TEXT,
                data JSON NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'draft',
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE IF NOT EXISTS flex_entry_localized_values (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                entry_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                data JSON NOT NULL DEFAULT '{}',
                created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            "#,
        )
        .await
        .expect("create tables for standalone flex tests");

        let manager = sea_orm_migration::SchemaManager::new(&db);
        rustok_outbox::SysEventsMigration
            .up(&manager)
            .await
            .expect("create canonical outbox tables for standalone flex tests");

        db
    }

    #[test]
    fn select_schema_translation_prefers_exact_match_then_language_fallback() {
        let translations = vec![
            translation("pt", "Portuguese"),
            translation("en", "English"),
            translation("pt-BR", "Portuguese Brazil"),
        ];

        let selected =
            FlexStandaloneSeaOrmService::select_schema_translation(&translations, "pt-BR")
                .expect("translation must be selected");
        assert_eq!(selected.locale, "pt-BR");

        let selected =
            FlexStandaloneSeaOrmService::select_schema_translation(&translations, "pt-PT")
                .expect("translation must be selected");
        assert_eq!(selected.locale, "pt");
    }

    #[test]
    fn select_schema_translation_falls_back_to_en_then_first_available() {
        let translations = vec![translation("ru", "Russian"), translation("en", "English")];

        let selected =
            FlexStandaloneSeaOrmService::select_schema_translation(&translations, "de-DE")
                .expect("translation must be selected");
        assert_eq!(selected.locale, "en");

        let translations = vec![translation("ru", "Russian")];
        let selected =
            FlexStandaloneSeaOrmService::select_schema_translation(&translations, "de-DE")
                .expect("translation must be selected");
        assert_eq!(selected.locale, "ru");
    }

    fn view_schema() -> rustok_core::field_schema::CustomFieldsSchema {
        rustok_core::field_schema::CustomFieldsSchema::new(vec![
            FieldDefinition {
                field_key: "slug".into(),
                field_type: FieldType::Text,
                label: HashMap::from([("en".into(), "Slug".into())]),
                description: None,
                is_localized: false,
                is_required: false,
                default_value: None,
                validation: None,
                position: 0,
                is_active: true,
            },
            FieldDefinition {
                field_key: "title".into(),
                field_type: FieldType::Text,
                label: HashMap::from([("en".into(), "Title".into())]),
                description: None,
                is_localized: true,
                is_required: false,
                default_value: None,
                validation: None,
                position: 1,
                is_active: true,
            },
        ])
    }

    #[test]
    fn entry_to_view_prefers_parallel_localized_row_and_keeps_shared_fields() {
        let now = Utc::now().fixed_offset();
        let row = flex_entries::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            schema_id: Uuid::new_v4(),
            entity_type: None,
            entity_id: None,
            data: json!({"slug": "landing", "title": "legacy"}),
            status: "draft".to_string(),
            created_at: now,
            updated_at: now,
        };
        let view = flex::standalone_entry_view_from_source(
            &row,
            Some(&json!({"title": "Привет", "slug":"wrong scope", "orphan":"hidden"})),
            &view_schema(),
        )
        .unwrap();

        assert_eq!(view.data, json!({"slug": "landing", "title": "Привет"}));
    }

    #[test]
    fn entry_to_view_does_not_use_inline_localized_legacy_payload() {
        let now = Utc::now().fixed_offset();
        let row = flex_entries::Model {
            id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            schema_id: Uuid::new_v4(),
            entity_type: None,
            entity_id: None,
            data: json!({"slug": "landing", "title": "legacy"}),
            status: "draft".to_string(),
            created_at: now,
            updated_at: now,
        };
        let view = flex::standalone_entry_view_from_source(&row, None, &view_schema()).unwrap();

        assert_eq!(view.data, json!({"slug": "landing"}));
    }

    #[test]
    fn merge_entry_patch_preserves_omitted_shared_and_localized_values() {
        let localized_keys = HashSet::from([String::from("title")]);
        let merged = flex::merge_standalone_entry_patch(
            &json!({"slug": "landing", "sort_order": 10}),
            Some(&json!({"title": "Привет"})),
            &localized_keys,
            json!({"sort_order": 20}),
        );

        assert_eq!(
            merged,
            json!({"slug": "landing", "sort_order": 20, "title": "Привет"})
        );
    }

    #[test]
    fn merge_entry_patch_allows_explicit_localized_override() {
        let localized_keys = HashSet::from([String::from("title")]);
        let merged = flex::merge_standalone_entry_patch(
            &json!({"slug": "landing"}),
            Some(&json!({"title": "Привет"})),
            &localized_keys,
            json!({"title": "Hello"}),
        );

        assert_eq!(merged, json!({"slug": "landing", "title": "Hello"}));
    }

    async fn seed_test_schema(db: &DatabaseConnection, tenant_id: Uuid, schema_id: Uuid) {
        let now = Utc::now().fixed_offset();
        tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Flex Tenant".to_string()),
            slug: Set(format!("flex-tenant-{tenant_id}")),
            domain: Set(None),
            settings: Set(json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(db)
        .await
        .expect("tenant should insert");
        db.execute_unprepared(
            "INSERT INTO tenant_locales (tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision)
             SELECT id, default_locale, default_locale, default_locale, 1, 1, 0 FROM tenants
             WHERE id NOT IN (SELECT tenant_id FROM tenant_locales)",
        ).await.expect("Tenant locale policy should insert");

        flex_schemas::ActiveModel {
            id: Set(schema_id),
            tenant_id: Set(tenant_id),
            slug: Set("landing".to_string()),
            fields_config: Set(
                flex::serialize_standalone_fields_config(vec![FieldDefinition {
                    field_key: "title".to_string(),
                    field_type: FieldType::Text,
                    label: HashMap::from([("en".to_string(), "Title".to_string())]),
                    description: None,
                    is_localized: false,
                    is_required: false,
                    default_value: None,
                    validation: None,
                    position: 0,
                    is_active: true,
                }])
                .expect("schema fields should serialize"),
            ),
            settings: Set(json!({})),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(db)
        .await
        .expect("schema should insert");
    }

    #[tokio::test]
    async fn governed_write_without_registry_cannot_use_detached_persistence() {
        let db = setup_standalone_test_db().await;
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();
        seed_test_schema(&db, tenant_id, schema_id).await;

        let service = FlexStandaloneSeaOrmService::new_governed(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            None,
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        let result = service
            .create_entry(
                tenant_id,
                None,
                flex::CreateFlexEntryCommand {
                    schema_id,
                    entity_type: None,
                    entity_id: None,
                    data: json!({"title": "Must not persist"}),
                    status: Some("draft".into()),
                },
            )
            .await;
        assert!(matches!(
            result,
            Err(rustok_core::field_schema::FlexError::Database(_))
        ));
        assert!(
            flex_entries::Entity::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            rustok_outbox::SysEvents::find()
                .all(&db)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn create_entry_persists_domain_event_in_same_transaction() {
        let db = setup_standalone_test_db().await;
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();
        seed_test_schema(&db, tenant_id, schema_id).await;

        let service = FlexStandaloneSeaOrmService::new(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        let created = service
            .create_entry(
                tenant_id,
                Some(Uuid::new_v4()),
                flex::CreateFlexEntryCommand {
                    schema_id,
                    entity_type: None,
                    entity_id: None,
                    data: json!({"title": "Atomic"}),
                    status: Some("draft".to_string()),
                },
            )
            .await
            .expect("entry create should succeed");

        let events = rustok_outbox::SysEvents::find()
            .filter(rustok_outbox::entity::Column::EventType.eq("flex.entry.created"))
            .all(&db)
            .await
            .expect("outbox events should load");
        assert_eq!(events.len(), 1);

        let event_entry_id = events[0]
            .payload
            .get("event")
            .and_then(|value| value.get("data"))
            .and_then(|value| value.get("entry_id"))
            .and_then(|value| value.as_str())
            .map(str::to_owned);
        assert_eq!(event_entry_id, Some(created.id.to_string()));
    }

    #[tokio::test]
    async fn create_entry_rolls_back_when_outbox_write_fails() {
        let db = setup_standalone_test_db().await;
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();
        seed_test_schema(&db, tenant_id, schema_id).await;
        db.execute_unprepared("DROP TABLE sys_events")
            .await
            .expect("test must be able to remove outbox table");

        let service = FlexStandaloneSeaOrmService::new(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        let result = service
            .create_entry(
                tenant_id,
                None,
                flex::CreateFlexEntryCommand {
                    schema_id,
                    entity_type: None,
                    entity_id: None,
                    data: json!({"title": "Must Roll Back"}),
                    status: Some("draft".to_string()),
                },
            )
            .await;

        assert!(result.is_err());
        let entries = flex_entries::Entity::find()
            .filter(flex_entries::Column::TenantId.eq(tenant_id))
            .all(&db)
            .await
            .expect("entry lookup should succeed");
        assert!(entries.is_empty());
    }

    #[tokio::test]
    async fn standalone_reads_have_stable_fallbacks_and_entry_order() {
        let db = setup_standalone_test_db().await;
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();
        seed_test_schema(&db, tenant_id, schema_id).await;
        let service = FlexStandaloneSeaOrmService::new(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        // No English copy exists, so the final fallback must use a stable
        // order instead of whichever row the storage optimizer returns first.
        let now = Utc::now().fixed_offset();
        let schema_row = flex_schemas::Entity::find_by_id(schema_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut fields =
            flex::parse_standalone_fields_config(schema_row.fields_config.clone()).unwrap();
        fields[0].is_localized = true;
        let mut schema: flex_schemas::ActiveModel = schema_row.into();
        schema.fields_config = Set(flex::serialize_standalone_fields_config(fields).unwrap());
        schema.update(&db).await.unwrap();
        for (locale, name) in [("ru", "Russian"), ("fr", "French")] {
            flex_schema_translations::ActiveModel {
                schema_id: Set(schema_id),
                locale: Set(locale.into()),
                name: Set(name.into()),
                description: Set(None),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&db)
            .await
            .unwrap();
        }
        let ids = [Uuid::from_u128(20), Uuid::from_u128(10)];
        for entry_id in ids {
            flex_entries::ActiveModel {
                id: Set(entry_id),
                tenant_id: Set(tenant_id),
                schema_id: Set(schema_id),
                entity_type: Set(None),
                entity_id: Set(None),
                data: Set(json!({})),
                status: Set("draft".into()),
                created_at: Set(now),
                updated_at: Set(now),
            }
            .insert(&db)
            .await
            .unwrap();
            for (locale, title) in [("ru", "Russian"), ("fr", "French")] {
                flex_entry_localized_values::ActiveModel {
                    entry_id: Set(entry_id),
                    locale: Set(locale.into()),
                    tenant_id: Set(tenant_id),
                    data: Set(json!({"title": title})),
                    created_at: Set(now),
                    updated_at: Set(now),
                }
                .insert(&db)
                .await
                .unwrap();
            }
        }
        assert_eq!(
            service.list_schemas(tenant_id).await.unwrap()[0].name,
            "French"
        );
        assert_eq!(
            service
                .find_schema(tenant_id, schema_id)
                .await
                .unwrap()
                .unwrap()
                .name,
            "French"
        );

        let entries = service.list_entries(tenant_id, schema_id).await.unwrap();
        assert_eq!(
            entries.iter().map(|entry| entry.id).collect::<Vec<_>>(),
            vec![ids[1], ids[0]]
        );
        for entry in entries {
            assert_eq!(entry.data, json!({"title": "French"}));
            assert_eq!(
                service
                    .find_entry(tenant_id, schema_id, entry.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .data,
                entry.data
            );
        }
        assert!(
            service
                .find_entry(tenant_id, schema_id, Uuid::new_v4())
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn create_entry_moves_localized_values_to_parallel_rows() {
        let db = setup_standalone_test_db().await;
        let service = FlexStandaloneSeaOrmService::new(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();

        let now = Utc::now().fixed_offset();
        tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Flex Tenant".to_string()),
            slug: Set("flex-tenant".to_string()),
            domain: Set(None),
            settings: Set(json!({})),
            default_locale: Set("ru".to_string()),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .expect("tenant should insert");
        db.execute_unprepared(
            "INSERT INTO tenant_locales (tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision)
             SELECT id, default_locale, default_locale, default_locale, 1, 1, 0 FROM tenants
             WHERE id NOT IN (SELECT tenant_id FROM tenant_locales)",
        ).await.expect("Tenant locale policy should insert");

        let fields_config = vec![
            FieldDefinition {
                field_key: "slug".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("ru".to_string(), "Слаг".to_string())]),
                description: None,
                is_localized: false,
                is_required: true,
                default_value: None,
                validation: None,
                position: 0,
                is_active: true,
            },
            FieldDefinition {
                field_key: "title".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("ru".to_string(), "Заголовок".to_string())]),
                description: None,
                is_localized: true,
                is_required: true,
                default_value: None,
                validation: None,
                position: 1,
                is_active: true,
            },
        ];

        flex_schemas::ActiveModel {
            id: Set(schema_id),
            tenant_id: Set(tenant_id),
            slug: Set("landing".to_string()),
            fields_config: Set(flex::serialize_standalone_fields_config(fields_config)
                .expect("serialize schema fields")),
            settings: Set(json!({})),
            is_active: Set(true),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&db)
        .await
        .expect("schema should insert");

        let created = service
            .create_entry(
                tenant_id,
                None,
                flex::CreateFlexEntryCommand {
                    schema_id,
                    entity_type: None,
                    entity_id: None,
                    data: json!({
                        "slug": "landing",
                        "title": "Привет",
                    }),
                    status: Some("published".to_string()),
                },
            )
            .await
            .expect("entry create should succeed");

        assert_eq!(created.data, json!({"slug": "landing", "title": "Привет"}));

        let entry = flex_entries::Entity::find_by_id(created.id)
            .filter(flex_entries::Column::TenantId.eq(tenant_id))
            .one(&db)
            .await
            .expect("query entry")
            .expect("entry should exist");
        assert_eq!(entry.data, json!({"slug": "landing"}));

        let localized = flex_entry_localized_values::Entity::find()
            .filter(flex_entry_localized_values::Column::TenantId.eq(tenant_id))
            .filter(flex_entry_localized_values::Column::EntryId.eq(created.id))
            .all(&db)
            .await
            .expect("query localized");
        assert_eq!(localized.len(), 1);
        assert_eq!(localized[0].locale, "ru");
        assert_eq!(localized[0].data, json!({"title": "Привет"}));
    }

    #[tokio::test]
    async fn update_entry_preserves_omitted_localized_fields_when_patching_shared() {
        let db = setup_standalone_test_db().await;
        let service = FlexStandaloneSeaOrmService::new(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();

        let now = Utc::now().fixed_offset();
        tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Flex Tenant".to_string()),
            slug: Set("flex-tenant".to_string()),
            domain: Set(None),
            settings: Set(json!({})),
            default_locale: Set("ru".to_string()),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .expect("tenant should insert");
        db.execute_unprepared(
            "INSERT INTO tenant_locales (tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision)
             SELECT id, default_locale, default_locale, default_locale, 1, 1, 0 FROM tenants
             WHERE id NOT IN (SELECT tenant_id FROM tenant_locales)",
        ).await.expect("Tenant locale policy should insert");

        let fields_config = vec![
            FieldDefinition {
                field_key: "slug".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("ru".to_string(), "Слаг".to_string())]),
                description: None,
                is_localized: false,
                is_required: true,
                default_value: None,
                validation: None,
                position: 0,
                is_active: true,
            },
            FieldDefinition {
                field_key: "title".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("ru".to_string(), "Заголовок".to_string())]),
                description: None,
                is_localized: true,
                is_required: true,
                default_value: None,
                validation: None,
                position: 1,
                is_active: true,
            },
        ];

        flex_schemas::ActiveModel {
            id: Set(schema_id),
            tenant_id: Set(tenant_id),
            slug: Set("landing".to_string()),
            fields_config: Set(flex::serialize_standalone_fields_config(fields_config)
                .expect("serialize schema fields")),
            settings: Set(json!({})),
            is_active: Set(true),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&db)
        .await
        .expect("schema should insert");

        let created = service
            .create_entry(
                tenant_id,
                None,
                flex::CreateFlexEntryCommand {
                    schema_id,
                    entity_type: None,
                    entity_id: None,
                    data: json!({
                        "slug": "landing",
                        "title": "Привет",
                    }),
                    status: Some("published".to_string()),
                },
            )
            .await
            .expect("entry create should succeed");

        let updated = service
            .update_entry(
                tenant_id,
                None,
                schema_id,
                created.id,
                flex::UpdateFlexEntryCommand {
                    data: Some(json!({"slug": "landing-updated"})),
                    status: None,
                },
            )
            .await
            .expect("entry update should succeed");

        assert_eq!(
            updated.data,
            json!({"slug": "landing-updated", "title": "Привет"})
        );

        let localized = flex_entry_localized_values::Entity::find()
            .filter(flex_entry_localized_values::Column::TenantId.eq(tenant_id))
            .filter(flex_entry_localized_values::Column::EntryId.eq(created.id))
            .all(&db)
            .await
            .expect("query localized");
        assert_eq!(localized.len(), 1);
        assert_eq!(localized[0].locale, "ru");
        assert_eq!(localized[0].data, json!({"title": "Привет"}));
    }

    #[tokio::test]
    async fn update_entry_does_not_seed_default_locale_from_another_locale() {
        let db = setup_standalone_test_db().await;
        let service = FlexStandaloneSeaOrmService::new(
            db.clone(),
            std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone())),
            Some(rustok_tenant::in_process_tenant_locale_policy_transaction_port()),
        );
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();
        let entry_id = Uuid::new_v4();

        let now = Utc::now().fixed_offset();
        tenants::ActiveModel {
            id: Set(tenant_id),
            name: Set("Flex Tenant".to_string()),
            slug: Set("flex-tenant-exact-update".to_string()),
            domain: Set(None),
            settings: Set(json!({})),
            default_locale: Set("en".to_string()),
            is_active: Set(true),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .expect("tenant should insert");
        db.execute_unprepared(
            "INSERT INTO tenant_locales (tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision)
             SELECT id, default_locale, default_locale, default_locale, 1, 1, 0 FROM tenants
             WHERE id NOT IN (SELECT tenant_id FROM tenant_locales)",
        ).await.expect("Tenant locale policy should insert");

        let fields_config = vec![
            FieldDefinition {
                field_key: "slug".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("en".to_string(), "Slug".to_string())]),
                description: None,
                is_localized: false,
                is_required: false,
                default_value: None,
                validation: None,
                position: 0,
                is_active: true,
            },
            FieldDefinition {
                field_key: "title".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("en".to_string(), "Title".to_string())]),
                description: None,
                is_localized: true,
                is_required: false,
                default_value: None,
                validation: None,
                position: 1,
                is_active: true,
            },
            FieldDefinition {
                field_key: "tagline".to_string(),
                field_type: FieldType::Text,
                label: HashMap::from([("en".to_string(), "Tagline".to_string())]),
                description: None,
                is_localized: true,
                is_required: false,
                default_value: None,
                validation: None,
                position: 2,
                is_active: true,
            },
        ];

        flex_schemas::ActiveModel {
            id: Set(schema_id),
            tenant_id: Set(tenant_id),
            slug: Set("landing_form_exact_update".to_string()),
            fields_config: Set(flex::serialize_standalone_fields_config(fields_config)
                .expect("serialize schema fields")),
            settings: Set(json!({})),
            is_active: Set(true),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&db)
        .await
        .expect("schema should insert");

        flex_entries::ActiveModel {
            id: Set(entry_id),
            tenant_id: Set(tenant_id),
            schema_id: Set(schema_id),
            entity_type: Set(None),
            entity_id: Set(None),
            data: Set(json!({"slug": "landing"})),
            status: Set("draft".to_string()),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&db)
        .await
        .expect("entry should insert");

        flex_entry_localized_values::ActiveModel {
            entry_id: Set(entry_id),
            locale: Set("ru".to_string()),
            tenant_id: Set(tenant_id),
            data: Set(json!({"title": "Russian title"})),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&db)
        .await
        .expect("foreign locale row should insert");

        let updated = service
            .update_entry(
                tenant_id,
                None,
                schema_id,
                entry_id,
                flex::UpdateFlexEntryCommand {
                    data: Some(json!({"tagline": "English tagline"})),
                    status: None,
                },
            )
            .await
            .expect("exact locale update should succeed");

        assert_eq!(
            updated.data,
            json!({"slug": "landing", "tagline": "English tagline"})
        );

        let english = flex_entry_localized_values::Entity::find()
            .filter(flex_entry_localized_values::Column::EntryId.eq(entry_id))
            .filter(flex_entry_localized_values::Column::Locale.eq("en"))
            .one(&db)
            .await
            .expect("English localization should load")
            .expect("English localization should exist");
        assert_eq!(english.data, json!({"tagline": "English tagline"}));

        let russian = flex_entry_localized_values::Entity::find()
            .filter(flex_entry_localized_values::Column::EntryId.eq(entry_id))
            .filter(flex_entry_localized_values::Column::Locale.eq("ru"))
            .one(&db)
            .await
            .expect("Russian localization should load")
            .expect("Russian localization should remain");
        assert_eq!(russian.data, json!({"title": "Russian title"}));
    }
}

use std::collections::{BTreeMap, BTreeSet, HashMap};

use async_trait::async_trait;
use flex::{
    FlexSchemaTranslationError, FlexSchemaTranslationExactLocaleApply,
    FlexSchemaTranslationExactLocaleApplyReceipt, FlexSchemaTranslationExactLocaleSnapshot,
    FlexSchemaTranslationLeaf, FlexSchemaTranslationLeafSnapshot, FlexSchemaTranslationOwnerPort,
    FlexSchemaTranslationResourcePage, FlexSchemaTranslationResult,
    FlexSchemaTranslationTargetValue, UpdateFlexSchemaCommand,
    apply_schema_definition_translation_targets, parse_standalone_fields_config,
    schema_definition_translation_exact_values, schema_definition_translation_locales,
    serialize_standalone_fields_config, validate_flex_schema_translation_locale_pair,
    validate_flex_schema_translation_resource_page, validate_update_schema_command,
};
use rustok_api::{PortError, normalize_locale_tag};
use rustok_core::events::TransactionalEventBus;
use rustok_events::DomainEvent;
use rustok_events_module::owner_operation_receipts as idempotency;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseConnection,
    EntityTrait, QueryFilter, QueryOrder, QuerySelect, TransactionTrait, sea_query::ExprTrait,
};
use serde::Serialize;
use serde_json::Value as JsonValue;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::models::{flex_schema_translations, flex_schemas};

const OWNER_SLUG: &str = "flex";
const RESOURCE_KIND: &str = "schema_copy";
const OPERATION_APPLY_PATCH: &str = "translation_target_apply_schema_copy_patch";
const RESOURCE_REVISION_NAMESPACE: &str = "rustok-flex/schema-copy-resource/v1";
const LOCALE_REVISION_NAMESPACE: &str = "rustok-flex/schema-copy-locale/v1";
const LEGACY_UNDETERMINED_LOCALE: &str = "und";

/// Durable admission identity for a neutral patch. Derived merged target values are
/// intentionally excluded: the canonical neutral request fingerprint binds those user
/// semantics while allowing a retry to replay after unrelated live target copy changed.
#[derive(Serialize)]
struct OwnerApplyRequestHash<'a> {
    schema_id: Uuid,
    idempotency_key: &'a str,
    proposal_id: &'a str,
    approval_receipt_id: &'a str,
    request_fingerprint: &'a str,
    source_locale: &'a str,
    target_locale: &'a str,
    expected_resource_revision: &'a str,
    expected_source_revision: &'a str,
    expected_target_revision: Option<&'a str>,
}

#[derive(Clone)]
pub struct ServerFlexSchemaTranslationOwner {
    db: DatabaseConnection,
    event_bus: TransactionalEventBus,
}

impl ServerFlexSchemaTranslationOwner {
    pub fn new(db: DatabaseConnection, event_bus: TransactionalEventBus) -> Self {
        Self { db, event_bus }
    }

    async fn apply_under_lease(
        &self,
        tenant_id: Uuid,
        actor_user_id: Option<Uuid>,
        schema_id: Uuid,
        request: FlexSchemaTranslationExactLocaleApply,
        lease: idempotency::Lease,
    ) -> FlexSchemaTranslationResult<FlexSchemaTranslationExactLocaleApplyReceipt> {
        let txn = self.db.begin().await.map_err(database_error)?;

        // The language-agnostic schema parent is the serialization point for a schema-copy
        // apply. Existing exact locale rows are locked as well; an absent target row is
        // still protected against lost updates by the composite PK if a legacy/direct
        // writer races without taking the owner parent lock.
        let schema = flex_schemas::Entity::find_by_id(schema_id)
            .filter(flex_schemas::Column::TenantId.eq(tenant_id))
            .lock_exclusive()
            .one(&txn)
            .await
            .map_err(database_error)?
            .ok_or(FlexSchemaTranslationError::SchemaNotFound(schema_id))?;
        let translations = load_schema_translations_locked(&txn, schema_id).await?;

        let before = build_snapshot(
            &schema,
            &translations,
            &request.source_locale,
            &request.target_locale,
        )?;
        ensure_revision(
            "resource",
            &request.expected_resource_revision,
            &before.resource_revision,
        )?;
        ensure_revision(
            "source",
            &request.expected_source_revision,
            &before.source_revision,
        )?;
        if request.expected_target_revision != before.target_revision {
            return Err(FlexSchemaTranslationError::RevisionConflict { revision: "target" });
        }

        // Derived full target state is deliberately validated only after the locked
        // authoritative CAS checks. A genuinely stale new operation therefore reports a
        // revision conflict, while durable replay was already resolved before this txn.
        request.validate()?;

        let requested_targets = request
            .target_values
            .iter()
            .cloned()
            .map(|target| (target.leaf, target.value))
            .collect::<BTreeMap<_, _>>();
        let source_leaves = before
            .leaves
            .iter()
            .map(|leaf| leaf.leaf.clone())
            .collect::<BTreeSet<_>>();
        let requested_leaves = requested_targets.keys().cloned().collect::<BTreeSet<_>>();
        if source_leaves != requested_leaves {
            return Err(FlexSchemaTranslationError::Invalid(
                "Flex schema translation apply must contain exactly the source-visible leaf set"
                    .to_string(),
            ));
        }

        let target_name =
            required_requested_value(&requested_targets, &FlexSchemaTranslationLeaf::SchemaName)?;
        let source_has_description =
            source_leaves.contains(&FlexSchemaTranslationLeaf::SchemaDescription);
        let requested_description = source_has_description
            .then(|| {
                requested_targets
                    .get(&FlexSchemaTranslationLeaf::SchemaDescription)
                    .cloned()
                    .flatten()
            })
            .flatten();
        let existing_target = translations
            .iter()
            .find(|translation| translation.locale == request.target_locale);
        let target_description = if source_has_description {
            requested_description
        } else {
            existing_target.and_then(|translation| translation.description.clone())
        };

        let mut definitions = parse_standalone_fields_config(schema.fields_config.clone())
            .map_err(|error| persisted_contract_error("fields_config", error))?;
        let definition_targets = requested_targets
            .iter()
            .filter(|(leaf, _)| {
                !matches!(
                    leaf,
                    FlexSchemaTranslationLeaf::SchemaName
                        | FlexSchemaTranslationLeaf::SchemaDescription
                )
            })
            .map(|(leaf, value)| (leaf.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>();
        let fields_changed = apply_schema_definition_translation_targets(
            &mut definitions,
            &request.source_locale,
            &request.target_locale,
            &definition_targets,
        )?;

        // Reuse the canonical standalone validation law for all request-controlled
        // schema copy before touching persistence. Persisted target-only description was
        // already validated while building `before` and is safe to preserve here.
        validate_update_schema_command(&UpdateFlexSchemaCommand {
            name: Some(target_name.clone()),
            description: target_description.clone(),
            fields_config: Some(definitions.clone()),
            ..Default::default()
        })
        .map_err(|error| {
            FlexSchemaTranslationError::Invalid(format!(
                "Flex rejected translated schema copy: {error}"
            ))
        })?;

        let schema_after_fields = if fields_changed {
            let mut active: flex_schemas::ActiveModel = schema.clone().into();
            active.fields_config = Set(serialize_standalone_fields_config(definitions)
                .map_err(|error| persisted_contract_error("fields_config", error))?);
            active.update(&txn).await.map_err(database_error)?
        } else {
            schema.clone()
        };

        let row_changed = match existing_target {
            Some(existing) => {
                let changed =
                    existing.name != target_name || existing.description != target_description;
                if changed {
                    let mut active: flex_schema_translations::ActiveModel = existing.clone().into();
                    active.name = Set(target_name.clone());
                    active.description = Set(target_description.clone());
                    active.update(&txn).await.map_err(database_error)?;
                }
                changed
            }
            None => {
                flex_schema_translations::ActiveModel {
                    schema_id: Set(schema_id),
                    locale: Set(request.target_locale.clone()),
                    name: Set(target_name.clone()),
                    description: Set(target_description.clone()),
                    created_at: sea_orm::ActiveValue::NotSet,
                    updated_at: sea_orm::ActiveValue::NotSet,
                }
                .insert(&txn)
                .await
                .map_err(database_error)?;
                true
            }
        };

        let translations_after = load_schema_translations(&txn, schema_id).await?;
        let after = build_snapshot(
            &schema_after_fields,
            &translations_after,
            &request.source_locale,
            &request.target_locale,
        )?;
        let target_revision = after.target_revision.clone().ok_or_else(|| {
            FlexSchemaTranslationError::OwnerInvariant(
                "exact target locale is absent after Flex schema translation apply".to_string(),
            )
        })?;
        verify_applied_targets(&requested_targets, &after)?;

        let changed = fields_changed || row_changed;
        if changed {
            flex::record_flex_schema_translation_change_in_tx(
                &txn,
                lease.operation_id,
                tenant_id,
                schema_id,
                &after.resource_revision,
                flex::FlexSchemaTranslationChangeLifecycle::from_is_active(
                    schema_after_fields.is_active,
                ),
            )
            .await?;

            self.event_bus
                .publish_in_tx_with_envelope_id(
                    &txn,
                    tenant_id,
                    actor_user_id,
                    DomainEvent::TranslationTargetChanged {
                        owner_slug: OWNER_SLUG.to_string(),
                        resource_kind: RESOURCE_KIND.to_string(),
                        resource_id: schema_id.to_string(),
                        changed_locale: request.target_locale.clone(),
                        resource_revision: after.resource_revision.clone(),
                        target_revision: target_revision.clone(),
                        operation: "apply_exact_locale".to_string(),
                        correlation_id: lease.operation_id.to_string(),
                    },
                )
                .await
                .map_err(|error| {
                    FlexSchemaTranslationError::OwnerInvariant(format!(
                        "failed to publish Flex schema translation owner event: {error}"
                    ))
                })?;
        }

        let target_values = requested_targets
            .into_iter()
            .map(|(leaf, value)| FlexSchemaTranslationTargetValue { leaf, value })
            .collect();
        let receipt = FlexSchemaTranslationExactLocaleApplyReceipt {
            operation_id: lease.operation_id,
            schema_id,
            resource_revision: after.resource_revision,
            target_revision,
            target_values,
        };
        idempotency::complete(&txn, lease, &receipt)
            .await
            .map_err(FlexSchemaTranslationError::Operation)?;
        txn.commit().await.map_err(database_error)?;
        Ok(receipt)
    }

    async fn fail_receipt(&self, lease: idempotency::Lease, error: &FlexSchemaTranslationError) {
        let port_error = owner_error_to_port_error(error);
        if let Err(receipt_error) = idempotency::fail(&self.db, lease, &port_error).await {
            tracing::error!(
                operation_id = %lease.operation_id,
                error = %receipt_error.message,
                "Failed to persist Flex schema translation owner failure receipt"
            );
        }
    }
}

#[async_trait]
impl FlexSchemaTranslationOwnerPort for ServerFlexSchemaTranslationOwner {
    async fn list_exact_resources(
        &self,
        tenant_id: Uuid,
        source_locale: &str,
        target_locale: &str,
        after: Option<Uuid>,
        limit: u16,
    ) -> FlexSchemaTranslationResult<FlexSchemaTranslationResourcePage> {
        validate_uuid(tenant_id, "tenant_id")?;
        validate_flex_schema_translation_locale_pair(source_locale, target_locale)?;
        validate_flex_schema_translation_resource_page(limit)?;
        if let Some(after) = after {
            validate_uuid(after, "after")?;
        }

        let txn = super::read_snapshot::begin_read_snapshot(&self.db)
            .await
            .map_err(database_error)?;
        let page =
            list_exact_resources_in(&txn, tenant_id, source_locale, target_locale, after, limit)
                .await?;
        txn.commit().await.map_err(database_error)?;
        Ok(page)
    }

    async fn read_exact_locale(
        &self,
        tenant_id: Uuid,
        schema_id: Uuid,
        source_locale: &str,
        target_locale: &str,
    ) -> FlexSchemaTranslationResult<FlexSchemaTranslationExactLocaleSnapshot> {
        validate_uuid(tenant_id, "tenant_id")?;
        validate_uuid(schema_id, "schema_id")?;
        validate_flex_schema_translation_locale_pair(source_locale, target_locale)?;

        let txn = super::read_snapshot::begin_read_snapshot(&self.db)
            .await
            .map_err(database_error)?;
        let snapshot =
            read_exact_locale_in(&txn, tenant_id, schema_id, source_locale, target_locale).await?;
        txn.commit().await.map_err(database_error)?;
        Ok(snapshot)
    }

    async fn apply_exact_locale(
        &self,
        tenant_id: Uuid,
        actor_user_id: Option<Uuid>,
        schema_id: Uuid,
        request: FlexSchemaTranslationExactLocaleApply,
    ) -> FlexSchemaTranslationResult<FlexSchemaTranslationExactLocaleApplyReceipt> {
        validate_uuid(tenant_id, "tenant_id")?;
        validate_uuid(schema_id, "schema_id")?;
        if let Some(actor_user_id) = actor_user_id {
            validate_uuid(actor_user_id, "actor_user_id")?;
        }
        request.validate_admission()?;

        let admission_request = OwnerApplyRequestHash {
            schema_id,
            idempotency_key: &request.operation.idempotency_key,
            proposal_id: &request.operation.proposal_id,
            approval_receipt_id: &request.operation.approval_receipt_id,
            request_fingerprint: &request.operation.request_fingerprint,
            source_locale: &request.source_locale,
            target_locale: &request.target_locale,
            expected_resource_revision: &request.expected_resource_revision,
            expected_source_revision: &request.expected_source_revision,
            expected_target_revision: request.expected_target_revision.as_deref(),
        };
        let lease = match idempotency::admit(
            &self.db,
            idempotency::OwnerOperationScope::Tenant(tenant_id),
            OWNER_SLUG,
            &request.operation.idempotency_key,
            OPERATION_APPLY_PATCH,
            &admission_request,
        )
        .await
        .map_err(FlexSchemaTranslationError::Operation)?
        {
            idempotency::Admission::Run(lease) => lease,
            idempotency::Admission::Replay(value) => return decode_receipt(value, schema_id),
            idempotency::Admission::ReplayError(error) => {
                return Err(FlexSchemaTranslationError::Operation(error));
            }
        };

        let result = self
            .apply_under_lease(tenant_id, actor_user_id, schema_id, request, lease)
            .await;
        if let Err(error) = &result {
            self.fail_receipt(lease, error).await;
        }
        result
    }
}

/// Both inventory and the exact locale snapshot include parent fields_config
/// and translation rows. A single read transaction is required so their
/// resource revision describes a database state that actually committed.
async fn list_exact_resources_in(
    txn: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    source_locale: &str,
    target_locale: &str,
    after: Option<Uuid>,
    limit: u16,
) -> FlexSchemaTranslationResult<FlexSchemaTranslationResourcePage> {
    // Schema name is the required anchor of schema-copy identity. A resource is source
    // eligible only when that exact source-locale row exists; field maps never invent
    // a missing source schema name through fallback.
    let source_schema_ids = sea_orm::sea_query::Query::select()
        .column(flex_schema_translations::Column::SchemaId)
        .from(flex_schema_translations::Entity)
        .and_where(
            sea_orm::sea_query::Expr::col(flex_schema_translations::Column::Locale)
                .eq(source_locale.to_string()),
        )
        .to_owned();
    let mut query = flex_schemas::Entity::find()
        .filter(flex_schemas::Column::TenantId.eq(tenant_id))
        .filter(flex_schemas::Column::Id.in_subquery(source_schema_ids))
        .order_by_asc(flex_schemas::Column::Id);
    if let Some(after) = after {
        query = query.filter(flex_schemas::Column::Id.gt(after));
    }

    let mut schemas = query
        .limit(u64::from(limit) + 1)
        .all(txn)
        .await
        .map_err(database_error)?;
    let has_more = schemas.len() > usize::from(limit);
    if has_more {
        schemas.truncate(usize::from(limit));
    }
    let next_after = has_more
        .then(|| schemas.last().map(|schema| schema.id))
        .flatten();
    if schemas.is_empty() {
        return Ok(FlexSchemaTranslationResourcePage {
            resources: Vec::new(),
            next_after: None,
        });
    }

    let schema_ids = schemas.iter().map(|schema| schema.id).collect::<Vec<_>>();
    let grouped = load_schema_translation_map(txn, &schema_ids).await?;
    let mut resources = Vec::with_capacity(schemas.len());
    for schema in schemas {
        let translations = grouped.get(&schema.id).cloned().unwrap_or_default();
        resources.push(build_snapshot(
            &schema,
            &translations,
            source_locale,
            target_locale,
        )?);
    }
    Ok(FlexSchemaTranslationResourcePage {
        resources,
        next_after,
    })
}

async fn read_exact_locale_in(
    txn: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    schema_id: Uuid,
    source_locale: &str,
    target_locale: &str,
) -> FlexSchemaTranslationResult<FlexSchemaTranslationExactLocaleSnapshot> {
    let schema = flex_schemas::Entity::find_by_id(schema_id)
        .filter(flex_schemas::Column::TenantId.eq(tenant_id))
        .one(txn)
        .await
        .map_err(database_error)?
        .ok_or(FlexSchemaTranslationError::SchemaNotFound(schema_id))?;
    let translations = load_schema_translations(txn, schema_id).await?;
    build_snapshot(&schema, &translations, source_locale, target_locale)
}

fn build_snapshot(
    schema: &flex_schemas::Model,
    translations: &[flex_schema_translations::Model],
    source_locale: &str,
    target_locale: &str,
) -> FlexSchemaTranslationResult<FlexSchemaTranslationExactLocaleSnapshot> {
    validate_flex_schema_translation_locale_pair(source_locale, target_locale)?;
    let definitions = parse_standalone_fields_config(schema.fields_config.clone())
        .map_err(|error| persisted_contract_error("fields_config", error))?;
    let source_row = exact_translation(translations, source_locale).ok_or_else(|| {
        FlexSchemaTranslationError::SourceLocaleNotFound {
            schema_id: schema.id,
            locale: source_locale.to_string(),
        }
    })?;
    validate_schema_translation_row(source_row)?;
    if let Some(target_row) = exact_translation(translations, target_locale) {
        validate_schema_translation_row(target_row)?;
    }

    let source_values = exact_locale_values(&definitions, Some(source_row), source_locale)?;
    let target_row = exact_translation(translations, target_locale);
    let target_values = exact_locale_values(&definitions, target_row, target_locale)?;
    let leaves = source_values
        .iter()
        .map(|(leaf, source_value)| FlexSchemaTranslationLeafSnapshot {
            leaf: leaf.clone(),
            source_value: source_value.clone(),
            target_value: target_values.get(leaf).cloned(),
        })
        .collect::<Vec<_>>();

    let mut exact_locales = schema_definition_translation_locales(&definitions)?;
    for translation in translations {
        if translation.locale == LEGACY_UNDETERMINED_LOCALE {
            continue;
        }
        validate_runtime_locale(&translation.locale)?;
        validate_schema_translation_row(translation)?;
        exact_locales.insert(translation.locale.clone());
    }

    Ok(FlexSchemaTranslationExactLocaleSnapshot {
        schema_id: schema.id,
        slug: schema.slug.clone(),
        is_active: schema.is_active,
        source_locale: source_locale.to_string(),
        target_locale: target_locale.to_string(),
        resource_revision: resource_revision(schema, translations),
        source_revision: locale_revision(
            schema.tenant_id,
            schema.id,
            source_locale,
            &source_values,
        ),
        target_revision: (!target_values.is_empty())
            .then(|| locale_revision(schema.tenant_id, schema.id, target_locale, &target_values)),
        exact_locales: exact_locales.into_iter().collect(),
        leaves,
    })
}

fn exact_locale_values(
    definitions: &[rustok_core::field_schema::FieldDefinition],
    row: Option<&flex_schema_translations::Model>,
    locale: &str,
) -> FlexSchemaTranslationResult<BTreeMap<FlexSchemaTranslationLeaf, String>> {
    let mut values = schema_definition_translation_exact_values(definitions, locale)?;
    if let Some(row) = row {
        validate_schema_translation_row(row)?;
        values.insert(FlexSchemaTranslationLeaf::SchemaName, row.name.clone());
        if let Some(description) = &row.description {
            values.insert(
                FlexSchemaTranslationLeaf::SchemaDescription,
                description.clone(),
            );
        }
    }
    Ok(values)
}

fn exact_translation<'a>(
    translations: &'a [flex_schema_translations::Model],
    locale: &str,
) -> Option<&'a flex_schema_translations::Model> {
    translations
        .iter()
        .find(|translation| translation.locale == locale)
}

async fn load_schema_translations<C>(
    db: &C,
    schema_id: Uuid,
) -> FlexSchemaTranslationResult<Vec<flex_schema_translations::Model>>
where
    C: ConnectionTrait,
{
    flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.eq(schema_id))
        .order_by_asc(flex_schema_translations::Column::Locale)
        .all(db)
        .await
        .map_err(database_error)
}

async fn load_schema_translations_locked<C>(
    db: &C,
    schema_id: Uuid,
) -> FlexSchemaTranslationResult<Vec<flex_schema_translations::Model>>
where
    C: ConnectionTrait,
{
    flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.eq(schema_id))
        .order_by_asc(flex_schema_translations::Column::Locale)
        .lock_exclusive()
        .all(db)
        .await
        .map_err(database_error)
}

async fn load_schema_translation_map<C>(
    db: &C,
    schema_ids: &[Uuid],
) -> FlexSchemaTranslationResult<HashMap<Uuid, Vec<flex_schema_translations::Model>>>
where
    C: ConnectionTrait,
{
    if schema_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = flex_schema_translations::Entity::find()
        .filter(flex_schema_translations::Column::SchemaId.is_in(schema_ids.to_vec()))
        .order_by_asc(flex_schema_translations::Column::SchemaId)
        .order_by_asc(flex_schema_translations::Column::Locale)
        .all(db)
        .await
        .map_err(database_error)?;
    let mut grouped = HashMap::<Uuid, Vec<flex_schema_translations::Model>>::new();
    for row in rows {
        grouped.entry(row.schema_id).or_default().push(row);
    }
    Ok(grouped)
}

pub(crate) fn resource_revision(
    schema: &flex_schemas::Model,
    translations: &[flex_schema_translations::Model],
) -> String {
    let mut hasher = Sha256::new();
    hash_str(&mut hasher, RESOURCE_REVISION_NAMESPACE);
    hash_uuid(&mut hasher, schema.tenant_id);
    hash_uuid(&mut hasher, schema.id);
    hash_str(&mut hasher, &schema.slug);
    hash_bool(&mut hasher, schema.is_active);
    hash_json(&mut hasher, &schema.fields_config);

    let mut ordered = translations.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| left.locale.cmp(&right.locale));
    hash_len(&mut hasher, ordered.len());
    for translation in ordered {
        hash_str(&mut hasher, &translation.locale);
        hash_str(&mut hasher, &translation.name);
        hash_optional_str(&mut hasher, translation.description.as_deref());
    }
    format!("flex-schema-resource-v1:{}", hex::encode(hasher.finalize()))
}

fn locale_revision(
    tenant_id: Uuid,
    schema_id: Uuid,
    locale: &str,
    values: &BTreeMap<FlexSchemaTranslationLeaf, String>,
) -> String {
    let mut hasher = Sha256::new();
    hash_str(&mut hasher, LOCALE_REVISION_NAMESPACE);
    hash_uuid(&mut hasher, tenant_id);
    hash_uuid(&mut hasher, schema_id);
    hash_str(&mut hasher, locale);
    hash_len(&mut hasher, values.len());
    for (leaf, value) in values {
        hash_leaf(&mut hasher, leaf);
        hash_str(&mut hasher, value);
    }
    format!("flex-schema-locale-v1:{}", hex::encode(hasher.finalize()))
}

fn hash_leaf(hasher: &mut Sha256, leaf: &FlexSchemaTranslationLeaf) {
    match leaf {
        FlexSchemaTranslationLeaf::SchemaName => hash_str(hasher, "schema_name"),
        FlexSchemaTranslationLeaf::SchemaDescription => hash_str(hasher, "schema_description"),
        FlexSchemaTranslationLeaf::FieldLabel { field_key } => {
            hash_str(hasher, "field_label");
            hash_str(hasher, field_key);
        }
        FlexSchemaTranslationLeaf::FieldDescription { field_key } => {
            hash_str(hasher, "field_description");
            hash_str(hasher, field_key);
        }
        FlexSchemaTranslationLeaf::FieldValidationErrorMessage { field_key } => {
            hash_str(hasher, "field_validation_error_message");
            hash_str(hasher, field_key);
        }
        FlexSchemaTranslationLeaf::FieldOptionLabel {
            field_key,
            option_value,
        } => {
            hash_str(hasher, "field_option_label");
            hash_str(hasher, field_key);
            hash_str(hasher, option_value);
        }
    }
}

fn hash_json(hasher: &mut Sha256, value: &JsonValue) {
    match value {
        JsonValue::Null => hash_str(hasher, "null"),
        JsonValue::Bool(value) => {
            hash_str(hasher, "bool");
            hash_bool(hasher, *value);
        }
        JsonValue::Number(value) => {
            hash_str(hasher, "number");
            hash_str(hasher, &value.to_string());
        }
        JsonValue::String(value) => {
            hash_str(hasher, "string");
            hash_str(hasher, value);
        }
        JsonValue::Array(values) => {
            hash_str(hasher, "array");
            hash_len(hasher, values.len());
            for value in values {
                hash_json(hasher, value);
            }
        }
        JsonValue::Object(values) => {
            hash_str(hasher, "object");
            let mut entries = values.iter().collect::<Vec<_>>();
            entries.sort_by_key(|(left, _)| *left);
            hash_len(hasher, entries.len());
            for (key, value) in entries {
                hash_str(hasher, key);
                hash_json(hasher, value);
            }
        }
    }
}

fn hash_str(hasher: &mut Sha256, value: &str) {
    hash_len(hasher, value.len());
    hasher.update(value.as_bytes());
}

fn hash_optional_str(hasher: &mut Sha256, value: Option<&str>) {
    match value {
        Some(value) => {
            hasher.update([1]);
            hash_str(hasher, value);
        }
        None => hasher.update([0]),
    }
}

fn hash_uuid(hasher: &mut Sha256, value: Uuid) {
    hasher.update(value.as_bytes());
}

fn hash_bool(hasher: &mut Sha256, value: bool) {
    hasher.update([u8::from(value)]);
}

fn hash_len(hasher: &mut Sha256, value: usize) {
    hasher.update((value as u64).to_be_bytes());
}

fn verify_applied_targets(
    requested: &BTreeMap<FlexSchemaTranslationLeaf, Option<String>>,
    snapshot: &FlexSchemaTranslationExactLocaleSnapshot,
) -> FlexSchemaTranslationResult<()> {
    let actual = snapshot
        .leaves
        .iter()
        .map(|leaf| (leaf.leaf.clone(), leaf.target_value.clone()))
        .collect::<BTreeMap<_, _>>();
    if &actual != requested {
        return Err(FlexSchemaTranslationError::OwnerInvariant(
            "Flex schema exact target state does not match the applied target set".to_string(),
        ));
    }
    Ok(())
}

fn required_requested_value(
    requested: &BTreeMap<FlexSchemaTranslationLeaf, Option<String>>,
    leaf: &FlexSchemaTranslationLeaf,
) -> FlexSchemaTranslationResult<String> {
    requested
        .get(leaf)
        .and_then(|value| value.clone())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            FlexSchemaTranslationError::Invalid(format!(
                "Flex schema translation required leaf {leaf:?} cannot be removed"
            ))
        })
}

fn validate_schema_translation_row(
    translation: &flex_schema_translations::Model,
) -> FlexSchemaTranslationResult<()> {
    if translation.locale != LEGACY_UNDETERMINED_LOCALE {
        validate_runtime_locale(&translation.locale)?;
    }
    validate_schema_name(&translation.name)?;
    if let Some(description) = &translation.description {
        validate_schema_description(description)?;
    }
    Ok(())
}

fn validate_schema_name(value: &str) -> FlexSchemaTranslationResult<()> {
    if value.trim().is_empty() || value.trim() != value || value.len() > 255 {
        return Err(FlexSchemaTranslationError::OwnerInvariant(
            "Flex schema translation name must be normalized, nonblank, and at most 255 bytes"
                .to_string(),
        ));
    }
    Ok(())
}

fn validate_schema_description(value: &str) -> FlexSchemaTranslationResult<()> {
    if value.trim().is_empty() || value.trim() != value {
        return Err(FlexSchemaTranslationError::OwnerInvariant(
            "Flex schema translation description must be normalized and nonblank when present"
                .to_string(),
        ));
    }
    Ok(())
}

fn validate_runtime_locale(locale: &str) -> FlexSchemaTranslationResult<()> {
    if locale == LEGACY_UNDETERMINED_LOCALE
        || normalize_locale_tag(locale).as_deref() != Some(locale)
    {
        return Err(FlexSchemaTranslationError::OwnerInvariant(format!(
            "Flex schema translation row contains invalid runtime locale `{locale}`"
        )));
    }
    Ok(())
}

fn ensure_revision(
    revision: &'static str,
    expected: &str,
    current: &str,
) -> FlexSchemaTranslationResult<()> {
    if expected != current {
        return Err(FlexSchemaTranslationError::RevisionConflict { revision });
    }
    Ok(())
}

fn validate_uuid(value: Uuid, label: &str) -> FlexSchemaTranslationResult<()> {
    if value.is_nil() {
        return Err(FlexSchemaTranslationError::Invalid(format!(
            "Flex schema translation {label} must not be the nil UUID"
        )));
    }
    Ok(())
}

fn decode_receipt(
    value: JsonValue,
    expected_schema_id: Uuid,
) -> FlexSchemaTranslationResult<FlexSchemaTranslationExactLocaleApplyReceipt> {
    let receipt: FlexSchemaTranslationExactLocaleApplyReceipt = serde_json::from_value(value)
        .map_err(|error| {
            FlexSchemaTranslationError::Operation(PortError::invariant_violation(
                "outbox.operation_receipt_corrupt",
                error.to_string(),
            ))
        })?;
    let mut leaves = BTreeSet::new();
    let invalid = receipt.schema_id != expected_schema_id
        || receipt.operation_id.is_nil()
        || receipt.resource_revision.trim().is_empty()
        || receipt.target_revision.trim().is_empty()
        || receipt.target_values.is_empty()
        || receipt.target_values.iter().any(|target| {
            !leaves.insert(target.leaf.clone())
                || target
                    .value
                    .as_ref()
                    .is_some_and(|value| value.trim().is_empty())
        });
    let schema_name_present = receipt.target_values.iter().any(|target| {
        target.leaf == FlexSchemaTranslationLeaf::SchemaName
            && target
                .value
                .as_ref()
                .is_some_and(|value| !value.trim().is_empty())
    });
    if invalid || !schema_name_present {
        return Err(FlexSchemaTranslationError::Operation(
            PortError::invariant_violation(
                "outbox.operation_receipt_corrupt",
                "Flex schema translation owner receipt violates its identity contract",
            ),
        ));
    }
    Ok(receipt)
}

fn persisted_contract_error(
    label: &str,
    error: rustok_core::field_schema::FlexError,
) -> FlexSchemaTranslationError {
    FlexSchemaTranslationError::OwnerInvariant(format!(
        "persisted Flex schema {label} violates the owner contract: {error}"
    ))
}

fn database_error(error: sea_orm::DbErr) -> FlexSchemaTranslationError {
    FlexSchemaTranslationError::Database(error.to_string())
}

fn owner_error_to_port_error(error: &FlexSchemaTranslationError) -> PortError {
    match error {
        FlexSchemaTranslationError::Invalid(_) => PortError::validation(
            "flex.schema_translation_owner_validation",
            "Flex rejected the schema translation request",
        ),
        FlexSchemaTranslationError::SchemaNotFound(_) => PortError::not_found(
            "flex.schema_translation_resource_not_found",
            "Flex schema translation resource was not found",
        ),
        FlexSchemaTranslationError::SourceLocaleNotFound { .. } => PortError::not_found(
            "flex.schema_translation_source_not_found",
            "Exact source Flex schema locale was not found",
        ),
        FlexSchemaTranslationError::RevisionConflict { .. } => PortError::conflict(
            "flex.schema_translation_revision_conflict",
            "Flex schema translation state conflicts with the request",
        ),
        FlexSchemaTranslationError::Operation(error) => error.clone(),
        FlexSchemaTranslationError::Database(_) => PortError::unavailable(
            "flex.schema_translation_owner_unavailable",
            "Flex schema translation storage is temporarily unavailable",
        ),
        FlexSchemaTranslationError::OwnerInvariant(_) => PortError::invariant_violation(
            "flex.schema_translation_owner_invariant",
            "Flex schema translation owner state is invalid",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ConnectOptions, Database};

    #[tokio::test]
    async fn schema_copy_snapshot_keeps_parent_and_translation_on_one_commit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("flex-schema-copy.sqlite");
        let mut options = ConnectOptions::new(format!("sqlite://{}?mode=rwc", path.display()));
        options.max_connections(1);
        let writer = Database::connect(options.clone()).await.unwrap();
        writer
            .execute_unprepared("PRAGMA journal_mode = WAL")
            .await
            .unwrap();
        writer
            .execute_unprepared(
                "CREATE TABLE flex_schemas (
                id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL, slug TEXT NOT NULL,
                fields_config TEXT NOT NULL, settings TEXT NOT NULL, is_active BOOLEAN NOT NULL,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            )",
            )
            .await
            .unwrap();
        writer
            .execute_unprepared(
                "CREATE TABLE flex_schema_translations (
                schema_id BLOB NOT NULL, locale TEXT NOT NULL, name TEXT NOT NULL,
                description TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY (schema_id, locale)
            )",
            )
            .await
            .unwrap();
        let tenant_id = Uuid::new_v4();
        let schema_id = Uuid::new_v4();
        let now = chrono::Utc::now();
        let original = flex_schemas::ActiveModel {
            id: Set(schema_id),
            tenant_id: Set(tenant_id),
            slug: Set("before".into()),
            fields_config: Set(serde_json::json!([])),
            settings: Set(serde_json::json!({})),
            is_active: Set(true),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&writer)
        .await
        .unwrap();
        let original_copy = flex_schema_translations::ActiveModel {
            schema_id: Set(schema_id),
            locale: Set("en".into()),
            name: Set("Before".into()),
            description: Set(None),
            created_at: Set(now.into()),
            updated_at: Set(now.into()),
        }
        .insert(&writer)
        .await
        .unwrap();

        let reader = Database::connect(options).await.unwrap();
        let snapshot = super::super::read_snapshot::begin_read_snapshot(&reader)
            .await
            .unwrap();
        let before = read_exact_locale_in(&snapshot, tenant_id, schema_id, "en", "fr")
            .await
            .unwrap();

        // A second connection commits both owner records after the read view
        // is established. Neither helper may consult the live pool for copy.
        let mutation = writer.begin().await.unwrap();
        let mut parent: flex_schemas::ActiveModel = original.into();
        parent.slug = Set("after".into());
        parent.update(&mutation).await.unwrap();
        let mut copy: flex_schema_translations::ActiveModel = original_copy.into();
        copy.name = Set("After".into());
        copy.update(&mutation).await.unwrap();
        mutation.commit().await.unwrap();

        let still_before = read_exact_locale_in(&snapshot, tenant_id, schema_id, "en", "fr")
            .await
            .unwrap();
        let page_before = list_exact_resources_in(&snapshot, tenant_id, "en", "fr", None, 10)
            .await
            .unwrap();
        assert_eq!(still_before.resource_revision, before.resource_revision);
        assert_eq!(page_before.resources.len(), 1);
        assert_eq!(
            page_before.resources[0].resource_revision,
            before.resource_revision
        );
        assert_eq!(page_before.resources[0].slug, "before");
        assert_eq!(page_before.resources[0].leaves[0].source_value, "Before");
        snapshot.commit().await.unwrap();

        let owner = ServerFlexSchemaTranslationOwner::new(
            reader.clone(),
            TransactionalEventBus::new(std::sync::Arc::new(rustok_outbox::OutboxTransport::new(
                reader,
            ))),
        );
        let after = owner
            .read_exact_locale(tenant_id, schema_id, "en", "fr")
            .await
            .unwrap();
        let page_after = owner
            .list_exact_resources(tenant_id, "en", "fr", None, 10)
            .await
            .unwrap();
        assert_ne!(after.resource_revision, before.resource_revision);
        assert_eq!(after.slug, "after");
        assert_eq!(after.leaves[0].source_value, "After");
        assert_eq!(
            page_after.resources[0].resource_revision,
            after.resource_revision
        );
    }
}

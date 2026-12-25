use std::collections::{BTreeMap, HashMap, HashSet};

use sea_orm::entity::prelude::*;
use sea_orm::{
    ActiveModelTrait, ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseTransaction,
    EntityTrait, QueryFilter,
};
use serde_json::{Map, Value};
use uuid::Uuid;

use rustok_api::normalize_locale_tag;
use rustok_core::field_schema::{CustomFieldsSchema, FlexError, attached_values};

pub use attached_values::{
    PreparedAttachedValuesWrite, merge_donor_flex_metadata, merge_reserved_donor_metadata,
    merge_reserved_donor_patch, prepare_attached_values_create,
    prepare_attached_values_update_from_values, prepare_donor_attached_values_create,
    prepare_donor_attached_values_update_from_values, resolve_attached_payload_from_values,
    split_donor_metadata,
};

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "flex_attached_localized_values")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub entity_type: String,
    pub entity_id: Uuid,
    pub field_key: String,
    pub locale: String,
    pub value: Json,
    pub created_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {}

impl ActiveModelBehavior for ActiveModel {}

#[derive(Clone, Debug)]
pub struct AttachedEntityRef<'a> {
    pub tenant_id: Uuid,
    pub entity_type: &'a str,
    pub entity_id: Uuid,
}

#[derive(Clone, Copy, Debug)]
pub struct AttachedPayloadResolutionInput<'a> {
    pub entity_id: Uuid,
    pub shared_metadata: &'a Value,
}

pub async fn prepare_attached_values_update<C>(
    db: &C,
    entity: AttachedEntityRef<'_>,
    schema: CustomFieldsSchema,
    locale: &str,
    existing_metadata: &Value,
    payload: Option<Value>,
) -> Result<PreparedAttachedValuesWrite, FlexError>
where
    C: ConnectionTrait,
{
    let exact_locale = attached_values::canonical_locale(locale)?;
    let existing_localized = load_exact_locale_values(
        db,
        entity.tenant_id,
        entity.entity_type,
        entity.entity_id,
        exact_locale.as_str(),
    )
    .await?
    .unwrap_or_else(|| Value::Object(Map::new()));

    prepare_attached_values_update_from_values(
        schema,
        exact_locale.as_str(),
        existing_metadata,
        existing_localized,
        payload,
    )
}

/// Prepare attached values write for a donor entity being updated.
///
/// Merges unmanaged/reserved donor metadata patch with existing donor metadata,
/// extracts and validates active Flex custom fields against existing localized rows,
/// and produces a single unified `PreparedAttachedValuesWrite`.
pub async fn prepare_donor_attached_values_update<C>(
    db: &C,
    entity: AttachedEntityRef<'_>,
    schema: CustomFieldsSchema,
    locale: &str,
    existing_donor_metadata: &Value,
    donor_patch: Option<&Value>,
) -> Result<PreparedAttachedValuesWrite, FlexError>
where
    C: ConnectionTrait,
{
    let locale = attached_values::canonical_locale(locale)?;
    let existing_localized = load_exact_locale_values(
        db,
        entity.tenant_id,
        entity.entity_type,
        entity.entity_id,
        &locale,
    )
    .await?
    .unwrap_or_else(|| Value::Object(Map::new()));
    prepare_donor_attached_values_update_from_values(
        schema,
        &locale,
        existing_donor_metadata,
        existing_localized,
        donor_patch,
    )
}

/// Resolve attached Flex payloads for a bounded owner batch.
///
/// The batch storage query is owned by Flex and reuses the existing bounded
/// Translation storage loader. Singleton resolution delegates to this function
/// so locale precedence and shared/localized metadata semantics cannot drift.
pub async fn resolve_attached_payloads<C>(
    db: &C,
    tenant_id: Uuid,
    entity_type: &str,
    schema: CustomFieldsSchema,
    inputs: &[AttachedPayloadResolutionInput<'_>],
    preferred_locale: &str,
    tenant_default_locale: &str,
) -> Result<BTreeMap<Uuid, Option<Value>>, FlexError>
where
    C: ConnectionTrait,
{
    const MAX_BATCH: usize =
        crate::attached_translation_storage::MAX_ATTACHED_TRANSLATION_STORAGE_BATCH;

    if inputs.len() > MAX_BATCH {
        return Err(FlexError::Database(format!(
            "attached payload resolution batch exceeds {MAX_BATCH} entities"
        )));
    }

    let mut seen = HashSet::with_capacity(inputs.len());
    for input in inputs {
        if input.entity_id.is_nil() {
            return Err(FlexError::Database(
                "attached payload resolution entity id must not be nil".to_string(),
            ));
        }
        if !seen.insert(input.entity_id) {
            return Err(FlexError::Database(format!(
                "duplicate attached payload resolution entity {}",
                input.entity_id
            )));
        }
    }

    let mut resolved = BTreeMap::new();
    if inputs.is_empty() {
        return Ok(resolved);
    }

    let resolver = attached_values::AttachedPayloadResolver::new(
        &schema,
        preferred_locale,
        tenant_default_locale,
    );
    if !schema
        .active_definitions()
        .iter()
        .any(|definition| definition.is_localized)
    {
        for input in inputs {
            resolved.insert(
                input.entity_id,
                resolver.resolve(input.shared_metadata, None),
            );
        }
        return Ok(resolved);
    }

    let entity_ids = inputs
        .iter()
        .map(|input| input.entity_id)
        .collect::<Vec<_>>();
    let localized_by_entity =
        crate::attached_translation_storage::load_attached_translation_localized_values(
            db,
            tenant_id,
            entity_type,
            &entity_ids,
        )
        .await?;

    for input in inputs {
        let payload = resolver.resolve(
            input.shared_metadata,
            localized_by_entity.get(&input.entity_id),
        );
        resolved.insert(input.entity_id, payload);
    }

    Ok(resolved)
}

pub async fn resolve_attached_payload<C>(
    db: &C,
    entity: AttachedEntityRef<'_>,
    schema: CustomFieldsSchema,
    shared_metadata: &Value,
    preferred_locale: &str,
    tenant_default_locale: &str,
) -> Result<Option<Value>, FlexError>
where
    C: ConnectionTrait,
{
    let resolved = resolve_attached_payloads(
        db,
        entity.tenant_id,
        entity.entity_type,
        schema,
        &[AttachedPayloadResolutionInput {
            entity_id: entity.entity_id,
            shared_metadata,
        }],
        preferred_locale,
        tenant_default_locale,
    )
    .await?;

    Ok(resolved.into_values().next().flatten())
}

pub async fn persist_localized_values(
    db: &DatabaseTransaction,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    locale: &str,
    values: &Value,
) -> Result<(), FlexError> {
    let locale = attached_values::canonical_locale(locale)?;
    if tenant_id.is_nil() || entity_id.is_nil() {
        return Err(FlexError::InvalidFieldKey(
            "custom-field storage requires non-nil tenant and entity identities".into(),
        ));
    }
    if !crate::is_valid_flex_entity_type(entity_type) {
        return Err(FlexError::UnknownEntityType(entity_type.into()));
    }
    // Non-object input is not an empty replacement.
    let desired = values.as_object().cloned().ok_or_else(|| {
        FlexError::InvalidFieldKey("localized custom-field data must be a JSON object".into())
    })?;
    let existing = Entity::find()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::EntityType.eq(entity_type))
        .filter(Column::EntityId.eq(entity_id))
        .filter(Column::Locale.eq(locale.as_str()))
        .all(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;

    let mut existing_by_key = HashMap::new();
    for row in existing {
        existing_by_key.insert(row.field_key.clone(), row);
    }

    let keys_to_delete: Vec<String> = existing_by_key
        .keys()
        .filter(|key| !desired.contains_key(*key))
        .cloned()
        .collect();

    if !keys_to_delete.is_empty() {
        Entity::delete_many()
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::EntityType.eq(entity_type))
            .filter(Column::EntityId.eq(entity_id))
            .filter(Column::Locale.eq(locale.as_str()))
            .filter(Column::FieldKey.is_in(keys_to_delete))
            .exec(db)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
    }

    for (field_key, value) in desired {
        if let Some(row) = existing_by_key.remove(&field_key) {
            let mut model: ActiveModel = row.into();
            model.value = Set(value);
            model
                .update(db)
                .await
                .map_err(|error| FlexError::Database(error.to_string()))?;
        } else {
            ActiveModel {
                id: Set(rustok_core::generate_id()),
                tenant_id: Set(tenant_id),
                entity_type: Set(entity_type.to_string()),
                entity_id: Set(entity_id),
                field_key: Set(field_key),
                locale: Set(locale.clone()),
                value: Set(value),
                created_at: sea_orm::ActiveValue::NotSet,
                updated_at: sea_orm::ActiveValue::NotSet,
            }
            .insert(db)
            .await
            .map_err(|error| FlexError::Database(error.to_string()))?;
        }
    }

    Ok(())
}

pub async fn delete_attached_localized_values<C>(
    db: &C,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<u64, FlexError>
where
    C: ConnectionTrait,
{
    match Entity::delete_many()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::EntityType.eq(entity_type))
        .filter(Column::EntityId.eq(entity_id))
        .exec(db)
        .await
    {
        Ok(result) => Ok(result.rows_affected),
        Err(error) if is_missing_attached_storage_error(&error.to_string()) => Ok(0),
        Err(error) => Err(FlexError::Database(error.to_string())),
    }
}

pub async fn load_exact_locale_values<C>(
    db: &C,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    locale: &str,
) -> Result<Option<Value>, FlexError>
where
    C: ConnectionTrait,
{
    let rows = Entity::find()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::EntityType.eq(entity_type))
        .filter(Column::EntityId.eq(entity_id))
        .filter(Column::Locale.eq(locale))
        .all(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;

    if rows.is_empty() {
        return Ok(None);
    }

    let mut values = Map::new();
    for row in rows {
        if values.insert(row.field_key, row.value).is_some() {
            return Err(FlexError::Database(
                "duplicate exact attached locale value".to_owned(),
            ));
        }
    }
    Ok(Some(Value::Object(values)))
}

pub async fn load_localized_values_by_locale<C>(
    db: &C,
    tenant_id: Uuid,
    entity_type: &str,
    entity_id: Uuid,
) -> Result<BTreeMap<String, Map<String, Value>>, FlexError>
where
    C: ConnectionTrait,
{
    let rows = Entity::find()
        .filter(Column::TenantId.eq(tenant_id))
        .filter(Column::EntityType.eq(entity_type))
        .filter(Column::EntityId.eq(entity_id))
        .all(db)
        .await
        .map_err(|error| FlexError::Database(error.to_string()))?;

    let mut localized_by_locale: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for row in rows {
        let Some(locale) = normalize_locale_tag(&row.locale) else {
            continue;
        };
        localized_by_locale
            .entry(locale)
            .or_default()
            .insert(row.field_key, row.value);
    }

    Ok(localized_by_locale)
}

fn is_missing_attached_storage_error(message: &str) -> bool {
    let normalized = message.to_ascii_lowercase();
    normalized.contains("no such table: flex_attached_localized_values")
        || normalized.contains("relation \"flex_attached_localized_values\" does not exist")
        || normalized.contains("relation 'flex_attached_localized_values' does not exist")
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use sea_orm::{
        ActiveModelTrait, ConnectionTrait, Database, DatabaseBackend, EntityTrait, Set, Statement,
    };
    use serde_json::{Map, json};
    use uuid::Uuid;

    use rustok_core::field_schema::{CustomFieldsSchema, FieldDefinition, FieldType, FlexError};

    use super::{
        ActiveModel, AttachedEntityRef, AttachedPayloadResolutionInput, Entity,
        delete_attached_localized_values, merge_reserved_donor_metadata,
        prepare_attached_values_create, prepare_attached_values_update,
        prepare_donor_attached_values_create, prepare_donor_attached_values_update,
        resolve_attached_payloads, split_donor_metadata,
    };

    fn definition(field_key: &str, is_localized: bool) -> FieldDefinition {
        FieldDefinition {
            field_key: field_key.to_string(),
            field_type: FieldType::Text,
            label: HashMap::from([("en".to_string(), field_key.to_string())]),
            description: None,
            is_localized,
            is_required: false,
            default_value: None,
            validation: None,
            position: 0,
            is_active: true,
        }
    }

    #[test]
    fn prepare_write_moves_localized_fields_out_of_owner_metadata() {
        let schema =
            CustomFieldsSchema::new(vec![definition("nickname", false), definition("bio", true)]);
        let prepared = prepare_attached_values_create(
            schema,
            Some(json!({"nickname": "neo", "bio": "Привет"})),
            "ru",
        )
        .expect("write should prepare");

        assert_eq!(prepared.metadata, Some(json!({"nickname": "neo"})));
        assert_eq!(prepared.localized_values, Some(json!({"bio": "Привет"})));
        assert_eq!(prepared.locale.as_deref(), Some("ru"));
    }

    #[test]
    fn create_rejects_invalid_locale_instead_of_using_platform_fallback() {
        let schema = CustomFieldsSchema::new(vec![definition("bio", true)]);

        let error = prepare_attached_values_create(
            schema,
            Some(json!({"bio": "Biography"})),
            "not a locale",
        )
        .expect_err("invalid authoring locale must not write to a fallback locale");

        assert!(matches!(error, FlexError::InvalidLocale(locale) if locale == "not a locale"));
    }

    #[tokio::test]
    async fn delete_attached_localized_values_is_noop_when_storage_is_absent() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");

        let deleted =
            delete_attached_localized_values(&db, Uuid::new_v4(), "product", Uuid::new_v4())
                .await
                .expect("missing storage should be tolerated");

        assert_eq!(deleted, 0);
    }

    #[tokio::test]
    async fn delete_attached_localized_values_removes_only_requested_owner_rows() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");

        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            r#"
            CREATE TABLE flex_attached_localized_values (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                field_key TEXT NOT NULL,
                locale TEXT NOT NULL,
                value TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#
            .to_string(),
        ))
        .await
        .expect("table should be created");

        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();
        let other_entity_id = Uuid::new_v4();

        for (owner_id, field_key) in [(entity_id, "bio"), (other_entity_id, "tagline")] {
            ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant_id),
                entity_type: Set("product".to_string()),
                entity_id: Set(owner_id),
                field_key: Set(field_key.to_string()),
                locale: Set("en".to_string()),
                value: Set(json!(field_key)),
                created_at: sea_orm::ActiveValue::NotSet,
                updated_at: sea_orm::ActiveValue::NotSet,
            }
            .insert(&db)
            .await
            .expect("row should insert");
        }

        let deleted = delete_attached_localized_values(&db, tenant_id, "product", entity_id)
            .await
            .expect("owner rows should delete");

        assert_eq!(deleted, 1);

        let remaining = Entity::find().all(&db).await.expect("rows should load");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].entity_id, other_entity_id);
    }

    #[tokio::test]
    async fn update_does_not_seed_a_locale_from_another_locale() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");

        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            r#"
            CREATE TABLE flex_attached_localized_values (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                field_key TEXT NOT NULL,
                locale TEXT NOT NULL,
                value TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#
            .to_string(),
        ))
        .await
        .expect("table should be created");

        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();
        ActiveModel {
            id: Set(Uuid::new_v4()),
            tenant_id: Set(tenant_id),
            entity_type: Set("product".to_string()),
            entity_id: Set(entity_id),
            field_key: Set("bio".to_string()),
            locale: Set("ru".to_string()),
            value: Set(json!("Russian biography")),
            created_at: sea_orm::ActiveValue::NotSet,
            updated_at: sea_orm::ActiveValue::NotSet,
        }
        .insert(&db)
        .await
        .expect("source locale row should insert");

        let schema =
            CustomFieldsSchema::new(vec![definition("bio", true), definition("tagline", true)]);
        let prepared = prepare_attached_values_update(
            &db,
            AttachedEntityRef {
                tenant_id,
                entity_type: "product",
                entity_id,
            },
            schema,
            "en",
            &json!({}),
            Some(json!({"tagline": "English tagline"})),
        )
        .await
        .expect("exact locale update should prepare");

        assert_eq!(prepared.locale.as_deref(), Some("en"));
        assert_eq!(
            prepared.localized_values,
            Some(json!({"tagline": "English tagline"}))
        );
    }

    #[test]
    fn split_donor_metadata_routes_only_known_flex_keys() {
        let schema =
            CustomFieldsSchema::new(vec![definition("fit", false), definition("material", true)]);
        let payload = json!({
            "fit": "regular",
            "material": "linen",
            "shipping_profile": { "slug": "default" },
            "internal_flag": true,
        });

        let (reserved, flex) = split_donor_metadata(&schema, &payload);

        assert_eq!(
            reserved.get("shipping_profile"),
            Some(&json!({ "slug": "default" }))
        );
        assert_eq!(reserved.get("internal_flag"), Some(&json!(true)));
        assert_eq!(reserved.get("fit"), None);
        assert_eq!(reserved.get("material"), None);

        assert_eq!(flex.get("fit"), Some(&json!("regular")));
        assert_eq!(flex.get("material"), Some(&json!("linen")));
        assert_eq!(flex.get("shipping_profile"), None);
    }

    #[test]
    fn merge_reserved_donor_metadata_keeps_reserved_and_writes_flex_values() {
        let mut reserved = Map::new();
        reserved.insert("shipping_profile".to_string(), json!({ "slug": "express" }));

        let flex = json!({
            "fit": "oversized",
            "material": "cotton",
        });

        let merged = merge_reserved_donor_metadata(reserved, Some(flex));

        assert_eq!(
            merged,
            json!({
                "shipping_profile": { "slug": "express" },
                "fit": "oversized",
                "material": "cotton",
            })
        );
    }

    #[test]
    fn prepare_donor_attached_values_create_splits_and_merges_donor_metadata() {
        let schema = CustomFieldsSchema::new(vec![
            definition("fit", false),
            definition("care_instructions", true),
        ]);

        let payload = json!({
            "shipping_profile": { "slug": "express" },
            "fit": "regular",
            "care_instructions": "hand wash only",
        });

        let prepared = prepare_donor_attached_values_create(schema, &payload, "en")
            .expect("prepare donor create");

        assert_eq!(
            prepared.metadata,
            Some(json!({
                "shipping_profile": { "slug": "express" },
                "fit": "regular",
            }))
        );
        assert_eq!(
            prepared.localized_values,
            Some(json!({
                "care_instructions": "hand wash only",
            }))
        );
        assert_eq!(prepared.locale.as_deref(), Some("en"));
    }

    async fn setup_attached_test_db() -> sea_orm::DatabaseConnection {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");

        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            r#"
            CREATE TABLE flex_attached_localized_values (
                id TEXT PRIMARY KEY NOT NULL,
                tenant_id TEXT NOT NULL,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                field_key TEXT NOT NULL,
                locale TEXT NOT NULL,
                value TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            )
            "#
            .to_string(),
        ))
        .await
        .expect("table should be created");

        db
    }

    #[tokio::test]
    async fn shared_only_donor_read_does_not_require_localized_storage() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");
        let entity_id = Uuid::new_v4();
        let metadata = json!({"nickname": "neo", "source": "order"});
        let schema = CustomFieldsSchema::new(vec![definition("nickname", false)]);
        let inputs = [AttachedPayloadResolutionInput {
            entity_id,
            shared_metadata: &metadata,
        }];

        let resolved =
            resolve_attached_payloads(&db, Uuid::new_v4(), "order", schema, &inputs, "fr", "en")
                .await
                .expect("shared-only reads must not query localized storage");

        assert_eq!(resolved.get(&entity_id), Some(&Some(metadata)));
    }

    #[tokio::test]
    async fn resolve_attached_payloads_resolves_bounded_batch_with_locale_fallback() {
        let db = setup_attached_test_db().await;
        let tenant_id = Uuid::new_v4();
        let first_id = Uuid::new_v4();
        let second_id = Uuid::new_v4();
        let first_metadata = json!({"nickname": "neo"});
        let second_metadata = json!({"nickname": "trinity"});

        for (entity_id, locale, value) in [
            (first_id, "fr", "French bio"),
            (first_id, "en", "English bio"),
            (second_id, "en", "Second English bio"),
        ] {
            ActiveModel {
                id: Set(Uuid::new_v4()),
                tenant_id: Set(tenant_id),
                entity_type: Set("topic".to_string()),
                entity_id: Set(entity_id),
                field_key: Set("bio".to_string()),
                locale: Set(locale.to_string()),
                value: Set(json!(value)),
                created_at: sea_orm::ActiveValue::NotSet,
                updated_at: sea_orm::ActiveValue::NotSet,
            }
            .insert(&db)
            .await
            .expect("localized row should insert");
        }

        let schema =
            CustomFieldsSchema::new(vec![definition("nickname", false), definition("bio", true)]);
        let inputs = vec![
            AttachedPayloadResolutionInput {
                entity_id: first_id,
                shared_metadata: &first_metadata,
            },
            AttachedPayloadResolutionInput {
                entity_id: second_id,
                shared_metadata: &second_metadata,
            },
        ];

        let resolved =
            resolve_attached_payloads(&db, tenant_id, "topic", schema, &inputs, "fr", "en")
                .await
                .expect("batch attached payload resolution should succeed");

        assert_eq!(
            resolved.get(&first_id),
            Some(&Some(json!({"nickname": "neo", "bio": "French bio"})))
        );
        assert_eq!(
            resolved.get(&second_id),
            Some(&Some(
                json!({"nickname": "trinity", "bio": "Second English bio"})
            ))
        );
    }

    #[tokio::test]
    async fn prepare_donor_attached_values_update_preserves_reserved_and_updates_flex() {
        let db = setup_attached_test_db().await;
        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();
        let schema = CustomFieldsSchema::new(vec![
            definition("fit", false),
            definition("care_instructions", true),
        ]);

        let existing_metadata = json!({
            "shipping_profile": { "slug": "standard" },
            "fit": "slim",
        });
        let patch = json!({
            "shipping_profile": { "slug": "express" },
            "care_instructions": "dry clean only",
        });

        let prepared = prepare_donor_attached_values_update(
            &db,
            AttachedEntityRef {
                tenant_id,
                entity_type: "product",
                entity_id,
            },
            schema,
            "en",
            &existing_metadata,
            Some(&patch),
        )
        .await
        .expect("prepare donor update");

        assert_eq!(
            prepared.metadata,
            Some(json!({
                "shipping_profile": { "slug": "express" },
                "fit": "slim",
            }))
        );
        assert_eq!(
            prepared.localized_values,
            Some(json!({
                "care_instructions": "dry clean only",
            }))
        );
        assert_eq!(prepared.locale.as_deref(), Some("en"));
    }

    #[tokio::test]
    async fn prepare_update_migrates_legacy_shared_value_when_field_becomes_localized() {
        let db = setup_attached_test_db().await;
        let tenant_id = Uuid::new_v4();
        let entity_id = Uuid::new_v4();

        let existing_metadata = json!({
            "nickname": "Neo",
        });

        let schema = CustomFieldsSchema::new(vec![definition("nickname", true)]);

        let prepared = prepare_attached_values_update(
            &db,
            AttachedEntityRef {
                tenant_id,
                entity_type: "customer",
                entity_id,
            },
            schema,
            "en",
            &existing_metadata,
            None,
        )
        .await
        .expect("prepare update should migrate legacy value");

        assert_eq!(
            prepared.localized_values,
            Some(json!({
                "nickname": "Neo",
            }))
        );
        assert_eq!(prepared.metadata, None);
    }
}

mod translation;
mod variant;
mod variant_translation;

use super::*;
use crate::services::catalog_references::lock_sqlite_product_in_tx;
use crate::services::write_transaction::record_product_operation_result;
use rustok_api::TenantLocale;
use rustok_translation_targets::{
    TranslationPatchIssue, TranslationPatchIssueSeverity, TranslationPatchRequest,
    TranslationPatchValidation, TranslationResourceSnapshot,
    provider_support::{merged_patch_values, validate_patch_against_snapshot},
};
use sea_orm::{ColumnTrait, ConnectionTrait};

const MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH: usize = 1_000;
const MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_BATCH: usize = 10_000;
const MAX_ATTRIBUTE_VALUE_BATCHES_PER_COMMAND: usize = 128;
const MAX_ATTRIBUTE_VALUE_PATCHES_PER_COMMAND: usize = 100_000;
const MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_COMMAND: usize = 100_000;

/// Match Rust str::trim's Unicode White_Space set in publication SQL.
/// Only fixed owner column expressions are passed here, never request text.
fn nonblank_attribute_text_sql(backend: DatabaseBackend, column: &str) -> String {
    const WHITESPACE: &str = "\u{0009}\u{000a}\u{000b}\u{000c}\u{000d}\u{0020}\u{0085}\u{00a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}";
    let trim_function = if backend == DatabaseBackend::Postgres {
        "btrim"
    } else {
        "trim"
    };
    format!("NULLIF({trim_function}({column}, '{WHITESPACE}'), '') IS NOT NULL")
}

/// Validates patch shape and bounds before any ID-based SQL query is constructed.
fn validate_attribute_value_patch_batch(
    patches: &[ProductAttributeValuePatch],
) -> CommerceResult<usize> {
    if patches.len() > MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH {
        return Err(CommerceError::Validation(format!(
            "attribute value batch exceeds the maximum of {MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH} patches"
        )));
    }

    let mut option_count = 0usize;
    for patch in patches {
        let count = match &patch.value {
            ProductAttributeValuePatchValue::Select(_) => 1,
            ProductAttributeValuePatchValue::Multiselect(option_ids) => option_ids.len(),
            _ => 0,
        };
        option_count = option_count.checked_add(count).ok_or_else(|| {
            CommerceError::Validation("attribute option selection count overflow".to_owned())
        })?;
        if option_count > MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_BATCH {
            return Err(CommerceError::Validation(format!(
                "attribute value batch exceeds the maximum of {MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_BATCH} selected option IDs"
            )));
        }
    }

    let mut seen_attributes = HashSet::with_capacity(patches.len());
    let mut seen_options = HashSet::with_capacity(option_count);
    for patch in patches {
        validate_uuid("attribute_id", patch.attribute_id)?;
        if !seen_attributes.insert(patch.attribute_id) {
            return Err(CommerceError::Validation(format!(
                "attribute {} occurs more than once in one patch request",
                patch.attribute_id
            )));
        }

        match &patch.value {
            ProductAttributeValuePatchValue::Select(option_id) => {
                validate_uuid("option_id", *option_id)?;
                if !seen_options.insert(*option_id) {
                    return Err(CommerceError::Validation(format!(
                        "option {} occurs more than once in one patch request",
                        option_id
                    )));
                }
            }
            ProductAttributeValuePatchValue::Multiselect(option_ids) => {
                for option_id in option_ids {
                    validate_uuid("option_id", *option_id)?;
                    if !seen_options.insert(*option_id) {
                        return Err(CommerceError::Validation(format!(
                            "option {} occurs more than once in one patch request",
                            option_id
                        )));
                    }
                }
            }
            _ => {}
        }
    }

    Ok(option_count)
}

fn validate_attribute_value_attribute_ids(attribute_ids: &[Uuid]) -> CommerceResult<()> {
    if attribute_ids.len() > MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH {
        return Err(CommerceError::Validation(format!(
            "detached attribute cleanup exceeds the maximum of {MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH} attribute IDs"
        )));
    }

    let mut seen = HashSet::with_capacity(attribute_ids.len());
    for attribute_id in attribute_ids {
        validate_uuid("attribute_id", *attribute_id)?;
        if !seen.insert(*attribute_id) {
            return Err(CommerceError::Validation(format!(
                "attribute {} occurs more than once",
                attribute_id
            )));
        }
    }
    Ok(())
}

fn validate_attribute_value_batches(
    batches: &[crate::dto::ProductAttributeValueBatch],
) -> CommerceResult<()> {
    if batches.len() > MAX_ATTRIBUTE_VALUE_BATCHES_PER_COMMAND {
        return Err(CommerceError::Validation(format!(
            "attribute value command exceeds the maximum of {MAX_ATTRIBUTE_VALUE_BATCHES_PER_COMMAND} locale batches"
        )));
    }

    let mut total_patches = 0usize;
    let mut total_option_ids = 0usize;
    for batch in batches {
        let option_count = validate_attribute_value_patch_batch(&batch.patches)?;
        total_patches = total_patches
            .checked_add(batch.patches.len())
            .ok_or_else(|| {
                CommerceError::Validation("attribute patch count overflow".to_owned())
            })?;
        total_option_ids = total_option_ids.checked_add(option_count).ok_or_else(|| {
            CommerceError::Validation("attribute option count overflow".to_owned())
        })?;

        if total_patches > MAX_ATTRIBUTE_VALUE_PATCHES_PER_COMMAND {
            return Err(CommerceError::Validation(format!(
                "attribute value command exceeds the maximum of {MAX_ATTRIBUTE_VALUE_PATCHES_PER_COMMAND} patches"
            )));
        }
        if total_option_ids > MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_COMMAND {
            return Err(CommerceError::Validation(format!(
                "attribute value command exceeds the maximum of {MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_COMMAND} selected option IDs"
            )));
        }
    }
    Ok(())
}

fn non_empty_attribute_value_batches(
    batches: &[crate::dto::ProductAttributeValueBatch],
) -> Vec<&crate::dto::ProductAttributeValueBatch> {
    batches
        .iter()
        .filter(|batch| !batch.patches.is_empty())
        .collect()
}

async fn lock_product_for_update_in_tx(
    txn: &DatabaseTransaction,
    tenant_id: Uuid,
    product_id: Uuid,
) -> CommerceResult<crate::entities::product::Model> {
    super::policy::lock_schema_for_product_write(txn, tenant_id).await?;
    let query = crate::entities::product::Entity::find_by_id(product_id)
        .filter(crate::entities::product::Column::TenantId.eq(tenant_id));
    let product = match txn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            query.lock_exclusive().one(txn).await?
        }
        DatabaseBackend::Sqlite => {
            if !lock_sqlite_product_in_tx(txn, tenant_id, product_id).await? {
                return Err(CommerceError::ProductNotFound(product_id));
            }
            query.one(txn).await?
        }
        _ => query.one(txn).await?,
    };
    product.ok_or(CommerceError::ProductNotFound(product_id))
}

#[derive(FromQueryResult)]
struct AttributeTranslationValidationRow {
    value_type: String,
    is_localized: bool,
    validation: Value,
}

pub(crate) async fn validate_localized_attribute_translation_in<C>(
    conn: &C,
    taxonomy_port: &crate::ports::NativeProductTaxonomyPort,
    tenant_id: Uuid,
    primary_category_id: Option<Uuid>,
    attribute_id: Uuid,
    value: &str,
) -> CommerceResult<()>
where
    C: ConnectionTrait + crate::ports::AsTaxonomyConnection,
{
    let definition = AttributeTranslationValidationRow::find_by_statement(
        Statement::from_sql_and_values(
            conn.get_database_backend(),
            "SELECT value_type, is_localized, validation FROM product_attributes WHERE tenant_id = $1 AND id = $2",
            vec![tenant_id.into(), attribute_id.into()],
        ),
    )
    .one(conn)
    .await?
    .ok_or_else(|| {
        CommerceError::Validation(
            "Localized Product attribute no longer exists".to_owned(),
        )
    })?;

    let value_type = AttributeValueType::from_storage(&definition.value_type)
        .map_err(map_schema_resolution_error)?;
    if !definition.is_localized
        || !matches!(
            value_type,
            AttributeValueType::Text | AttributeValueType::Textarea | AttributeValueType::Richtext
        )
    {
        return Err(CommerceError::Validation(
            "Translation target is not a localized text attribute".to_owned(),
        ));
    }

    let validation = if let Some(category_id) = primary_category_id {
        let form = ProductCatalogSchemaService::load_effective_form_for_category_in(
            conn,
            taxonomy_port,
            tenant_id,
            category_id,
            std::slice::from_ref(&attribute_id),
        )
        .await?;
        form.attributes
            .into_iter()
            .find(|binding| binding.attribute_id == attribute_id)
            .map(|binding| binding.validation)
            .unwrap_or(definition.validation)
    } else {
        definition.validation
    };

    attribute_validation::validate_localized_text_translation_value(
        attribute_id,
        value_type,
        &validation,
        value,
    )
}

#[derive(FromQueryResult)]
struct ProductAttributeScopeRow {
    id: Uuid,
    scope: String,
}

fn localized_translation_value_issue(value: &str) -> Option<(&'static str, &'static str)> {
    if value.trim().is_empty() {
        Some((
            "required_target_value_missing",
            "the exact target locale requires a non-empty attribute value",
        ))
    } else if value.contains('\0') {
        Some((
            "target_value_invalid_character",
            "Product attribute text cannot contain a NUL character",
        ))
    } else {
        None
    }
}

fn rejected_localized_value(
    snapshot: &TranslationResourceSnapshot,
    code: &str,
    message: &str,
) -> TranslationPatchValidation {
    TranslationPatchValidation {
        accepted: false,
        issues: vec![TranslationPatchIssue {
            field: snapshot
                .fields
                .first()
                .map(|field| field.descriptor.key.clone()),
            severity: TranslationPatchIssueSeverity::Error,
            code: code.to_string(),
            message: message.to_string(),
        }],
    }
}

fn prepare_localized_value_patch(
    request: &TranslationPatchRequest,
    snapshot: &TranslationResourceSnapshot,
) -> Result<String, TranslationPatchValidation> {
    let validation = validate_patch_against_snapshot(request, snapshot);
    if !validation.accepted {
        return Err(validation);
    }
    let value = merged_patch_values(request, snapshot)
        .remove("value")
        .flatten()
        .unwrap_or_default();
    if let Some((code, message)) = localized_translation_value_issue(&value) {
        return Err(rejected_localized_value(snapshot, code, message));
    }
    Ok(value)
}

#[derive(FromQueryResult)]
struct AttributeTranslationProductRow {
    primary_category_id: Option<Uuid>,
}

impl ProductCatalogSchemaService {
    /// Advisory read-only check. The writer rechecks effective rules under the
    /// Product and schema locks; preflight does not reserve a policy version.
    async fn preview_localized_value_policy(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        attribute_id: Uuid,
        value: &str,
        snapshot: &TranslationResourceSnapshot,
    ) -> CommerceResult<TranslationPatchValidation> {
        use crate::entities::product::{Column, Entity};

        let product = Entity::find_by_id(product_id)
            .filter(Column::TenantId.eq(tenant_id))
            .select_only()
            .column(Column::PrimaryCategoryId)
            .into_model::<AttributeTranslationProductRow>()
            .one(&self.db)
            .await?
            .ok_or(CommerceError::ProductNotFound(product_id))?;
        let taxonomy_port = self.taxonomy();
        match validate_localized_attribute_translation_in(
            &self.db,
            taxonomy_port.as_ref(),
            tenant_id,
            product.primary_category_id,
            attribute_id,
            value,
        )
        .await
        {
            Ok(()) => Ok(TranslationPatchValidation {
                accepted: true,
                issues: Vec::new(),
            }),
            Err(CommerceError::Validation(message)) => {
                let public_message = attribute_validation::attribute_validation_rule_of(&message)
                    .map(attribute_validation::attribute_validation_public_message)
                    .unwrap_or("Product attribute value violates the schema validation rules");
                Ok(rejected_localized_value(
                    snapshot,
                    "target_value_policy_violation",
                    public_message,
                ))
            }
            Err(error) => Err(error),
        }
    }
}

async fn load_active_attribute_scopes_in<C>(
    conn: &C,
    tenant_id: Uuid,
    bindings: &[crate::services::catalog_schema::AttributeBinding],
) -> CommerceResult<HashMap<Uuid, String>>
where
    C: ConnectionTrait,
{
    let mut attribute_ids = bindings
        .iter()
        .filter(|binding| !binding.is_disabled)
        .map(|binding| binding.attribute_id)
        .collect::<Vec<_>>();
    attribute_ids.sort();
    attribute_ids.dedup();
    if attribute_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let (placeholders, values) = uuid_filter_values(tenant_id, &attribute_ids);
    let rows = ProductAttributeScopeRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        format!(
            "SELECT id, scope FROM product_attributes WHERE tenant_id = $1 AND archived_at IS NULL AND id IN ({placeholders})"
        ),
        values,
    ))
    .all(conn)
    .await?;

    Ok(rows.into_iter().map(|row| (row.id, row.scope)).collect())
}

fn attribute_scope_includes_product(scope: &str) -> bool {
    matches!(scope, "product" | "both")
}

fn attribute_scope_includes_variant(scope: &str) -> bool {
    matches!(scope, "variant" | "both")
}

/// Standalone value commands invalidate document drafts too. Catalog composition
/// does not call this helper: the enclosing document command advances once.
async fn advance_product_value_revision_in_tx(
    txn: &DatabaseTransaction,
    product: &crate::entities::product::Model,
) -> CommerceResult<()> {
    let mut active: crate::entities::product::ActiveModel = product.clone().into();
    active.revision = sea_orm::Set(crate::services::catalog::concurrency::next_revision(
        product.revision,
    )?);
    active.updated_at = sea_orm::Set(chrono::Utc::now().into());
    sea_orm::ActiveModelTrait::update(active, txn).await?;
    Ok(())
}

impl ProductCatalogSchemaService {
    pub async fn load_product_attribute_values(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>> {
        let taxonomy_port = self.taxonomy();
        Self::load_product_attribute_values_in(
            &self.db,
            taxonomy_port.as_ref(),
            tenant_id,
            product_id,
            locale,
        )
        .await
    }

    pub(super) async fn load_product_attribute_values_in<C>(
        conn: &C,
        taxonomy_port: &crate::ports::NativeProductTaxonomyPort,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>>
    where
        C: ConnectionTrait + crate::ports::AsTaxonomyConnection,
    {
        let locale = canonical_value_locale(locale)?;
        ensure_product(conn, tenant_id, product_id).await?;
        let detached_attribute_ids = match Self::load_effective_form_for_product_in(
            conn,
            taxonomy_port,
            tenant_id,
            product_id,
        )
        .await?
        {
            Some(form) => form
                .detached_attribute_ids
                .into_iter()
                .collect::<HashSet<_>>(),
            None => AttributeIdRow::find_by_statement(Statement::from_sql_and_values(
                conn.get_database_backend(),
                "SELECT attribute_id FROM product_attribute_values WHERE tenant_id = $1 AND product_id = $2",
                vec![tenant_id.into(), product_id.into()],
            ))
            .all(conn)
            .await?
            .into_iter()
            .map(|row| row.attribute_id)
            .collect(),
        };

        let rows = ProductAttributeValueRow::find_by_statement(Statement::from_sql_and_values(
            conn.get_database_backend(),
            r#"
            SELECT
                pav.id,
                pav.attribute_id,
                pa.value_type,
                pa.is_localized,
                pav.value_text,
                pav.value_integer,
                pav.value_decimal,
                pav.value_boolean,
                pav.value_date,
                pav.value_datetime,
                pav.value_json,
                pav.detached_at IS NOT NULL AS detached,
                pavt.value_text AS localized_value_text
            FROM product_attribute_values pav
            JOIN product_attributes pa
              ON pa.id = pav.attribute_id AND pa.tenant_id = pav.tenant_id
            LEFT JOIN product_attribute_value_translations pavt
              ON pavt.value_id = pav.id AND pavt.locale = $3
            WHERE pav.tenant_id = $1 AND pav.product_id = $2
            ORDER BY pa.position, pa.code
            "#,
            vec![tenant_id.into(), product_id.into(), locale.clone().into()],
        ))
        .all(conn)
        .await?;

        let option_rows =
            ProductAttributeValueOptionRow::find_by_statement(Statement::from_sql_and_values(
                conn.get_database_backend(),
                r#"
                SELECT pavo.value_id, pavo.option_id
                FROM product_attribute_value_options pavo
                JOIN product_attribute_values pav ON pav.id = pavo.value_id
                WHERE pav.tenant_id = $1 AND pav.product_id = $2
                ORDER BY pavo.option_id
                "#,
                vec![tenant_id.into(), product_id.into()],
            ))
            .all(conn)
            .await?;
        let mut options_by_value: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for row in option_rows {
            options_by_value
                .entry(row.value_id)
                .or_default()
                .push(row.option_id);
        }

        rows.into_iter()
            .map(|row| {
                let option_ids = options_by_value.remove(&row.id).unwrap_or_default();
                let mut record = row.into_record(option_ids)?;
                record.detached = detached_attribute_ids.contains(&record.attribute_id);
                Ok(record)
            })
            .collect()
    }

    pub(crate) async fn validate_product_publish_requirements_in<C>(
        conn: &C,
        taxonomy_port: &crate::ports::NativeProductTaxonomyPort,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> CommerceResult<()>
    where
        C: ConnectionTrait + crate::ports::AsTaxonomyConnection,
    {
        validate_uuid("product_id", product_id)?;
        let Some(form) =
            Self::load_effective_form_for_product_in(conn, taxonomy_port, tenant_id, product_id)
                .await?
        else {
            return Ok(());
        };
        Self::validate_product_publish_requirements_for_form_in(conn, tenant_id, product_id, &form)
            .await
    }

    /// Reuses a precomputed effective form during schema-impact scans, avoiding a category/schema
    /// resolution query for every active Product in the affected category.
    pub(crate) async fn validate_product_publish_requirements_for_form_in<C>(
        conn: &C,
        tenant_id: Uuid,
        product_id: Uuid,
        form: &EffectiveProductForm,
    ) -> CommerceResult<()>
    where
        C: ConnectionTrait,
    {
        validate_uuid("product_id", product_id)?;

        let mut required_product_attribute_ids = Vec::new();
        let mut required_variant_attribute_ids = Vec::new();
        let mut required_product_locales: HashMap<Uuid, Vec<String>> = HashMap::new();
        let mut required_variant_locales: HashMap<Uuid, Vec<String>> = HashMap::new();

        for binding in form
            .attributes
            .iter()
            .filter(|binding| !binding.is_disabled)
        {
            let scope = binding.scope.as_str();
            let rules =
                attribute_validation::parse_product_attribute_validation(&binding.validation)?;
            let is_required =
                binding.is_required || rules.required || !rules.required_locales.is_empty();

            if !matches!(scope, "product" | "variant" | "both") {
                return Err(CommerceError::Validation(format!(
                    "attribute {} has an unsupported scope",
                    binding.attribute_id
                )));
            }

            if is_required && attribute_scope_includes_product(scope) {
                required_product_attribute_ids.push(binding.attribute_id);
            }
            if is_required && attribute_scope_includes_variant(scope) {
                required_variant_attribute_ids.push(binding.attribute_id);
            }
            if !rules.required_locales.is_empty() {
                if attribute_scope_includes_product(scope) {
                    required_product_locales
                        .insert(binding.attribute_id, rules.required_locales.clone());
                }
                if attribute_scope_includes_variant(scope) {
                    required_variant_locales.insert(binding.attribute_id, rules.required_locales);
                }
            }
        }

        required_product_attribute_ids.sort();
        required_product_attribute_ids.dedup();
        required_variant_attribute_ids.sort();
        required_variant_attribute_ids.dedup();

        if !required_product_attribute_ids.is_empty() {
            let localized_text_present =
                nonblank_attribute_text_sql(conn.get_database_backend(), "pavt.value_text");
            let (placeholders, mut values) =
                uuid_filter_values(tenant_id, &required_product_attribute_ids);
            let product_placeholder = format!("${}", values.len() + 1);
            values.push(product_id.into());
            let rows =
                ProductPublishRequirementRow::find_by_statement(Statement::from_sql_and_values(
                    conn.get_database_backend(),
                    format!(
                        r#"
                        SELECT
                            pa.id AS attribute_id,
                            pa.code,
                            pa.value_type,
                            pa.is_localized,
                            pav.value_text,
                            pav.value_integer,
                            pav.value_decimal,
                            pav.value_boolean,
                            pav.value_date,
                            pav.value_datetime,
                            pav.value_json,
                            EXISTS (
                                SELECT 1
                                FROM product_attribute_value_options pavo
                                WHERE pavo.value_id = pav.id
                            ) AS has_option,
                            EXISTS (
                                SELECT 1
                                FROM product_attribute_value_translations pavt
                                WHERE pavt.value_id = pav.id
                                  AND {localized_text_present}
                            ) AS has_localized_text
                        FROM product_attributes pa
                        LEFT JOIN product_attribute_values pav
                          ON pav.tenant_id = pa.tenant_id
                         AND pav.attribute_id = pa.id
                         AND pav.product_id = {product_placeholder}
                        WHERE pa.tenant_id = $1
                          AND pa.archived_at IS NULL
                          AND pa.id IN ({placeholders})
                        "#
                    ),
                    values,
                ))
                .all(conn)
                .await?;

            let present_rows = rows
                .iter()
                .map(|row| row.attribute_id)
                .collect::<HashSet<_>>();
            let mut missing = required_product_attribute_ids
                .iter()
                .filter(|attribute_id| !present_rows.contains(attribute_id))
                .map(|attribute_id| attribute_id.to_string())
                .collect::<Vec<_>>();
            for row in &rows {
                if !row.is_filled()? {
                    missing.push(row.code.clone());
                }
            }
            missing.sort();
            missing.dedup();
            if !missing.is_empty() {
                return Err(CommerceError::Validation(format!(
                    "required product attributes are missing: {}",
                    missing.join(", ")
                )));
            }

            if !required_product_locales.is_empty() {
                let missing_locales = load_missing_required_locales(
                    conn,
                    tenant_id,
                    product_id,
                    &required_product_locales,
                    &present_rows,
                )
                .await?;
                if let Some((attribute_id, locales)) = missing_locales {
                    return Err(attribute_validation::rule_failure(
                        attribute_id,
                        "requiredLocales",
                        format!("missing locales {}", locales.join(", ")),
                    ));
                }
            }
        }

        validate_variant_publish_requirements_in(
            conn,
            tenant_id,
            product_id,
            &required_variant_attribute_ids,
            &required_variant_locales,
        )
        .await
    }

    pub async fn validate_new_product_publish_requirements(
        &self,
        tenant_id: Uuid,
        primary_category_id: Option<Uuid>,
    ) -> CommerceResult<()> {
        let taxonomy_port = self.taxonomy();
        Self::validate_new_product_publish_requirements_in(
            &self.db,
            taxonomy_port.as_ref(),
            tenant_id,
            primary_category_id,
        )
        .await
    }

    /// Validates publish requirements on the caller's connection, so a Product create can check
    /// them inside the same transaction that inserts the product.
    pub(crate) async fn validate_new_product_publish_requirements_in<C>(
        db: &C,
        taxonomy_port: &crate::ports::NativeProductTaxonomyPort,
        tenant_id: Uuid,
        primary_category_id: Option<Uuid>,
    ) -> CommerceResult<()>
    where
        C: ConnectionTrait + crate::ports::AsTaxonomyConnection,
    {
        let Some(category_id) = primary_category_id else {
            return Ok(());
        };
        let form = Self::load_effective_form_for_category_in(
            db,
            taxonomy_port,
            tenant_id,
            category_id,
            &[],
        )
        .await?;
        let attribute_scopes =
            load_active_attribute_scopes_in(db, tenant_id, &form.attributes).await?;
        let mut required_attribute_ids = Vec::new();
        for binding in form.attributes.iter().filter(|binding| {
            !binding.is_disabled
                && attribute_scopes
                    .get(&binding.attribute_id)
                    .is_some_and(|scope| attribute_scope_includes_product(scope.as_str()))
        }) {
            let rules =
                attribute_validation::parse_product_attribute_validation(&binding.validation)?;
            if binding.is_required || rules.required || !rules.required_locales.is_empty() {
                required_attribute_ids.push(binding.attribute_id);
            }
        }
        if required_attribute_ids.is_empty() {
            return Ok(());
        }
        required_attribute_ids.sort();
        required_attribute_ids.dedup();
        let missing = load_attribute_codes(db, tenant_id, &required_attribute_ids).await?;
        Err(CommerceError::Validation(format!(
            "required product attributes are missing: {}",
            missing.join(", ")
        )))
    }

    /// The caller owns the transaction and final publication/receipt boundary.
    /// Shared by standalone value writes and atomic catalog create/update.
    pub(crate) async fn apply_product_attribute_values_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        patches: &[ProductAttributeValuePatch],
        seen_nonlocalized: &mut HashSet<Uuid>,
    ) -> CommerceResult<()> {
        validate_attribute_value_patch_batch(patches)?;
        let locale = canonical_value_locale(locale)?;
        let product = lock_product_for_update_in_tx(txn, tenant_id, product_id).await?;
        let Some(primary_category_id) = product.primary_category_id else {
            return Err(CommerceError::Validation(
                "product must have a primary structural category before attribute values can be saved"
                    .into(),
            ));
        };
        let taxonomy_port = self.taxonomy();
        let form = Self::load_effective_form_for_category_in(
            txn,
            taxonomy_port.as_ref(),
            tenant_id,
            primary_category_id,
            &[],
        )
        .await?;
        let effective_attribute_ids = form
            .attributes
            .iter()
            .filter(|binding| !binding.is_disabled)
            .map(|binding| binding.attribute_id)
            .collect::<HashSet<_>>();
        let validation_by_attribute = form
            .attributes
            .iter()
            .map(|binding| (binding.attribute_id, binding.validation.clone()))
            .collect::<HashMap<_, _>>();

        let patch_attribute_ids = patches
            .iter()
            .map(|patch| patch.attribute_id)
            .collect::<Vec<_>>();
        let definitions = if patch_attribute_ids.is_empty() {
            HashMap::new()
        } else {
            let (placeholders, values) = uuid_filter_values(tenant_id, &patch_attribute_ids);
            ProductAttributeWriteDefinitionRow::find_by_statement(
                Statement::from_sql_and_values(
                    txn.get_database_backend(),
                    format!(
                        "SELECT id, value_type, scope, is_localized, validation FROM product_attributes WHERE tenant_id = $1 AND archived_at IS NULL AND id IN ({placeholders})"
                    ),
                    values,
                ),
            )
            .all(txn)
            .await?
            .into_iter()
            .map(|row| (row.id, row))
            .collect::<HashMap<_, _>>()
        };

        let selected_option_ids = patches
            .iter()
            .flat_map(|patch| match &patch.value {
                ProductAttributeValuePatchValue::Select(option_id) => vec![*option_id],
                ProductAttributeValuePatchValue::Multiselect(option_ids) => option_ids.clone(),
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        let options = if selected_option_ids.is_empty() {
            HashMap::new()
        } else {
            let (placeholders, values) = uuid_filter_values(tenant_id, &selected_option_ids);
            ProductAttributeOptionWriteRow::find_by_statement(Statement::from_sql_and_values(
                txn.get_database_backend(),
                format!(
                    "SELECT id, attribute_id FROM product_attribute_options WHERE tenant_id = $1 AND archived_at IS NULL AND id IN ({placeholders})"
                ),
                values,
            ))
            .all(txn)
            .await?
            .into_iter()
            .map(|row| (row.id, row.attribute_id))
            .collect::<HashMap<_, _>>()
        };

        let no_rules = Value::Object(Default::default());
        let mut seen = HashSet::new();
        for patch in patches {
            validate_uuid("attribute_id", patch.attribute_id)?;
            if !seen.insert(patch.attribute_id) {
                return Err(CommerceError::Validation(format!(
                    "attribute {} occurs more than once in one patch request",
                    patch.attribute_id
                )));
            }
            if !effective_attribute_ids.contains(&patch.attribute_id) {
                return Err(CommerceError::Validation(format!(
                    "attribute {} is outside the product effective schema",
                    patch.attribute_id
                )));
            }
            let definition = definitions.get(&patch.attribute_id).ok_or_else(|| {
                CommerceError::Validation(format!(
                    "attribute {} is not available",
                    patch.attribute_id
                ))
            })?;
            if !definition.is_localized && !seen_nonlocalized.insert(patch.attribute_id) {
                return Err(CommerceError::Validation(
                    "nonlocalized attribute occurs in more than one locale batch".into(),
                ));
            }
            let validation = validation_by_attribute
                .get(&patch.attribute_id)
                .unwrap_or(&no_rules);
            validate_product_value_patch(definition, patch, &options, validation)?;
        }

        for patch in patches {
            let definition = definitions.get(&patch.attribute_id).ok_or_else(|| {
                CommerceError::Validation("validated attribute definition must exist".into())
            })?;
            write_product_value_patch(
                txn,
                tenant_id,
                product_id,
                locale.as_str(),
                definition,
                patch,
            )
            .await?;
        }
        Ok(())
    }

    pub(crate) async fn apply_product_attribute_batches_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
        batches: &[crate::dto::ProductAttributeValueBatch],
    ) -> CommerceResult<bool> {
        validate_attribute_value_batches(batches)?;
        let non_empty_batches = non_empty_attribute_value_batches(batches);
        if non_empty_batches.is_empty() {
            return Ok(false);
        }

        let mut seen_locales = HashSet::new();
        let mut seen_nonlocalized = HashSet::new();
        for batch in non_empty_batches {
            let locale = canonical_value_locale(&batch.locale)?;
            if !seen_locales.insert(locale.clone()) {
                return Err(CommerceError::Validation(
                    "attribute value locale occurs more than once in one catalog command".into(),
                ));
            }
            self.apply_product_attribute_values_in_tx(
                txn,
                tenant_id,
                product_id,
                &locale,
                &batch.patches,
                &mut seen_nonlocalized,
            )
            .await?;
        }
        Ok(true)
    }

    pub async fn save_product_attribute_values(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        product_id: Uuid,
        locale: &str,
        patches: Vec<ProductAttributeValuePatch>,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>> {
        let locale = canonical_value_locale(locale)?;
        validate_uuid("product_id", product_id)?;
        validate_attribute_value_patch_batch(&patches)?;

        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        let product = lock_product_for_update_in_tx(&txn, tenant_id, product_id).await?;
        let taxonomy_port = self.taxonomy();
        if patches.is_empty() {
            let result = Self::load_product_attribute_values_in(
                &txn,
                taxonomy_port.as_ref(),
                tenant_id,
                product_id,
                &locale,
            )
            .await?;
            record_product_operation_result(&result);
            txn.commit().await?;
            return Ok(result);
        }
        self.apply_product_attribute_values_in_tx(
            &txn,
            tenant_id,
            product_id,
            &locale,
            &patches,
            &mut HashSet::new(),
        )
        .await?;
        if product.status == crate::entities::product::ProductStatus::Active {
            Self::validate_product_publish_requirements_in(
                &txn,
                taxonomy_port.as_ref(),
                tenant_id,
                product_id,
            )
            .await?;
        }
        if !patches.is_empty() {
            advance_product_value_revision_in_tx(&txn, &product).await?;
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::ProductAttributeValuesChanged { product_id },
            )
            .await?;
        }
        let result = Self::load_product_attribute_values_in(
            &txn,
            taxonomy_port.as_ref(),
            tenant_id,
            product_id,
            locale.as_str(),
        )
        .await?;
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    pub async fn clear_detached_product_attribute_values(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        product_id: Uuid,
        locale: &str,
        attribute_ids: Vec<Uuid>,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>> {
        let locale = canonical_value_locale(locale)?;
        validate_uuid("product_id", product_id)?;
        validate_attribute_value_attribute_ids(&attribute_ids)?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        let product = lock_product_for_update_in_tx(&txn, tenant_id, product_id).await?;
        let taxonomy_port = self.taxonomy();
        let detached_attribute_ids = match Self::load_effective_form_for_product_in(
            &txn,
            taxonomy_port.as_ref(),
            tenant_id,
            product_id,
        )
        .await?
        {
            Some(form) => form
                .detached_attribute_ids
                .into_iter()
                .collect::<HashSet<_>>(),
            None => AttributeIdRow::find_by_statement(Statement::from_sql_and_values(
                txn.get_database_backend(),
                "SELECT attribute_id FROM product_attribute_values WHERE tenant_id = $1 AND product_id = $2",
                vec![tenant_id.into(), product_id.into()],
            ))
            .all(&txn)
            .await?
            .into_iter()
            .map(|row| row.attribute_id)
            .collect(),
        };
        let target_attribute_ids = if attribute_ids.is_empty() {
            detached_attribute_ids.iter().copied().collect::<Vec<_>>()
        } else {
            let mut seen = HashSet::new();
            for attribute_id in &attribute_ids {
                validate_uuid("attribute_id", *attribute_id)?;
                if !seen.insert(*attribute_id) {
                    return Err(CommerceError::Validation(format!(
                        "attribute {} occurs more than once",
                        attribute_id
                    )));
                }
                if !detached_attribute_ids.contains(attribute_id) {
                    return Err(CommerceError::Validation(format!(
                        "attribute {} is not detached for this product",
                        attribute_id
                    )));
                }
            }
            attribute_ids
        };
        if target_attribute_ids.len() > MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH {
            return Err(CommerceError::Validation(format!(
                "detached Product attribute cleanup exceeds the maximum of {MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH} attribute IDs"
            )));
        }

        if !target_attribute_ids.is_empty() {
            let (placeholders, mut values) = uuid_filter_values(tenant_id, &target_attribute_ids);
            let product_placeholder = format!("${}", values.len() + 1);
            values.push(product_id.into());
            txn.execute_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                format!(
                    r#"
                    DELETE FROM product_attribute_values
                    WHERE tenant_id = $1
                      AND attribute_id IN ({placeholders})
                      AND product_id = {product_placeholder}
                    "#
                ),
                values,
            ))
            .await?;
            advance_product_value_revision_in_tx(&txn, &product).await?;
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::ProductAttributeValuesChanged { product_id },
            )
            .await?;
        }
        let result = Self::load_product_attribute_values_in(
            &txn,
            taxonomy_port.as_ref(),
            tenant_id,
            product_id,
            locale.as_str(),
        )
        .await?;
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }
}

fn canonical_value_locale(locale: &str) -> CommerceResult<String> {
    TenantLocale::new(locale)
        .map(TenantLocale::into_inner)
        .map_err(|error| CommerceError::Validation(error.to_string()))
}

#[derive(FromQueryResult)]
struct MissingVariantAttributeRow {
    variant_label: String,
    attribute_code: String,
}

#[derive(FromQueryResult)]
struct MissingVariantRequiredLocaleRow {
    variant_label: String,
    attribute_code: String,
    locale: String,
}

async fn validate_variant_publish_requirements_in<C>(
    conn: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    required_attribute_ids: &[Uuid],
    required_locales_by_attribute: &HashMap<Uuid, Vec<String>>,
) -> CommerceResult<()>
where
    C: ConnectionTrait,
{
    let localized_text_present =
        nonblank_attribute_text_sql(conn.get_database_backend(), "pvavt.value_text");
    if !required_attribute_ids.is_empty() {
        let scalar_text_present =
            nonblank_attribute_text_sql(conn.get_database_backend(), "pvav.value_text");
        let (placeholders, mut values) = uuid_filter_values(tenant_id, required_attribute_ids);
        let product_placeholder = format!("${}", values.len() + 1);
        values.push(product_id.into());
        let missing =
            MissingVariantAttributeRow::find_by_statement(Statement::from_sql_and_values(
                conn.get_database_backend(),
                format!(
                    r#"
                    SELECT
                        COALESCE(NULLIF(TRIM(pv.sku), ''), CAST(pv.id AS TEXT)) AS variant_label,
                        pa.code AS attribute_code
                    FROM product_variants pv
                    JOIN product_attributes pa
                      ON pa.tenant_id = pv.tenant_id
                     AND pa.archived_at IS NULL
                     AND pa.id IN ({placeholders})
                    LEFT JOIN product_variant_attribute_values pvav
                      ON pvav.tenant_id = pv.tenant_id
                     AND pvav.variant_id = pv.id
                     AND pvav.attribute_id = pa.id
                    WHERE pv.tenant_id = $1
                      AND pv.product_id = {product_placeholder}
                      AND NOT (
                          CASE
                              WHEN pa.is_localized THEN EXISTS (
                                  SELECT 1
                                  FROM product_variant_attribute_value_translations pvavt
                                  WHERE pvavt.value_id = pvav.id
                                    AND {localized_text_present}
                              )
                              WHEN pa.value_type IN ('text', 'textarea', 'richtext')
                                  THEN {scalar_text_present}
                              WHEN pa.value_type = 'integer'
                                  THEN pvav.value_integer IS NOT NULL
                              WHEN pa.value_type = 'decimal'
                                  THEN pvav.value_decimal IS NOT NULL
                              WHEN pa.value_type = 'boolean'
                                  THEN pvav.value_boolean IS NOT NULL
                              WHEN pa.value_type = 'date'
                                  THEN pvav.value_date IS NOT NULL
                              WHEN pa.value_type = 'datetime'
                                  THEN pvav.value_datetime IS NOT NULL
                              WHEN pa.value_type IN ('select', 'multiselect') THEN EXISTS (
                                  SELECT 1
                                  FROM product_variant_attribute_value_options pvaavo
                                  WHERE pvaavo.value_id = pvav.id
                              )
                              WHEN pa.value_type = 'json'
                                  THEN pvav.value_json IS NOT NULL
                              ELSE FALSE
                          END
                      )
                    ORDER BY pv.position, pv.id, pa.position, pa.code
                    LIMIT 1
                    "#
                ),
                values,
            ))
            .one(conn)
            .await?;
        if let Some(row) = missing {
            return Err(CommerceError::Validation(format!(
                "required variant attribute `{}` is missing for variant `{}`",
                row.attribute_code, row.variant_label
            )));
        }
    }

    let mut required_pairs = required_locales_by_attribute
        .iter()
        .flat_map(|(attribute_id, locales)| {
            locales
                .iter()
                .map(move |locale| (*attribute_id, locale.clone()))
        })
        .collect::<Vec<_>>();
    required_pairs.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
    required_pairs.dedup();

    if !required_pairs.is_empty() {
        let backend = conn.get_database_backend();
        let attribute_id_predicate = if backend == DatabaseBackend::Postgres {
            "CAST(pa.id AS TEXT) = required_locales.attribute_id"
        } else {
            "pa.id = required_locales.attribute_id"
        };
        let mut values: Vec<sea_orm::Value> = vec![tenant_id.into(), product_id.into()];
        let mut required_rows = Vec::with_capacity(required_pairs.len());
        for (attribute_id, locale) in required_pairs {
            let attribute_placeholder = format!("${}", values.len() + 1);
            if backend == DatabaseBackend::Postgres {
                values.push(attribute_id.to_string().into());
            } else {
                values.push(attribute_id.into());
            }
            let locale_placeholder = format!("${}", values.len() + 1);
            values.push(locale.into());
            required_rows.push(format!("({attribute_placeholder}, {locale_placeholder})"));
        }

        let missing =
            MissingVariantRequiredLocaleRow::find_by_statement(Statement::from_sql_and_values(
                backend,
                format!(
                    r#"
                    WITH required_locales(attribute_id, locale) AS (
                        VALUES {}
                    )
                    SELECT
                        COALESCE(NULLIF(TRIM(pv.sku), ''), CAST(pv.id AS TEXT)) AS variant_label,
                        pa.code AS attribute_code,
                        required_locales.locale
                    FROM product_variants pv
                    JOIN required_locales ON TRUE
                    JOIN product_attributes pa
                      ON pa.tenant_id = pv.tenant_id
                     AND {attribute_id_predicate}
                     AND pa.archived_at IS NULL
                    LEFT JOIN product_variant_attribute_values pvav
                      ON pvav.tenant_id = pv.tenant_id
                     AND pvav.variant_id = pv.id
                     AND pvav.attribute_id = pa.id
                    WHERE pv.tenant_id = $1
                      AND pv.product_id = $2
                      AND NOT EXISTS (
                          SELECT 1
                          FROM product_variant_attribute_value_translations pvavt
                          WHERE pvavt.value_id = pvav.id
                            AND pvavt.locale = required_locales.locale
                            AND {localized_text_present}
                      )
                    ORDER BY pv.position, pv.id, pa.position, pa.code, required_locales.locale
                    LIMIT 1
                    "#,
                    required_rows.join(", ")
                ),
                values,
            ))
            .one(conn)
            .await?;
        if let Some(row) = missing {
            return Err(CommerceError::Validation(format!(
                "required variant attribute `{}` is missing locale `{}` for variant `{}`",
                row.attribute_code, row.locale, row.variant_label
            )));
        }
    }

    Ok(())
}

#[derive(FromQueryResult)]
struct ProductAttributeValueLocaleRow {
    attribute_id: Uuid,
    locale: String,
}

/// Returns the first declared-locale violation of a required-locale rule, ordered by attribute id.
///
/// The check runs only when a rule declares `requiredLocales`, so tenants without the rule keep
/// the single existing publish-requirement query.
async fn load_missing_required_locales<C>(
    conn: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    required_locales_by_attribute: &HashMap<Uuid, Vec<String>>,
    present_rows: &HashSet<Uuid>,
) -> CommerceResult<Option<(Uuid, Vec<String>)>>
where
    C: ConnectionTrait,
{
    let mut attribute_ids = required_locales_by_attribute
        .keys()
        .copied()
        .filter(|attribute_id| present_rows.contains(attribute_id))
        .collect::<Vec<_>>();
    if attribute_ids.is_empty() {
        return Ok(None);
    }
    attribute_ids.sort();

    let localized_text_present =
        nonblank_attribute_text_sql(conn.get_database_backend(), "pavt.value_text");
    let (placeholders, mut values) = uuid_filter_values(tenant_id, &attribute_ids);
    let product_placeholder = format!("${}", values.len() + 1);
    values.push(product_id.into());
    let filled = ProductAttributeValueLocaleRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        format!(
            r#"
                SELECT pav.attribute_id, pavt.locale
                FROM product_attribute_values pav
                JOIN product_attribute_value_translations pavt
                  ON pavt.value_id = pav.id
                WHERE pav.tenant_id = $1
                  AND pav.attribute_id IN ({placeholders})
                  AND pav.product_id = {product_placeholder}
                  AND {localized_text_present}
                "#
        ),
        values,
    ))
    .all(conn)
    .await?;

    let mut filled_locales: HashMap<Uuid, HashSet<String>> = HashMap::new();
    for row in filled {
        filled_locales
            .entry(row.attribute_id)
            .or_default()
            .insert(row.locale);
    }

    for attribute_id in attribute_ids {
        let Some(required) = required_locales_by_attribute.get(&attribute_id) else {
            continue;
        };
        let filled = filled_locales.get(&attribute_id);
        let missing = required
            .iter()
            .filter(|locale| !filled.is_some_and(|locales| locales.contains(locale.as_str())))
            .cloned()
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Ok(Some((attribute_id, missing)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod variant_publish_requirement_tests {
    use super::*;
    use sea_orm::Database;

    async fn publish_requirement_database() -> sea_orm::DatabaseConnection {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_variants (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL, sku TEXT, position INTEGER NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_attributes (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, code TEXT NOT NULL, value_type TEXT NOT NULL, is_localized BOOLEAN NOT NULL, archived_at TEXT NULL, position INTEGER NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_variant_attribute_values (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, variant_id TEXT NOT NULL, attribute_id TEXT NOT NULL, value_text TEXT NULL, value_integer INTEGER NULL, value_decimal NUMERIC NULL, value_boolean BOOLEAN NULL, value_date TEXT NULL, value_datetime TEXT NULL, value_json TEXT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_variant_attribute_value_options (value_id TEXT NOT NULL, option_id TEXT NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_variant_attribute_value_translations (value_id TEXT NOT NULL, locale TEXT NOT NULL, value_text TEXT NOT NULL)",
        )
        .await
        .unwrap();
        db
    }

    async fn insert_two_variants(
        db: &sea_orm::DatabaseConnection,
        tenant_id: Uuid,
        product_id: Uuid,
        first_variant_id: Uuid,
        second_variant_id: Uuid,
    ) {
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_variants (id, tenant_id, product_id, sku, position) VALUES (?, ?, ?, 'SKU-1', 0), (?, ?, ?, 'SKU-2', 1)",
            [
                first_variant_id.into(),
                tenant_id.into(),
                product_id.into(),
                second_variant_id.into(),
                tenant_id.into(),
                product_id.into(),
            ],
        ))
        .await
        .unwrap();
    }

    #[test]
    fn publish_requirements_are_scoped_to_the_correct_owner() {
        assert!(attribute_scope_includes_product("product"));
        assert!(!attribute_scope_includes_product("variant"));
        assert!(attribute_scope_includes_product("both"));
        assert!(!attribute_scope_includes_variant("product"));
        assert!(attribute_scope_includes_variant("variant"));
        assert!(attribute_scope_includes_variant("both"));
    }

    #[tokio::test]
    async fn publication_text_presence_matches_unicode_trim() {
        let db = publish_requirement_database().await;
        let predicate = nonblank_attribute_text_sql(DatabaseBackend::Sqlite, "input.value_text");
        for (value, expected) in [
            ("", false),
            (" \t\n\r", false),
            ("\u{00a0}\u{2003}\u{3000}", false),
            (" \t cotton \u{00a0}", true),
            ("0", true),
        ] {
            let row = db
                .query_one_raw(Statement::from_sql_and_values(
                    DatabaseBackend::Sqlite,
                    format!("SELECT {predicate} AS present FROM (SELECT $1 AS value_text) input"),
                    [value.into()],
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.try_get::<bool>("", "present").unwrap(), expected);
        }
    }

    #[tokio::test]
    async fn required_variant_value_must_exist_for_every_variant() {
        let db = publish_requirement_database().await;
        let tenant_id = Uuid::new_v4();
        let product_id = Uuid::new_v4();
        let first_variant_id = Uuid::new_v4();
        let second_variant_id = Uuid::new_v4();
        let attribute_id = Uuid::new_v4();
        insert_two_variants(
            &db,
            tenant_id,
            product_id,
            first_variant_id,
            second_variant_id,
        )
        .await;
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_attributes (id, tenant_id, code, value_type, is_localized, archived_at, position) VALUES (?, ?, 'material', 'text', 0, NULL, 0)",
            [attribute_id.into(), tenant_id.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id, value_text) VALUES (?, ?, ?, ?, 'cotton')",
            [
                Uuid::new_v4().into(),
                tenant_id.into(),
                first_variant_id.into(),
                attribute_id.into(),
            ],
        ))
        .await
        .unwrap();

        let error = validate_variant_publish_requirements_in(
            &db,
            tenant_id,
            product_id,
            &[attribute_id],
            &HashMap::new(),
        )
        .await
        .expect_err("a required Variant value cannot be satisfied by another SKU");
        assert!(error.to_string().contains("SKU-2"));
        assert!(error.to_string().contains("material"));
    }

    #[tokio::test]
    async fn required_variant_locales_are_checked_for_every_variant() {
        let db = publish_requirement_database().await;
        let tenant_id = Uuid::new_v4();
        let product_id = Uuid::new_v4();
        let first_variant_id = Uuid::new_v4();
        let second_variant_id = Uuid::new_v4();
        let attribute_id = Uuid::new_v4();
        let first_value_id = Uuid::new_v4();
        let second_value_id = Uuid::new_v4();
        insert_two_variants(
            &db,
            tenant_id,
            product_id,
            first_variant_id,
            second_variant_id,
        )
        .await;
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_attributes (id, tenant_id, code, value_type, is_localized, archived_at, position) VALUES (?, ?, 'care', 'text', 1, NULL, 0)",
            [attribute_id.into(), tenant_id.into()],
        ))
        .await
        .unwrap();
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES (?, ?, ?, ?), (?, ?, ?, ?)",
            [
                first_value_id.into(),
                tenant_id.into(),
                first_variant_id.into(),
                attribute_id.into(),
                second_value_id.into(),
                tenant_id.into(),
                second_variant_id.into(),
                attribute_id.into(),
            ],
        ))
        .await
        .unwrap();
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_variant_attribute_value_translations (value_id, locale, value_text) VALUES (?, 'en', 'care en'), (?, 'fr', 'care fr'), (?, 'en', 'care en')",
            [
                first_value_id.into(),
                first_value_id.into(),
                second_value_id.into(),
            ],
        ))
        .await
        .unwrap();

        let required_locales =
            HashMap::from([(attribute_id, vec!["en".to_owned(), "fr".to_owned()])]);
        let error = validate_variant_publish_requirements_in(
            &db,
            tenant_id,
            product_id,
            &[attribute_id],
            &required_locales,
        )
        .await
        .expect_err("each Variant must contain every required locale");
        assert!(error.to_string().contains("SKU-2"));
        assert!(error.to_string().contains("fr"));
    }
}

#[cfg(test)]
mod localized_clear_tests {
    use super::*;
    use sea_orm::{Database, DatabaseBackend, Statement};

    async fn localized_value_database(
        locales: &[&str],
    ) -> (DatabaseConnection, Uuid, Uuid, Uuid, Uuid) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_attribute_values (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL, attribute_id TEXT NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_attribute_value_translations (tenant_id TEXT NOT NULL, value_id TEXT NOT NULL, locale TEXT NOT NULL, value_text TEXT NOT NULL, PRIMARY KEY (value_id, locale))",
        )
        .await
        .unwrap();

        let tenant_id = Uuid::from_u128(1);
        let product_id = Uuid::from_u128(2);
        let attribute_id = Uuid::from_u128(3);
        let value_id = Uuid::from_u128(4);
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO product_attribute_values (id, tenant_id, product_id, attribute_id) VALUES (?, ?, ?, ?)",
            [
                value_id.into(),
                tenant_id.into(),
                product_id.into(),
                attribute_id.into(),
            ],
        ))
        .await
        .unwrap();
        for locale in locales {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO product_attribute_value_translations (tenant_id, value_id, locale, value_text) VALUES (?, ?, ?, ?)",
                [
                    tenant_id.into(),
                    value_id.into(),
                    (*locale).to_owned().into(),
                    format!("value-{locale}").into(),
                ],
            ))
            .await
            .unwrap();
        }

        (db, tenant_id, product_id, attribute_id, value_id)
    }

    async fn count_rows(db: &DatabaseConnection, sql: &str, values: Vec<sea_orm::Value>) -> i64 {
        db.query_one_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            sql.to_owned(),
            values,
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "total")
        .unwrap()
    }

    #[test]
    fn empty_attribute_locale_batches_are_ignored_before_owner_resolution() {
        let empty = crate::dto::ProductAttributeValueBatch {
            locale: "not-a-locale".to_owned(),
            patches: Vec::new(),
        };
        let non_empty = crate::dto::ProductAttributeValueBatch {
            locale: "en-US".to_owned(),
            patches: vec![ProductAttributeValuePatch {
                attribute_id: Uuid::from_u128(1),
                value: ProductAttributeValuePatchValue::Clear,
            }],
        };

        assert!(non_empty_attribute_value_batches(std::slice::from_ref(&empty)).is_empty());
        let batches = [empty, non_empty];
        let selected = non_empty_attribute_value_batches(&batches);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].locale, "en-US");
    }

    #[test]
    fn attribute_value_patch_batches_are_bounded_before_sql_queries() {
        let too_many_patches = (0..=MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH)
            .map(|index| ProductAttributeValuePatch {
                attribute_id: Uuid::from_u128(index as u128 + 1),
                value: ProductAttributeValuePatchValue::Clear,
            })
            .collect::<Vec<_>>();
        assert!(validate_attribute_value_patch_batch(&too_many_patches).is_err());

        let too_many_options = (0..=MAX_ATTRIBUTE_VALUE_OPTION_IDS_PER_BATCH)
            .map(|index| Uuid::from_u128(index as u128 + 1))
            .collect::<Vec<_>>();
        let multiselect = vec![ProductAttributeValuePatch {
            attribute_id: Uuid::from_u128(1),
            value: ProductAttributeValuePatchValue::Multiselect(too_many_options),
        }];
        assert!(validate_attribute_value_patch_batch(&multiselect).is_err());
    }

    #[test]
    fn detached_attribute_cleanup_rejects_duplicate_and_oversized_ids() {
        let attribute_id = Uuid::from_u128(1);
        assert!(validate_attribute_value_attribute_ids(&[attribute_id, attribute_id]).is_err());

        let too_many_ids = (0..=MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH)
            .map(|index| Uuid::from_u128(index as u128 + 1))
            .collect::<Vec<_>>();
        assert!(validate_attribute_value_attribute_ids(&too_many_ids).is_err());
    }

    fn localized_definition(attribute_id: Uuid) -> ProductAttributeWriteDefinitionRow {
        ProductAttributeWriteDefinitionRow {
            id: attribute_id,
            value_type: "text".to_owned(),
            scope: "product".to_owned(),
            is_localized: true,
        }
    }

    #[tokio::test]
    async fn clearing_one_locale_preserves_other_localized_values() {
        let (db, tenant_id, product_id, attribute_id, value_id) =
            localized_value_database(&["en-US", "ru-RU"]).await;
        let definition = localized_definition(attribute_id);
        let patch = ProductAttributeValuePatch {
            attribute_id,
            value: ProductAttributeValuePatchValue::Clear,
        };

        write_product_value_patch(&db, tenant_id, product_id, "ru-RU", &definition, &patch)
            .await
            .unwrap();

        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_attribute_value_translations WHERE value_id = ? AND locale = 'en-US'",
                vec![value_id.into()],
            )
            .await,
            1
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_attribute_value_translations WHERE value_id = ? AND locale = 'ru-RU'",
                vec![value_id.into()],
            )
            .await,
            0
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_attribute_values WHERE id = ?",
                vec![value_id.into()],
            )
            .await,
            1
        );
    }

    #[tokio::test]
    async fn clearing_last_locale_removes_empty_localized_value_row() {
        let (db, tenant_id, product_id, attribute_id, value_id) =
            localized_value_database(&["ru-RU"]).await;
        let definition = localized_definition(attribute_id);
        let patch = ProductAttributeValuePatch {
            attribute_id,
            value: ProductAttributeValuePatchValue::Clear,
        };

        write_product_value_patch(&db, tenant_id, product_id, "ru-RU", &definition, &patch)
            .await
            .unwrap();

        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_attribute_value_translations WHERE value_id = ?",
                vec![value_id.into()],
            )
            .await,
            0
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_attribute_values WHERE id = ?",
                vec![value_id.into()],
            )
            .await,
            0
        );
    }
}

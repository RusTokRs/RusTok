use super::super::*;
use crate::services::write_transaction::record_product_operation_result;
use rustok_api::TenantLocale;

#[derive(Debug, FromQueryResult)]
pub(super) struct VariantOwnerRow {
    pub(super) product_id: Uuid,
}

impl ProductCatalogSchemaService {
    /// Loads canonical Product-owned attribute values for one Variant.
    ///
    /// Variant identity and storage remain separate from Product-level EAV rows even when the
    /// attribute definition is shared through `scope = both`. The requested locale is exact and
    /// canonicalized through the platform `TenantLocale` contract.
    pub async fn load_variant_attribute_values(
        &self,
        tenant_id: Uuid,
        variant_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>> {
        self.load_variant_attribute_values_in(&self.db, tenant_id, variant_id, locale)
            .await
    }

    pub(super) async fn load_variant_attribute_values_in<C>(
        &self,
        conn: &C,
        tenant_id: Uuid,
        variant_id: Uuid,
        locale: &str,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>>
    where
        C: ConnectionTrait + crate::ports::AsTaxonomyConnection,
    {
        let locale = canonical_variant_value_locale(locale)?;
        let owner = load_variant_owner(conn, tenant_id, variant_id).await?;
        let existing_value_attribute_ids = AttributeIdRow::find_by_statement(
            Statement::from_sql_and_values(
                conn.get_database_backend(),
                "SELECT attribute_id FROM product_variant_attribute_values WHERE tenant_id = $1 AND variant_id = $2",
                vec![tenant_id.into(), variant_id.into()],
            ),
        )
        .all(conn)
        .await?
        .into_iter()
        .map(|row| row.attribute_id)
        .collect::<Vec<_>>();
        let product = load_product_primary_category(conn, tenant_id, owner.product_id).await?;
        let taxonomy_port = self.taxonomy();
        let detached_attribute_ids = match product.primary_category_id {
            Some(category_id) => Self::load_effective_form_for_category_in(
                conn,
                taxonomy_port.as_ref(),
                tenant_id,
                category_id,
                &existing_value_attribute_ids,
            )
            .await?
            .detached_attribute_ids
            .into_iter()
            .collect::<HashSet<_>>(),
            None => existing_value_attribute_ids
                .into_iter()
                .collect::<HashSet<_>>(),
        };

        let rows = ProductAttributeValueRow::find_by_statement(Statement::from_sql_and_values(
            conn.get_database_backend(),
            r#"
            SELECT
                pvav.id,
                pvav.attribute_id,
                pa.value_type,
                pa.is_localized,
                pvav.value_text,
                pvav.value_integer,
                pvav.value_decimal,
                pvav.value_boolean,
                pvav.value_date,
                pvav.value_datetime,
                pvav.value_json,
                pvav.detached_at IS NOT NULL AS detached,
                pvavt.value_text AS localized_value_text
            FROM product_variant_attribute_values pvav
            JOIN product_attributes pa
              ON pa.id = pvav.attribute_id AND pa.tenant_id = pvav.tenant_id
            LEFT JOIN product_variant_attribute_value_translations pvavt
              ON pvavt.value_id = pvav.id AND pvavt.locale = $3
            WHERE pvav.tenant_id = $1 AND pvav.variant_id = $2
            ORDER BY pa.position, pa.code
            "#,
            vec![tenant_id.into(), variant_id.into(), locale.clone().into()],
        ))
        .all(conn)
        .await?;

        let option_rows =
            ProductAttributeValueOptionRow::find_by_statement(Statement::from_sql_and_values(
                conn.get_database_backend(),
                r#"
                SELECT pvavo.value_id, pvavo.option_id
                FROM product_variant_attribute_value_options pvavo
                JOIN product_variant_attribute_values pvav ON pvav.id = pvavo.value_id
                WHERE pvav.tenant_id = $1 AND pvav.variant_id = $2
                ORDER BY pvavo.option_id
                "#,
                vec![tenant_id.into(), variant_id.into()],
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

    /// Applies exact-locale Variant EAV batches inside an existing Product transaction.
    ///
    /// The caller owns the surrounding Variant create/update event and revision. This helper
    /// acquires Product -> Variant locks, validates the effective schema and writes all locale
    /// batches without opening a nested transaction or publishing a second aggregate event.
    pub(crate) async fn apply_variant_attribute_value_batches_in_tx(
        txn: &DatabaseTransaction,
        taxonomy_port: &crate::ports::NativeProductTaxonomyPort,
        tenant_id: Uuid,
        variant_id: Uuid,
        batches: &[crate::dto::ProductAttributeValueBatch],
    ) -> CommerceResult<bool> {
        super::validate_attribute_value_batches(batches)?;
        let non_empty_batches = super::non_empty_attribute_value_batches(batches);
        if non_empty_batches.is_empty() {
            return Ok(false);
        }

        validate_uuid("variant_id", variant_id)?;
        let owner = load_variant_owner_for_update(txn, tenant_id, variant_id).await?;
        let product =
            super::lock_product_for_update_in_tx(txn, tenant_id, owner.product_id).await?;
        let Some(primary_category_id) = product.primary_category_id else {
            return Err(CommerceError::Validation(
                "variant product must have a primary structural category before attribute values can be saved"
                    .into(),
            ));
        };
        let form = Self::load_effective_form_for_category_in(
            txn,
            taxonomy_port,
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

        let mut locales = Vec::with_capacity(non_empty_batches.len());
        let mut seen_locales = HashSet::new();
        let mut seen_nonlocalized = HashSet::new();
        let mut patch_attribute_ids = Vec::new();
        for batch in non_empty_batches.iter().copied() {
            let locale = canonical_variant_value_locale(&batch.locale)?;
            if !seen_locales.insert(locale.clone()) {
                return Err(CommerceError::Validation(
                    "variant attribute value locale occurs more than once in one catalog command"
                        .into(),
                ));
            }
            locales.push(locale);
            patch_attribute_ids.extend(batch.patches.iter().map(|patch| patch.attribute_id));
        }

        let definitions =
            load_variant_patch_definitions(txn, tenant_id, &patch_attribute_ids).await?;
        let selected_option_ids = non_empty_batches
            .iter()
            .flat_map(|batch| batch.patches.iter())
            .flat_map(|patch| match &patch.value {
                ProductAttributeValuePatchValue::Select(option_id) => vec![*option_id],
                ProductAttributeValuePatchValue::Multiselect(option_ids) => option_ids.clone(),
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        let options = load_variant_patch_options(txn, tenant_id, &selected_option_ids).await?;
        let no_rules = Value::Object(Default::default());

        for batch in non_empty_batches.iter().copied() {
            super::validate_attribute_value_patch_batch(&batch.patches)?;
            let mut seen_in_batch = HashSet::new();
            for patch in &batch.patches {
                validate_uuid("attribute_id", patch.attribute_id)?;
                if !seen_in_batch.insert(patch.attribute_id) {
                    return Err(CommerceError::Validation(format!(
                        "attribute {} occurs more than once in one patch request",
                        patch.attribute_id
                    )));
                }
                if !effective_attribute_ids.contains(&patch.attribute_id) {
                    return Err(CommerceError::Validation(format!(
                        "attribute {} is outside the variant effective schema",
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
                validate_variant_value_patch(definition, patch, &options, validation)?;
            }
        }

        reject_configured_variant_axis_attribute_changes(
            txn,
            tenant_id,
            owner.product_id,
            patch_attribute_ids.as_slice(),
        )
        .await?;

        for (batch, locale) in non_empty_batches.into_iter().zip(locales.iter()) {
            for patch in &batch.patches {
                let definition = definitions.get(&patch.attribute_id).ok_or_else(|| {
                    CommerceError::Validation(
                        "validated Variant attribute definition must exist".into(),
                    )
                })?;
                write_variant_value_patch(
                    txn,
                    tenant_id,
                    variant_id,
                    locale.as_str(),
                    definition,
                    patch,
                )
                .await?;
            }
        }

        Ok(true)
    }

    /// Saves one exact locale of Variant-scoped EAV values through the canonical Product owner.
    ///
    /// Only effective attributes with `scope = variant|both` are admitted. All writes, the
    /// aggregate `VariantUpdated` event, and an optional mounted owner-operation receipt commit in
    /// the same Product transaction.
    pub async fn save_variant_attribute_values(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        locale: &str,
        patches: Vec<ProductAttributeValuePatch>,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>> {
        let locale = canonical_variant_value_locale(locale)?;
        validate_uuid("variant_id", variant_id)?;
        super::validate_attribute_value_patch_batch(&patches)?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        let owner = load_variant_owner_for_update(&txn, tenant_id, variant_id).await?;
        let product =
            super::lock_product_for_update_in_tx(&txn, tenant_id, owner.product_id).await?;
        if patches.is_empty() {
            let result = self
                .load_variant_attribute_values_in(&txn, tenant_id, variant_id, &locale)
                .await?;
            record_product_operation_result(&result);
            txn.commit().await?;
            return Ok(result);
        }
        let Some(primary_category_id) = product.primary_category_id else {
            return Err(CommerceError::Validation(
                "variant product must have a primary structural category before attribute values can be saved"
                    .into(),
            ));
        };
        let taxonomy_port = self.taxonomy();
        let form = Self::load_effective_form_for_category_in(
            &txn,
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
        let definitions =
            load_variant_patch_definitions(&txn, tenant_id, &patch_attribute_ids).await?;
        let selected_option_ids = patches
            .iter()
            .flat_map(|patch| match &patch.value {
                ProductAttributeValuePatchValue::Select(option_id) => vec![*option_id],
                ProductAttributeValuePatchValue::Multiselect(option_ids) => option_ids.clone(),
                _ => Vec::new(),
            })
            .collect::<Vec<_>>();
        let options = load_variant_patch_options(&txn, tenant_id, &selected_option_ids).await?;

        let no_rules = Value::Object(Default::default());
        let mut seen = HashSet::new();
        for patch in &patches {
            validate_uuid("attribute_id", patch.attribute_id)?;
            if !seen.insert(patch.attribute_id) {
                return Err(CommerceError::Validation(format!(
                    "attribute {} occurs more than once in one patch request",
                    patch.attribute_id
                )));
            }
            if !effective_attribute_ids.contains(&patch.attribute_id) {
                return Err(CommerceError::Validation(format!(
                    "attribute {} is outside the variant effective schema",
                    patch.attribute_id
                )));
            }
            let definition = definitions.get(&patch.attribute_id).ok_or_else(|| {
                CommerceError::Validation(format!(
                    "attribute {} is not available",
                    patch.attribute_id
                ))
            })?;
            let validation = validation_by_attribute
                .get(&patch.attribute_id)
                .unwrap_or(&no_rules);
            validate_variant_value_patch(definition, patch, &options, validation)?;
        }

        reject_configured_variant_axis_attribute_changes(
            &txn,
            tenant_id,
            owner.product_id,
            patch_attribute_ids.as_slice(),
        )
        .await?;
        for patch in &patches {
            let definition = definitions.get(&patch.attribute_id).ok_or_else(|| {
                CommerceError::Validation(
                    "validated Variant attribute definition must exist".into(),
                )
            })?;
            write_variant_value_patch(
                &txn,
                tenant_id,
                variant_id,
                locale.as_str(),
                definition,
                patch,
            )
            .await?;
        }
        if !patches.is_empty() && product.status == crate::entities::product::ProductStatus::Active
        {
            // Variant EAV writes must preserve the same publish invariants as Product EAV writes.
            // Validate the whole Product while its owner row remains locked, so clearing a required
            // value on any SKU cannot leave an Active Product in an invalid state.
            Self::validate_product_publish_requirements_in(
                &txn,
                taxonomy_port.as_ref(),
                tenant_id,
                owner.product_id,
            )
            .await?;
        }
        if !patches.is_empty() {
            touch_variant_owner(&txn, tenant_id, variant_id).await?;
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::VariantUpdated {
                    variant_id,
                    product_id: owner.product_id,
                },
            )
            .await?;
        }
        let result = self
            .load_variant_attribute_values_in(&txn, tenant_id, variant_id, locale.as_str())
            .await?;
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }

    /// Deletes only currently detached Variant EAV rows through the Product owner boundary.
    pub async fn clear_detached_variant_attribute_values(
        &self,
        tenant_id: Uuid,
        actor_id: Uuid,
        variant_id: Uuid,
        locale: &str,
        attribute_ids: Vec<Uuid>,
    ) -> CommerceResult<Vec<ProductAttributeValueRecord>> {
        let locale = canonical_variant_value_locale(locale)?;
        validate_uuid("variant_id", variant_id)?;
        super::validate_attribute_value_attribute_ids(&attribute_ids)?;
        let txn = ProductWriteTransaction::begin(&self.db, self.event_bus.clone()).await?;
        let owner = load_variant_owner_for_update(&txn, tenant_id, variant_id).await?;
        let current = self
            .load_variant_attribute_values_in(&txn, tenant_id, variant_id, locale.as_str())
            .await?;
        let detached_attribute_ids = current
            .iter()
            .filter(|record| record.detached)
            .map(|record| record.attribute_id)
            .collect::<HashSet<_>>();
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
                        "attribute {} is not detached for this variant",
                        attribute_id
                    )));
                }
            }
            attribute_ids
        };
        if target_attribute_ids.len() > super::MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH {
            return Err(CommerceError::Validation(format!(
                "detached Variant attribute cleanup exceeds the maximum of {} attribute IDs",
                super::MAX_ATTRIBUTE_VALUE_PATCHES_PER_BATCH
            )));
        }

        if !target_attribute_ids.is_empty() {
            reject_configured_variant_axis_attribute_changes(
                &txn,
                tenant_id,
                owner.product_id,
                target_attribute_ids.as_slice(),
            )
            .await?;
            let (placeholders, mut values) = uuid_filter_values(tenant_id, &target_attribute_ids);
            let variant_placeholder = format!("${}", values.len() + 1);
            values.push(variant_id.into());
            txn.execute_raw(Statement::from_sql_and_values(
                txn.get_database_backend(),
                format!(
                    r#"
                    DELETE FROM product_variant_attribute_values
                    WHERE tenant_id = $1
                      AND attribute_id IN ({placeholders})
                      AND variant_id = {variant_placeholder}
                    "#
                ),
                values,
            ))
            .await?;
            touch_variant_owner(&txn, tenant_id, variant_id).await?;
            txn.publish_in_tx(
                tenant_id,
                Some(actor_id),
                DomainEvent::VariantUpdated {
                    variant_id,
                    product_id: owner.product_id,
                },
            )
            .await?;
        }
        let result = self
            .load_variant_attribute_values_in(&txn, tenant_id, variant_id, locale.as_str())
            .await?;
        record_product_operation_result(&result);
        txn.commit().await?;
        Ok(result)
    }
}

async fn reject_configured_variant_axis_attribute_changes<C>(
    conn: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    attribute_ids: &[Uuid],
) -> CommerceResult<()>
where
    C: ConnectionTrait,
{
    if attribute_ids.is_empty() {
        return Ok(());
    }

    let (placeholders, mut values) = uuid_filter_values(tenant_id, attribute_ids);
    values.push(product_id.into());
    let product_placeholder = format!("${}", values.len());
    let configured_axis = AttributeIdRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        format!(
            "SELECT attribute_id FROM product_variant_axes WHERE tenant_id = $1 AND attribute_id IN ({placeholders}) AND product_id = {product_placeholder} LIMIT 1"
        ),
        values,
    ))
    .one(conn)
    .await?;
    if let Some(axis) = configured_axis {
        return Err(CommerceError::Validation(format!(
            "attribute {} is a configured variant axis and must be changed through the variant axis command",
            axis.attribute_id
        )));
    }
    Ok(())
}

async fn load_variant_owner<C>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> CommerceResult<VariantOwnerRow>
where
    C: ConnectionTrait,
{
    VariantOwnerRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        "SELECT product_id FROM product_variants WHERE tenant_id = $1 AND id = $2",
        vec![tenant_id.into(), variant_id.into()],
    ))
    .one(conn)
    .await?
    .ok_or(CommerceError::VariantNotFound(variant_id))
}

// Product is always locked before Variant, matching catalog update/delete/axis commands.
// The first read discovers the lock key only; no category/schema decision uses it.
pub(super) async fn load_variant_owner_for_update(
    conn: &DatabaseTransaction,
    tenant_id: Uuid,
    variant_id: Uuid,
) -> CommerceResult<VariantOwnerRow> {
    let observed = load_variant_owner(conn, tenant_id, variant_id).await?;
    super::lock_product_for_update_in_tx(conn, tenant_id, observed.product_id).await?;
    let sql = match conn.get_database_backend() {
        DatabaseBackend::Postgres | DatabaseBackend::MySql => {
            "SELECT product_id FROM product_variants WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
        }
        _ => "SELECT product_id FROM product_variants WHERE tenant_id = $1 AND id = $2",
    };
    let locked = VariantOwnerRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        sql,
        vec![tenant_id.into(), variant_id.into()],
    ))
    .one(conn)
    .await?
    .ok_or(CommerceError::VariantNotFound(variant_id))?;
    if locked.product_id != observed.product_id {
        return Err(CommerceError::Validation(
            "variant owner changed while acquiring attribute write locks".into(),
        ));
    }
    Ok(locked)
}

async fn touch_variant_owner<C>(conn: &C, tenant_id: Uuid, variant_id: Uuid) -> CommerceResult<()>
where
    C: ConnectionTrait,
{
    let result = conn
        .execute_raw(Statement::from_sql_and_values(
            conn.get_database_backend(),
            "UPDATE product_variants SET updated_at = CURRENT_TIMESTAMP WHERE tenant_id = $1 AND id = $2",
            vec![tenant_id.into(), variant_id.into()],
        ))
        .await?;
    if result.rows_affected() != 1 {
        return Err(CommerceError::VariantNotFound(variant_id));
    }
    Ok(())
}

async fn load_variant_patch_definitions<C>(
    conn: &C,
    tenant_id: Uuid,
    attribute_ids: &[Uuid],
) -> CommerceResult<HashMap<Uuid, ProductAttributeWriteDefinitionRow>>
where
    C: ConnectionTrait,
{
    if attribute_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (placeholders, values) = uuid_filter_values(tenant_id, attribute_ids);
    Ok(ProductAttributeWriteDefinitionRow::find_by_statement(
        Statement::from_sql_and_values(
            conn.get_database_backend(),
            format!(
                "SELECT id, value_type, scope, is_localized, validation FROM product_attributes WHERE tenant_id = $1 AND archived_at IS NULL AND id IN ({placeholders})"
            ),
            values,
        ),
    )
    .all(conn)
    .await?
    .into_iter()
    .map(|row| (row.id, row))
    .collect())
}

async fn load_variant_patch_options<C>(
    conn: &C,
    tenant_id: Uuid,
    option_ids: &[Uuid],
) -> CommerceResult<HashMap<Uuid, Uuid>>
where
    C: ConnectionTrait,
{
    if option_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (placeholders, values) = uuid_filter_values(tenant_id, option_ids);
    Ok(ProductAttributeOptionWriteRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        format!(
            "SELECT id, attribute_id FROM product_attribute_options WHERE tenant_id = $1 AND archived_at IS NULL AND id IN ({placeholders})"
        ),
        values,
    ))
    .all(conn)
    .await?
    .into_iter()
    .map(|row| (row.id, row.attribute_id))
    .collect())
}

fn validate_variant_value_patch(
    definition: &ProductAttributeWriteDefinitionRow,
    patch: &ProductAttributeValuePatch,
    options: &HashMap<Uuid, Uuid>,
    validation: &Value,
) -> CommerceResult<()> {
    if !matches!(definition.scope.as_str(), "variant" | "both") {
        return Err(CommerceError::Validation(format!(
            "attribute {} is product-only",
            patch.attribute_id
        )));
    }
    let value_type = AttributeValueType::from_storage(&definition.value_type)
        .map_err(map_schema_resolution_error)?;
    let type_matches = matches!(&patch.value, ProductAttributeValuePatchValue::Clear)
        || matches!(
            (&value_type, &patch.value),
            (
                AttributeValueType::Text
                    | AttributeValueType::Textarea
                    | AttributeValueType::Richtext,
                ProductAttributeValuePatchValue::Text(_)
            ) | (
                AttributeValueType::Integer,
                ProductAttributeValuePatchValue::Integer(_)
            ) | (
                AttributeValueType::Decimal,
                ProductAttributeValuePatchValue::Decimal(_)
            ) | (
                AttributeValueType::Boolean,
                ProductAttributeValuePatchValue::Boolean(_)
            ) | (
                AttributeValueType::Date,
                ProductAttributeValuePatchValue::Date(_)
            ) | (
                AttributeValueType::Datetime,
                ProductAttributeValuePatchValue::Datetime(_)
            ) | (
                AttributeValueType::Select,
                ProductAttributeValuePatchValue::Select(_)
            ) | (
                AttributeValueType::Multiselect,
                ProductAttributeValuePatchValue::Multiselect(_)
            ) | (
                AttributeValueType::Json,
                ProductAttributeValuePatchValue::Json(_)
            )
        );
    if !type_matches {
        return Err(CommerceError::Validation(format!(
            "attribute {} expects {} value",
            patch.attribute_id,
            value_type.as_str()
        )));
    }
    if let ProductAttributeValuePatchValue::Json(value) = &patch.value {
        validate_bounded_json("attribute JSON value", value)?;
    }

    let selected_options: &[Uuid] = match &patch.value {
        ProductAttributeValuePatchValue::Select(option_id) => std::slice::from_ref(option_id),
        ProductAttributeValuePatchValue::Multiselect(option_ids) => option_ids,
        _ => &[],
    };
    let mut seen = HashSet::new();
    for option_id in selected_options {
        if !seen.insert(*option_id) {
            return Err(CommerceError::Validation(format!(
                "option {} occurs more than once",
                option_id
            )));
        }
        if options.get(option_id) != Some(&patch.attribute_id) {
            return Err(CommerceError::Validation(format!(
                "option {} does not belong to attribute {} or is archived",
                option_id, patch.attribute_id
            )));
        }
    }

    attribute_validation::validate_attribute_value_rules(
        patch.attribute_id,
        &attribute_validation::parse_product_attribute_validation(validation)?,
        value_type,
        &patch.value,
    )?;
    Ok(())
}

async fn write_variant_value_patch<C>(
    conn: &C,
    tenant_id: Uuid,
    variant_id: Uuid,
    locale: &str,
    definition: &ProductAttributeWriteDefinitionRow,
    patch: &ProductAttributeValuePatch,
) -> CommerceResult<()>
where
    C: ConnectionTrait,
{
    if matches!(&patch.value, ProductAttributeValuePatchValue::Clear) && definition.is_localized {
        let Some(value) = IdRow::find_by_statement(Statement::from_sql_and_values(
            conn.get_database_backend(),
            "SELECT id FROM product_variant_attribute_values WHERE tenant_id = $1 AND variant_id = $2 AND attribute_id = $3",
            vec![tenant_id.into(), variant_id.into(), patch.attribute_id.into()],
        ))
        .one(conn)
        .await?
        else {
            return Ok(());
        };

        // Variant translations have no tenant column; the tenant-owned value row
        // is resolved first, then only the requested locale is removed.
        conn.execute_raw(Statement::from_sql_and_values(
            conn.get_database_backend(),
            "DELETE FROM product_variant_attribute_value_translations WHERE value_id = $1 AND locale = $2",
            vec![value.id.into(), locale.into()],
        ))
        .await?;
        conn.execute_raw(Statement::from_sql_and_values(
            conn.get_database_backend(),
            "DELETE FROM product_variant_attribute_values WHERE tenant_id = $1 AND variant_id = $2 AND attribute_id = $3 AND id = $4 AND NOT EXISTS (SELECT 1 FROM product_variant_attribute_value_translations WHERE value_id = $4)",
            vec![tenant_id.into(), variant_id.into(), patch.attribute_id.into(), value.id.into()],
        ))
        .await?;
        return Ok(());
    }

    if matches!(&patch.value, ProductAttributeValuePatchValue::Clear)
        || matches!(
            &patch.value,
            ProductAttributeValuePatchValue::Multiselect(option_ids) if option_ids.is_empty()
        )
    {
        conn.execute_raw(Statement::from_sql_and_values(
            conn.get_database_backend(),
            "DELETE FROM product_variant_attribute_values WHERE tenant_id = $1 AND variant_id = $2 AND attribute_id = $3",
            vec![tenant_id.into(), variant_id.into(), patch.attribute_id.into()],
        ))
        .await?;
        return Ok(());
    }

    let mut value_text = None;
    let mut value_integer = None;
    let mut value_decimal = None;
    let mut value_boolean = None;
    let mut value_date = None;
    let mut value_datetime = None;
    let mut value_json = None;
    let mut option_ids = Vec::new();
    let mut localized_text = None;

    match &patch.value {
        // INVARIANT: Clear returns early above before this match.
        ProductAttributeValuePatchValue::Clear => unreachable!(),
        ProductAttributeValuePatchValue::Text(value) if definition.is_localized => {
            localized_text = Some(value.clone())
        }
        ProductAttributeValuePatchValue::Text(value) => value_text = Some(value.clone()),
        ProductAttributeValuePatchValue::Integer(value) => value_integer = Some(*value),
        ProductAttributeValuePatchValue::Decimal(value) => value_decimal = Some(*value),
        ProductAttributeValuePatchValue::Boolean(value) => value_boolean = Some(*value),
        ProductAttributeValuePatchValue::Date(value) => value_date = Some(*value),
        ProductAttributeValuePatchValue::Datetime(value) => value_datetime = Some(*value),
        ProductAttributeValuePatchValue::Select(option_id) => option_ids.push(*option_id),
        ProductAttributeValuePatchValue::Multiselect(values) => option_ids.extend(values),
        ProductAttributeValuePatchValue::Json(value) => value_json = Some(value.clone()),
    }

    let value_id = IdRow::find_by_statement(Statement::from_sql_and_values(
        conn.get_database_backend(),
        r#"
        INSERT INTO product_variant_attribute_values (
            id, tenant_id, variant_id, attribute_id, value_text, value_integer,
            value_decimal, value_boolean, value_date, value_datetime, value_json,
            detached_at
        ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NULL)
        ON CONFLICT (tenant_id, variant_id, attribute_id) DO UPDATE SET
            value_text = EXCLUDED.value_text,
            value_integer = EXCLUDED.value_integer,
            value_decimal = EXCLUDED.value_decimal,
            value_boolean = EXCLUDED.value_boolean,
            value_date = EXCLUDED.value_date,
            value_datetime = EXCLUDED.value_datetime,
            value_json = EXCLUDED.value_json,
            detached_at = NULL,
            updated_at = CURRENT_TIMESTAMP
        RETURNING id
        "#,
        vec![
            generate_id().into(),
            tenant_id.into(),
            variant_id.into(),
            patch.attribute_id.into(),
            value_text.into(),
            value_integer.into(),
            value_decimal.into(),
            value_boolean.into(),
            value_date.into(),
            value_datetime.into(),
            value_json.into(),
        ],
    ))
    .one(conn)
    .await?
    .ok_or_else(|| {
        CommerceError::Database(sea_orm::DbErr::Custom(
            "INSERT RETURNING id must return a row".to_string(),
        ))
    })?
    .id;

    conn.execute_raw(Statement::from_sql_and_values(
        conn.get_database_backend(),
        "DELETE FROM product_variant_attribute_value_options WHERE value_id = $1",
        vec![value_id.into()],
    ))
    .await?;
    for option_id in option_ids {
        conn.execute_raw(Statement::from_sql_and_values(
            conn.get_database_backend(),
            "INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES ($1, $2, $3)",
            vec![tenant_id.into(), value_id.into(), option_id.into()],
        ))
        .await?;
    }

    if let Some(value) = localized_text {
        conn.execute_raw(Statement::from_sql_and_values(
            conn.get_database_backend(),
            r#"
            INSERT INTO product_variant_attribute_value_translations (id, value_id, locale, value_text)
            VALUES ($1, $2, $3, $4)
            ON CONFLICT (value_id, locale) DO UPDATE SET value_text = EXCLUDED.value_text
            "#,
            vec![
                generate_id().into(),
                value_id.into(),
                locale.into(),
                value.into(),
            ],
        ))
        .await?;
    }
    Ok(())
}

fn canonical_variant_value_locale(locale: &str) -> CommerceResult<String> {
    TenantLocale::new(locale)
        .map(TenantLocale::into_inner)
        .map_err(|error| CommerceError::Validation(error.to_string()))
}

#[cfg(test)]
mod localized_clear_tests {
    use super::*;
    use sea_orm::{Database, DatabaseBackend, Statement};

    async fn localized_variant_value_database(
        locales: &[&str],
    ) -> (DatabaseConnection, Uuid, Uuid, Uuid, Uuid) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_variant_attribute_values (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, variant_id TEXT NOT NULL, attribute_id TEXT NOT NULL)",
        )
        .await
        .unwrap();
        db.execute_unprepared(
            "CREATE TABLE product_variant_attribute_value_translations (id TEXT PRIMARY KEY, value_id TEXT NOT NULL, locale TEXT NOT NULL, value_text TEXT NOT NULL, UNIQUE (value_id, locale))",
        )
        .await
        .unwrap();

        let tenant_id = Uuid::from_u128(11);
        let variant_id = Uuid::from_u128(12);
        let attribute_id = Uuid::from_u128(13);
        let value_id = Uuid::from_u128(14);
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES (?, ?, ?, ?)",
            [
                value_id.into(),
                tenant_id.into(),
                variant_id.into(),
                attribute_id.into(),
            ],
        ))
        .await
        .unwrap();
        for (index, locale) in locales.iter().enumerate() {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO product_variant_attribute_value_translations (id, value_id, locale, value_text) VALUES (?, ?, ?, ?)",
                [
                    Uuid::from_u128(20 + index as u128).into(),
                    value_id.into(),
                    (*locale).to_owned().into(),
                    format!("value-{locale}").into(),
                ],
            ))
            .await
            .unwrap();
        }

        (db, tenant_id, variant_id, attribute_id, value_id)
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

    fn localized_definition(attribute_id: Uuid) -> ProductAttributeWriteDefinitionRow {
        ProductAttributeWriteDefinitionRow {
            id: attribute_id,
            value_type: "text".to_owned(),
            scope: "variant".to_owned(),
            is_localized: true,
        }
    }

    #[tokio::test]
    async fn clearing_one_variant_locale_preserves_other_localized_values() {
        let (db, tenant_id, variant_id, attribute_id, value_id) =
            localized_variant_value_database(&["en-US", "ru-RU"]).await;
        let definition = localized_definition(attribute_id);
        let patch = ProductAttributeValuePatch {
            attribute_id,
            value: ProductAttributeValuePatchValue::Clear,
        };

        write_variant_value_patch(&db, tenant_id, variant_id, "ru-RU", &definition, &patch)
            .await
            .unwrap();

        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_variant_attribute_value_translations WHERE value_id = ? AND locale = 'en-US'",
                vec![value_id.into()],
            )
            .await,
            1
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_variant_attribute_value_translations WHERE value_id = ? AND locale = 'ru-RU'",
                vec![value_id.into()],
            )
            .await,
            0
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_variant_attribute_values WHERE id = ?",
                vec![value_id.into()],
            )
            .await,
            1
        );
    }

    #[tokio::test]
    async fn clearing_last_variant_locale_removes_empty_value_row() {
        let (db, tenant_id, variant_id, attribute_id, value_id) =
            localized_variant_value_database(&["ru-RU"]).await;
        let definition = localized_definition(attribute_id);
        let patch = ProductAttributeValuePatch {
            attribute_id,
            value: ProductAttributeValuePatchValue::Clear,
        };

        write_variant_value_patch(&db, tenant_id, variant_id, "ru-RU", &definition, &patch)
            .await
            .unwrap();

        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_variant_attribute_value_translations WHERE value_id = ?",
                vec![value_id.into()],
            )
            .await,
            0
        );
        assert_eq!(
            count_rows(
                &db,
                "SELECT COUNT(*) AS total FROM product_variant_attribute_values WHERE id = ?",
                vec![value_id.into()],
            )
            .await,
            0
        );
    }
}

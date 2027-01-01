use super::*;
use crate::ProductFulfillmentRequirement;
use rustok_api::{PortContext, PortError, PortErrorKind};
use rustok_core::{error::Error as CoreError, field_schema::CustomFieldsSchema};
use sea_orm::{DbBackend, FromQueryResult};
use std::collections::BTreeMap;

struct SearchDocumentRelatedFacts {
    root_attributes: Vec<crate::ProductSearchRootAttributeFacts>,
    direct_category_ids: Vec<Uuid>,
    category_ids: Vec<Uuid>,
    prices: Vec<CatalogBasePriceSnapshot>,
    quantities: HashMap<Uuid, i32>,
}

struct ProductProjectionRead<'a> {
    locale: &'a str,
    fallback_locale: Option<&'a str>,
    variant_limit: Option<u64>,
    schema: ProductProjectionSchema<'a>,
}

enum ProductProjectionSchema<'a> {
    Connection,
    CatalogRead(&'a PortContext),
    Pinned(&'a CustomFieldsSchema),
}

async fn catalog_flex_schema(
    port: &dyn flex_ports::FlexAttachedSchemaReadPort,
    context: &PortContext,
    tenant_id: Uuid,
) -> CommerceResult<CustomFieldsSchema> {
    let donor = rustok_product_ports::PRODUCT_ENTITY_TYPE;
    context
        .require_read_semantics()
        .map_err(flex_schema_error)?;
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let snapshot =
        tokio::time::timeout(deadline, port.read_attached_schema(context.clone(), donor))
            .await
            .map_err(|_| {
                flex_schema_error(PortError::timeout(
                    "flex.attached_schema_timeout",
                    "Flex schema read timed out",
                ))
            })?
            .map_err(flex_schema_error)?;
    snapshot
        .verify_scope(tenant_id, donor)
        .map_err(flex_schema_error)?;
    let definitions = snapshot
        .definitions
        .iter()
        .map(rustok_core::field_schema::field_definition_from_source)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| CoreError::Internal("Flex attached schema is invalid".into()))?;
    Ok(product_custom_fields_schema(definitions))
}

fn flex_schema_error(error: PortError) -> CommerceError {
    match error.kind {
        PortErrorKind::Forbidden => {
            CoreError::Forbidden("Flex attached schema access denied".into())
        }
        PortErrorKind::InvariantViolation => {
            CoreError::Internal("Flex attached schema is invalid".into())
        }
        _ => CoreError::External("Flex attached schema is unavailable".into()),
    }
    .into()
}

/// Pricing returns only unscoped base rows for the tenant-filtered requested SKU set.
/// A malformed response is a provider invariant failure, never a client validation refusal.
fn validate_catalog_price_snapshot_scope(
    variant_ids: &[Uuid],
    prices: &[CatalogBasePriceSnapshot],
) -> CommerceResult<()> {
    let requested: HashSet<_> = variant_ids.iter().copied().collect();
    let mut ids = HashSet::new();
    let mut currencies = HashSet::new();
    for price in prices {
        if !requested.contains(&price.variant_id)
            || price.id.is_nil()
            || !ids.insert(price.id)
            || !currencies.insert((price.variant_id, price.currency_code.to_ascii_uppercase()))
        {
            return Err(CoreError::Internal(
                "Pricing returned an invalid catalog base price snapshot".into(),
            )
            .into());
        }
    }
    Ok(())
}

/// Assemble only exact requested identities, keeping base prices separate by
/// currency and retaining signed/absent Inventory evidence. Provider violations
/// abort the document rather than publishing partially admitted facts.
fn assemble_search_variant_commerce(
    variants: &[crate::ProductSearchVariantAxisFacts],
    prices: Vec<CatalogBasePriceSnapshot>,
    mut quantities: HashMap<Uuid, i32>,
) -> CommerceResult<Vec<crate::ProductSearchVariantCommerceFacts>> {
    use crate::{ProductSearchBasePriceFacts, ProductSearchVariantCommerceFacts};

    let variant_ids = variants
        .iter()
        .map(|variant| variant.variant_id)
        .collect::<Vec<_>>();
    if variant_ids.iter().any(Uuid::is_nil)
        || variant_ids.iter().copied().collect::<HashSet<_>>().len() != variant_ids.len()
    {
        return Err(CoreError::Internal("Invalid Search commerce SKU scope".into()).into());
    }
    validate_catalog_price_snapshot_scope(&variant_ids, &prices)?;
    validate_inventory_snapshot_scope(&variant_ids, &quantities)?;

    let mut by_variant: HashMap<Uuid, Vec<ProductSearchBasePriceFacts>> = HashMap::new();
    for price in prices {
        let currency = &price.currency_code;
        if currency.len() != 3
            || !currency.bytes().all(|byte| byte.is_ascii_uppercase())
            || price.amount < rust_decimal::Decimal::ZERO
            || price
                .compare_at_amount
                .is_some_and(|amount| amount < price.amount)
            || [Some(price.amount), price.compare_at_amount]
                .into_iter()
                .flatten()
                .any(|amount| rustok_core::money::to_minor_units_exact(amount, currency).is_err())
        {
            return Err(CoreError::Internal(
                "Invalid Pricing base money in Search snapshot".into(),
            )
            .into());
        }
        let entries = by_variant.entry(price.variant_id).or_default();
        if entries.len() >= crate::dto::MAX_VARIANT_PRICE_ROWS {
            return Err(CoreError::Internal(
                "Search SKU base price projection exceeds its bound".into(),
            )
            .into());
        }
        entries.push(ProductSearchBasePriceFacts {
            currency_code: price.currency_code,
            amount: price.amount,
            compare_at_amount: price.compare_at_amount,
        });
    }
    Ok(variants
        .iter()
        .map(|variant| {
            let variant_id = variant.variant_id;
            let quantity = quantities.remove(&variant_id);
            let has_channel_stock = quantity.is_some_and(|quantity| quantity > 0);
            let mut channel_base_prices = by_variant.remove(&variant_id).unwrap_or_default();
            channel_base_prices.sort_by(|left, right| left.currency_code.cmp(&right.currency_code));
            ProductSearchVariantCommerceFacts {
                variant_id,
                channel_base_prices,
                channel_stock_proven: quantity.is_some(),
                has_channel_stock,
                allows_backorder: variant.allows_backorder,
                available_to_order: has_channel_stock || variant.allows_backorder,
            }
        })
        .collect())
}

#[derive(FromQueryResult)]
struct AxisRow {
    id: Uuid,
    product_id: Uuid,
    attribute_id: Uuid,
    position: i32,
    code: String,
    name: Option<String>,
}

#[derive(FromQueryResult)]
struct AxisValueRow {
    axis_id: Uuid,
    option_id: Uuid,
    position: i32,
    code: String,
    label: Option<String>,
}

#[derive(FromQueryResult)]
struct VariantAxisValueRow {
    variant_id: Uuid,
    attribute_id: Uuid,
    option_id: Uuid,
    attribute_code: String,
    label: Option<String>,
}

pub async fn load_product_variant_axes<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    locale: &str,
    fallback_locale: Option<&str>,
    bounded: bool,
) -> CommerceResult<Vec<VariantAxisConfigResponse>> {
    let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
    let axis_limit = if bounded {
        format!(" LIMIT {}", MAX_VARIANT_AXES + 1)
    } else {
        String::new()
    };
    let value_limit = if bounded {
        format!(" LIMIT {}", MAX_VARIANT_AXES * MAX_VARIANT_AXIS_VALUES + 1)
    } else {
        String::new()
    };
    let axes = AxisRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        format!(r#"
        SELECT ax.id, ax.product_id, ax.attribute_id, ax.position, a.code, COALESCE(pat.label, fallback_pat.label) AS name
        FROM product_variant_axes ax
        JOIN product_attributes a ON a.id = ax.attribute_id AND a.tenant_id = ax.tenant_id
        LEFT JOIN product_attribute_translations pat ON pat.attribute_id = a.id AND pat.locale = $3
        LEFT JOIN product_attribute_translations fallback_pat ON fallback_pat.attribute_id = a.id AND fallback_pat.locale = $4
        WHERE ax.tenant_id = $1 AND ax.product_id = $2
        ORDER BY ax.position ASC, ax.id ASC{axis_limit}
        "#),
        vec![tenant_id.into(), product_id.into(), locale.into(), fallback_locale.into()],
    ))
    .all(db)
    .await?;

    if bounded && axes.len() > MAX_VARIANT_AXES {
        return Err(CommerceError::Validation(
            "storefront axis selection exceeds its read bound".into(),
        ));
    }
    if axes.is_empty() {
        return Ok(Vec::new());
    }

    let values = AxisValueRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        format!(r#"
        SELECT av.axis_id, av.option_id, av.position, pao.code, COALESCE(paot.label, fallback_paot.label) AS label
        FROM product_variant_axis_values av
        JOIN product_variant_axes ax ON ax.id = av.axis_id AND ax.tenant_id = av.tenant_id
        JOIN product_attribute_options pao ON pao.id = av.option_id AND pao.tenant_id = av.tenant_id
        LEFT JOIN product_attribute_option_translations paot ON paot.option_id = pao.id AND paot.locale = $3
        LEFT JOIN product_attribute_option_translations fallback_paot ON fallback_paot.option_id = pao.id AND fallback_paot.locale = $4
        WHERE av.tenant_id = $1 AND ax.product_id = $2
        ORDER BY av.position ASC, av.option_id ASC{value_limit}
        "#),
        vec![tenant_id.into(), product_id.into(), locale.into(), fallback_locale.into()],
    ))
    .all(db)
    .await?;

    if bounded && values.len() > MAX_VARIANT_AXES * MAX_VARIANT_AXIS_VALUES {
        return Err(CommerceError::Validation(
            "storefront axis values exceed their read bound".into(),
        ));
    }
    let mut values_by_axis: HashMap<Uuid, Vec<AxisAllowedValueResponse>> = HashMap::new();
    for val in values {
        let label = val.label.unwrap_or(val.code);
        values_by_axis
            .entry(val.axis_id)
            .or_default()
            .push(AxisAllowedValueResponse {
                option_id: val.option_id,
                value: label,
                position: val.position,
            });
    }

    if bounded
        && values_by_axis
            .values()
            .any(|values| values.len() > MAX_VARIANT_AXIS_VALUES)
    {
        return Err(CommerceError::Validation(
            "storefront axis values exceed their per-axis read bound".into(),
        ));
    }
    Ok(axes
        .into_iter()
        .map(|ax| {
            let name = ax.name.unwrap_or_else(|| ax.code.clone());
            let allowed_values = values_by_axis.remove(&ax.id).unwrap_or_default();
            VariantAxisConfigResponse {
                id: ax.id,
                product_id: ax.product_id,
                attribute_id: ax.attribute_id,
                code: ax.code,
                name,
                position: ax.position,
                allowed_values,
            }
        })
        .collect())
}

pub async fn load_variant_axis_values<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    variant_ids: &[Uuid],
    locale: &str,
    fallback_locale: &str,
    bounded: bool,
) -> CommerceResult<HashMap<Uuid, Vec<VariantAxisValueResponse>>> {
    if variant_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let backend = db.get_database_backend();
    let placeholders = variant_ids
        .iter()
        .enumerate()
        .map(|(index, _)| sql_placeholder(backend, index + 4))
        .collect::<Vec<_>>()
        .join(",");
    let assignment_bound = MAX_STOREFRONT_PRODUCT_VARIANTS as usize * MAX_VARIANT_AXES;
    let assignment_limit = if bounded {
        format!(" LIMIT {}", assignment_bound + 1)
    } else {
        String::new()
    };
    let query = if backend == DbBackend::Postgres {
        // Apply the option lookup to one attached value at a time before the
        // dictionary joins. OFFSET 0 keeps this correlated lookup from being
        // flattened into the wide join that timed out on the storefront.
        // Match the canonical Index relation's congruence checks below.
        format!(
            r#"
        WITH chosen AS MATERIALIZED (
            SELECT pv.id AS variant_id, pv.tenant_id, pv.product_id, pvav.attribute_id,
                   axis.id AS axis_id, selected.option_id
            FROM product_variants pv
            JOIN product_variant_attribute_values pvav
              ON pvav.variant_id = pv.id AND pvav.tenant_id = pv.tenant_id AND pvav.detached_at IS NULL
            JOIN product_variant_axes axis
              ON axis.tenant_id = pv.tenant_id AND axis.product_id = pv.product_id
             AND axis.attribute_id = pvav.attribute_id
            JOIN LATERAL (
                SELECT pvao.option_id
                FROM product_variant_attribute_value_options pvao
                WHERE pvao.tenant_id = pvav.tenant_id AND pvao.value_id = pvav.id
                  AND NOT EXISTS (
                      SELECT 1 FROM product_variant_attribute_value_options other
                      WHERE other.tenant_id = pvao.tenant_id AND other.value_id = pvao.value_id
                        AND other.option_id <> pvao.option_id
                  )
                OFFSET 0
            ) selected ON TRUE
            WHERE pv.tenant_id = $1 AND pv.id IN ({placeholders})
        )
        SELECT c.variant_id, c.attribute_id, c.option_id, a.code AS attribute_code,
               COALESCE(paot.label, fallback_paot.label, pao.code) AS label
        FROM chosen c
        JOIN product_variant_axis_values allowed
          ON allowed.tenant_id = c.tenant_id AND allowed.axis_id = c.axis_id AND allowed.option_id = c.option_id
        JOIN product_attributes a
          ON a.id = c.attribute_id AND a.tenant_id = c.tenant_id
         AND a.archived_at IS NULL AND a.value_type = 'select' AND a.scope IN ('variant', 'both')
        JOIN product_attribute_options pao
          ON pao.id = c.option_id AND pao.tenant_id = c.tenant_id
         AND pao.attribute_id = c.attribute_id AND pao.archived_at IS NULL
        LEFT JOIN product_attribute_option_translations paot
          ON paot.option_id = pao.id AND paot.locale = $2
        LEFT JOIN product_attribute_option_translations fallback_paot
          ON fallback_paot.option_id = pao.id AND fallback_paot.locale = $3
        ORDER BY c.variant_id ASC, c.attribute_id ASC, c.option_id ASC{assignment_limit}
        "#
        )
    } else {
        format!(
            r#"
            SELECT pvav.variant_id, pvav.attribute_id, pvao.option_id, a.code as attribute_code,
                   COALESCE(paot.label, fallback_paot.label, pao.code) AS label
            {assignment_from}
            LEFT JOIN product_attribute_option_translations paot ON paot.option_id = pao.id AND paot.locale = {locale_ph}
            LEFT JOIN product_attribute_option_translations fallback_paot ON fallback_paot.option_id = pao.id AND fallback_paot.locale = {fallback_ph}
            WHERE pvav.tenant_id = {tenant_ph} AND pvav.variant_id IN ({placeholders})
            ORDER BY pvav.variant_id ASC, pvav.attribute_id ASC, pvao.option_id ASC{assignment_limit}
            "#,
            assignment_from = crate::index_projection::PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM,
            locale_ph = sql_placeholder(backend, 2),
            fallback_ph = sql_placeholder(backend, 3),
            tenant_ph = sql_placeholder(backend, 1),
        )
    };

    // SQLite binds anonymous `?` markers in textual order and the locale joins appear
    // before the tenant predicate; PostgreSQL binds its numbered placeholders instead.
    let mut values = match backend {
        DbBackend::Sqlite => vec![locale.into(), fallback_locale.into(), tenant_id.into()],
        _ => vec![tenant_id.into(), locale.into(), fallback_locale.into()],
    };
    for id in variant_ids {
        values.push((*id).into());
    }

    let rows = VariantAxisValueRow::find_by_statement(Statement::from_sql_and_values(
        db.get_database_backend(),
        &query,
        values,
    ))
    .all(db)
    .await?;

    if bounded && rows.len() > assignment_bound {
        return Err(CommerceError::Validation(
            "storefront SKU assignments exceed their read bound".into(),
        ));
    }
    let mut result: HashMap<Uuid, Vec<VariantAxisValueResponse>> = HashMap::new();
    for row in rows {
        result
            .entry(row.variant_id)
            .or_default()
            .push(VariantAxisValueResponse {
                attribute_id: row.attribute_id,
                option_id: row.option_id,
                code: Some(row.attribute_code),
                label: row.label,
            });
    }

    Ok(result)
}

#[derive(FromQueryResult)]
struct SearchAxisDefinitionRow {
    product_id: Uuid,
    attribute_id: Uuid,
    definition_present: bool,
    is_filterable: bool,
}

#[derive(FromQueryResult)]
struct SearchAxisVariantRow {
    product_id: Uuid,
    id: Uuid,
    index_revision: i64,
    inventory_policy: String,
}

impl super::CatalogService {
    /// Read exact-locale document inputs in the same repeatable-read transaction
    /// as the SKU facts. Missing exact translation is an absent document, never a
    /// fallback-locale document with a fabricated locale. The host must admit the
    /// requested public locale and channel; this is not serving authorization.
    pub async fn project_search_document_facts_in(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: &str,
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<Option<crate::ProductSearchDocumentFacts>> {
        Ok(self
            .project_search_document_facts_batch_in(
                txn,
                tenant_id,
                &[product_id],
                locale,
                fallback_locale,
                public_channel_slug,
            )
            .await?
            .remove(&product_id))
    }

    /// Bounded bulk read of the same exact-locale Product facts. This is not
    /// a serving grant and does not substitute a stored Search document for live facts.
    pub(crate) async fn project_search_document_facts_batch_in(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        product_ids: &[Uuid],
        locale: &str,
        fallback_locale: &str,
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<BTreeMap<Uuid, crate::ProductSearchDocumentFacts>> {
        use crate::index_channel_visibility::canonical_channel_slug;
        use crate::search_consistency::{
            load_search_category_ids_in, load_search_direct_category_ids_batch,
        };
        use crate::search_projection::{SEARCH_PROJECTION_PROFILE_TARGET, SearchProjectionTimer};
        use rustok_search_embedded::MAX_PRODUCT_AXIS_READ_PRODUCTS;

        if tenant_id.is_nil()
            || product_ids.len() > MAX_PRODUCT_AXIS_READ_PRODUCTS
            || product_ids.iter().any(Uuid::is_nil)
            || product_ids.iter().copied().collect::<HashSet<_>>().len() != product_ids.len()
        {
            return Err(CommerceError::Validation(
                "Invalid Search Product identity scope".into(),
            ));
        }
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(
                CoreError::External("Search document facts require PostgreSQL".into()).into(),
            );
        }
        let locale = rustok_api::normalize_locale_tag(locale)
            .ok_or_else(|| CommerceError::Validation("Invalid Search document locale".into()))?;
        let fallback_locale = rustok_api::normalize_locale_tag(fallback_locale)
            .ok_or_else(|| CommerceError::Validation("Invalid Search fallback locale".into()))?;
        let channel = public_channel_slug
            .map(canonical_channel_slug)
            .transpose()
            .map_err(|_| CommerceError::Validation("Invalid Search public channel".into()))?;
        if product_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let profile = channel.is_some()
            && tracing::enabled!(target: SEARCH_PROJECTION_PROFILE_TARGET, tracing::Level::DEBUG);
        let mut timer = SearchProjectionTimer::new(profile);
        let mut products = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Id.is_in(product_ids.iter().copied()))
            .filter(entities::product::Column::Status.eq(entities::product::ProductStatus::Active))
            .filter(entities::product::Column::PublishedAt.is_not_null())
            .order_by_asc(entities::product::Column::Id)
            .all(txn)
            .await?;
        products.retain(|product| {
            is_metadata_visible_for_public_channel(&product.metadata, channel.as_deref())
        });
        if products.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut translations = HashMap::new();
        for translation in entities::product_translation::Entity::find()
            .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
            .filter(
                entities::product_translation::Column::ProductId
                    .is_in(products.iter().map(|p| p.id)),
            )
            .filter(entities::product_translation::Column::Locale.eq(locale.as_str()))
            .all(txn)
            .await?
        {
            if translations
                .insert(translation.product_id, translation)
                .is_some()
            {
                return Err(
                    CoreError::Internal("Duplicate exact Search translation".into()).into(),
                );
            }
        }
        products.retain(|product| translations.contains_key(&product.id));
        let product_rows_us = timer.lap_us();
        let mut axes = self
            .project_search_variant_axes_for_products_in(
                txn,
                tenant_id,
                &products,
                &locale,
                &fallback_locale,
                channel.as_deref(),
            )
            .await?;
        let product_axes_us = timer.lap_us();
        let variant_ids: Vec<_> = axes
            .values()
            .flat_map(|product| product.variants.iter().map(|variant| variant.variant_id))
            .collect();
        let mut quantities = self
            .load_search_inventory_batch_in(txn, tenant_id, channel.as_deref(), &variant_ids)
            .await?;
        let mut prices = self
            .load_search_base_prices_batch_in(txn, tenant_id, channel.as_deref(), &axes)
            .await?;
        let product_commerce_us = timer.lap_us();
        let product_ids: Vec<_> = products.iter().map(|product| product.id).collect();
        let mut direct_categories =
            load_search_direct_category_ids_batch(txn, tenant_id, &product_ids).await?;
        let mut category_paths = HashMap::<Vec<Uuid>, Vec<Uuid>>::new();
        let taxonomy = self.taxonomy();
        if !products.is_empty()
            && (self.category_parents_port.is_some()
                || (self.taxonomy_port.is_none()
                    && products.iter().any(|product| {
                        product.primary_category_id.is_some()
                            || direct_categories.contains_key(&product.id)
                    })))
        {
            return Err(CoreError::External(
                "Search category hierarchy and root attributes require transaction-bound Taxonomy"
                    .into(),
            )
            .into());
        }
        let attribute_scope: Vec<_> = products
            .iter()
            .map(|product| (product.id, product.primary_category_id))
            .collect();
        let product_category_edges_us = timer.lap_us();
        let mut root_attributes =
            super::storefront_attributes::load_search_root_attributes_batch_in(
                txn,
                taxonomy.as_ref(),
                tenant_id,
                &attribute_scope,
                &locale,
                &fallback_locale,
                profile,
            )
            .await?;
        let product_attributes_us = timer.lap_us();
        let mut product_category_ancestors_us = 0;
        let mut output = BTreeMap::new();
        for product in products {
            let id = product.id;
            let translation = translations
                .remove(&id)
                .ok_or_else(|| CoreError::Internal("Missing admitted Search translation".into()))?;
            let axis = axes
                .remove(&id)
                .ok_or_else(|| CoreError::Internal("Missing admitted Search SKU facts".into()))?;
            // Take only this Product's SKU quantities; omitted rows remain
            // absent, not zero or stock evidence borrowed from another SKU.
            let product_quantities = axis
                .variants
                .iter()
                .filter_map(|variant| {
                    quantities
                        .remove(&variant.variant_id)
                        .map(|qty| (variant.variant_id, qty))
                })
                .collect();
            let direct_category_ids = direct_categories.remove(&id).unwrap_or_default();
            // Only reuse a hierarchy proved for this exact set in this snapshot.
            let category_ids = match category_paths.entry(direct_category_ids.clone()) {
                std::collections::hash_map::Entry::Occupied(proof) => proof.get().clone(),
                std::collections::hash_map::Entry::Vacant(proof) => {
                    let mut read_timer = SearchProjectionTimer::new(profile);
                    let resolved = load_search_category_ids_in(
                        txn,
                        taxonomy.as_ref(),
                        tenant_id,
                        &direct_category_ids,
                    )
                    .await?;
                    product_category_ancestors_us += read_timer.lap_us();
                    proof.insert(resolved).clone()
                }
            };
            let facts = Self::assemble_search_document_facts(
                product,
                translation,
                axis,
                SearchDocumentRelatedFacts {
                    root_attributes: root_attributes.remove(&id).unwrap_or_default(),
                    direct_category_ids,
                    category_ids,
                    prices: prices.remove(&id).unwrap_or_default(),
                    quantities: product_quantities,
                },
            )?;
            output.insert(id, facts);
        }
        if !quantities.is_empty() {
            return Err(
                CoreError::Internal("Unassigned Inventory facts in Search batch".into()).into(),
            );
        }
        if !prices.is_empty() || !direct_categories.is_empty() || !root_attributes.is_empty() {
            return Err(
                CoreError::Internal("Unassigned related facts in Search batch".into()).into(),
            );
        }
        if profile {
            tracing::debug!(target: SEARCH_PROJECTION_PROFILE_TARGET,
                product_rows_us, product_axes_us, product_commerce_us, product_category_edges_us,
                product_attributes_us, product_category_ancestors_us,
                product_facts_finish_us = timer.lap_us(),
                "Named Product owner facts");
        }
        Ok(output)
    }

    async fn load_search_inventory_batch_in(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        channel: Option<&str>,
        variant_ids: &[Uuid],
    ) -> CommerceResult<HashMap<Uuid, i32>> {
        if variant_ids.is_empty() {
            return Ok(HashMap::new());
        }
        if variant_ids.iter().any(Uuid::is_nil)
            || variant_ids.iter().copied().collect::<HashSet<_>>().len() != variant_ids.len()
        {
            return Err(
                CoreError::Internal("Invalid Search Inventory batch identity".into()).into(),
            );
        }
        let inventory = self.inventory_port.as_ref().ok_or_else(|| {
            CoreError::External("Search channel Inventory provider is unavailable".into())
        })?;
        let mut quantities = HashMap::new();
        // Stay within the existing per-read SKU budget even when a Product
        // witness batch contains multiple large variant sets.
        for batch in variant_ids.chunks(MAX_STOREFRONT_PRODUCT_VARIANTS as usize) {
            let rows = inventory
                .load_available_inventory_by_variant_for_public_channel(
                    crate::ports::InventoryConnection::Transaction(txn),
                    tenant_id,
                    channel,
                    batch,
                )
                .await?;
            validate_inventory_snapshot_scope(batch, &rows)?;
            quantities.extend(rows);
        }
        Ok(quantities)
    }

    async fn load_search_base_prices_batch_in(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        channel: Option<&str>,
        axes: &BTreeMap<Uuid, crate::ProductSearchAxisFacts>,
    ) -> CommerceResult<HashMap<Uuid, Vec<CatalogBasePriceSnapshot>>> {
        use crate::ports::pricing::MAX_STOREFRONT_BASE_PRICE_SKUS;

        if axes.is_empty() {
            return Ok(HashMap::new());
        }
        let pricing = self.pricing_port.as_ref().ok_or_else(|| {
            CoreError::External("Search base Pricing provider is unavailable".into())
        })?;
        let ids: Vec<_> = axes
            .iter()
            .flat_map(|(&product_id, facts)| {
                facts
                    .variants
                    .iter()
                    .map(move |variant| (variant.variant_id, product_id))
            })
            .collect();
        let mut products = HashMap::<Uuid, Vec<CatalogBasePriceSnapshot>>::new();
        for pairs in ids.chunks(MAX_STOREFRONT_BASE_PRICE_SKUS) {
            let batch = pairs.iter().copied().collect::<HashMap<_, _>>();
            let rows = pricing
                .load_storefront_base_prices_batch_in_tx(txn, tenant_id, &batch, channel)
                .await?;
            for row in rows {
                let product_id = batch.get(&row.variant_id).copied().ok_or_else(|| {
                    CoreError::Internal("Pricing returned a SKU outside the Search batch".into())
                })?;
                products.entry(product_id).or_default().push(row);
            }
        }
        Ok(products)
    }

    fn assemble_search_document_facts(
        product: entities::product::Model,
        translation: entities::product_translation::Model,
        axes: crate::ProductSearchAxisFacts,
        related: SearchDocumentRelatedFacts,
    ) -> CommerceResult<crate::ProductSearchDocumentFacts> {
        use crate::index_channel_visibility::{
            ProductChannelVisibility, decode_product_visibility,
        };
        let allowed_channel_slugs = match decode_product_visibility(&product.metadata)
            .map_err(|_| CoreError::Internal("Invalid Search Product visibility".into()))?
        {
            ProductChannelVisibility::Unrestricted => Vec::new(),
            ProductChannelVisibility::Restricted(slugs) => slugs,
        };
        let published_at = product
            .published_at
            .as_ref()
            .ok_or_else(|| {
                CoreError::Internal("Search Product has no publication timestamp".into())
            })?
            .with_timezone(&Utc);
        let variant_commerce =
            assemble_search_variant_commerce(&axes.variants, related.prices, related.quantities)?;
        Ok(crate::ProductSearchDocumentFacts {
            axes,
            direct_category_ids: related.direct_category_ids,
            category_ids: related.category_ids,
            root_attributes: related.root_attributes,
            variant_commerce,
            allowed_channel_slugs,
            title: translation.title,
            handle: translation.handle,
            description: translation.description,
            vendor: product.vendor,
            meta_title: translation.meta_title,
            meta_description: translation.meta_description,
            published_at,
            created_at: product.created_at.with_timezone(&Utc),
            updated_at: product.updated_at.with_timezone(&Utc),
        })
    }

    /// Read bounded Product-owned Search facts in the supplied repeatable-read
    /// snapshot. The caller must authorize the explicit public channel and locale.
    /// These facts do not authorize a different audience or certify later
    /// projection freshness. No Search or Index storage is consulted.
    pub async fn project_search_variant_axes_in(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: &str,
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<Option<crate::ProductSearchAxisFacts>> {
        if tenant_id.is_nil() || product_id.is_nil() {
            return Err(CommerceError::Validation(
                "Invalid Search Product identity".into(),
            ));
        }
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(CoreError::External("Search axis facts require PostgreSQL".into()).into());
        }
        let product = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Id.eq(product_id))
            .filter(entities::product::Column::Status.eq(entities::product::ProductStatus::Active))
            .filter(entities::product::Column::PublishedAt.is_not_null())
            .one(txn)
            .await?;
        let Some(product) = product.filter(|product| {
            is_metadata_visible_for_public_channel(&product.metadata, public_channel_slug)
        }) else {
            return Ok(None);
        };
        Ok(self
            .project_search_variant_axes_for_products_in(
                txn,
                tenant_id,
                &[product],
                locale,
                fallback_locale,
                public_channel_slug,
            )
            .await?
            .remove(&product_id))
    }

    async fn project_search_variant_axes_for_products_in(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        products: &[entities::product::Model],
        locale: &str,
        fallback_locale: &str,
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<BTreeMap<Uuid, crate::ProductSearchAxisFacts>> {
        use crate::search_consistency::{
            ProductSearchAxisFacts, ProductSearchVariantAxisFacts,
            filter_complete_search_axis_tuple, validate_search_variant_cardinality,
        };
        if products.is_empty() {
            return Ok(BTreeMap::new());
        }
        let ids = serde_json::json!(
            products
                .iter()
                .map(|product| product.id)
                .collect::<Vec<_>>()
        );
        // Per-Product LIMIT + 1 applies before grouping, never a global truncation.
        let definitions =
            SearchAxisDefinitionRow::find_by_statement(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    "SELECT p.id::uuid AS product_id, facts.*
                 FROM jsonb_array_elements_text($2::jsonb) AS p(id)
                 CROSS JOIN LATERAL (
                     SELECT axis.attribute_id, (a.id IS NOT NULL) AS definition_present,
                            COALESCE(a.is_filterable, FALSE) AS is_filterable
                     FROM product_variant_axes axis
                     LEFT JOIN product_attributes a ON a.tenant_id = axis.tenant_id
                        AND a.id = axis.attribute_id AND a.archived_at IS NULL
                        AND a.value_type = 'select' AND a.scope IN ('variant', 'both')
                     WHERE axis.tenant_id = $1 AND axis.product_id = p.id::uuid
                     ORDER BY axis.attribute_id LIMIT {}
                 ) facts ORDER BY product_id, facts.attribute_id",
                    MAX_VARIANT_AXES + 1,
                ),
                [tenant_id.into(), ids.clone().into()],
            ))
            .all(txn)
            .await?;
        let variant_limit = MAX_STOREFRONT_PRODUCT_VARIANTS as usize;
        let skus = SearchAxisVariantRow::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT p.id::uuid AS product_id, facts.*
                 FROM jsonb_array_elements_text($2::jsonb) AS p(id)
                 CROSS JOIN LATERAL (
                     SELECT id, index_revision, inventory_policy FROM product_variants
                     WHERE tenant_id = $1 AND product_id = p.id::uuid ORDER BY id LIMIT {}
                 ) facts ORDER BY product_id, facts.id",
                variant_limit + 1,
            ),
            [tenant_id.into(), ids.into()],
        ))
        .all(txn)
        .await?;
        let mut definitions_by_product = HashMap::<Uuid, Vec<_>>::new();
        for row in definitions {
            definitions_by_product
                .entry(row.product_id)
                .or_default()
                .push(row);
        }
        let mut skus_by_product = HashMap::<Uuid, Vec<_>>::new();
        let mut variant_ids = Vec::new();
        for row in skus {
            variant_ids.push(row.id);
            let group = skus_by_product.entry(row.product_id).or_default();
            if group.len() >= variant_limit {
                return Err(CommerceError::Validation(
                    "Search SKU projection exceeds its read bound".into(),
                ));
            }
            group.push(row);
        }
        let mut values = HashMap::new();
        for batch in variant_ids.chunks(variant_limit) {
            values.extend(
                load_variant_axis_values(txn, tenant_id, batch, locale, fallback_locale, true)
                    .await?,
            );
        }
        let policy = if products.iter().any(|product| {
            product.primary_category_id.is_some()
                && definitions_by_product.contains_key(&product.id)
        }) {
            Some(
                self.load_catalog_axis_admission_in(
                    txn,
                    tenant_id,
                    &rustok_product_ports::ProductVariantAxisSelection::default(),
                )
                .await?,
            )
        } else {
            None
        };
        let mut result = BTreeMap::new();
        for product in products {
            let configured = definitions_by_product
                .remove(&product.id)
                .unwrap_or_default();
            if configured.len() > MAX_VARIANT_AXES
                || configured
                    .iter()
                    .any(|row| row.attribute_id.is_nil() || !row.definition_present)
                || configured
                    .windows(2)
                    .any(|pair| pair[0].attribute_id >= pair[1].attribute_id)
            {
                return Err(CommerceError::Validation(
                    "Invalid Search axis configuration".into(),
                ));
            }
            let variants = skus_by_product.remove(&product.id).unwrap_or_default();
            validate_search_variant_cardinality(configured.len(), variants.len())?;
            let configured_ids = configured
                .iter()
                .map(|row| row.attribute_id)
                .collect::<Vec<_>>();
            let filterable: HashSet<_> = configured
                .iter()
                .filter(|row| {
                    row.is_filterable
                        && product
                            .primary_category_id
                            .zip(policy.as_ref())
                            .is_some_and(|(category, policy)| {
                                policy.allows_attribute(category, row.attribute_id)
                            })
                })
                .map(|row| row.attribute_id)
                .collect();
            let mut projected = Vec::with_capacity(variants.len());
            let mut seen = HashSet::with_capacity(variants.len());
            for variant in variants {
                let source_version = u64::try_from(variant.index_revision)
                    .ok()
                    .filter(|revision| *revision > 0)
                    .ok_or_else(|| {
                        CoreError::Internal("Invalid Search SKU source revision".into())
                    })?;
                if variant.id.is_nil() {
                    return Err(CoreError::Internal("Invalid Search SKU identity".into()).into());
                }
                let axis_values = filter_complete_search_axis_tuple(
                    &configured_ids,
                    values.remove(&variant.id).unwrap_or_default(),
                    &filterable,
                    &mut seen,
                )?;
                projected.push(ProductSearchVariantAxisFacts {
                    variant_id: variant.id,
                    source_version,
                    axis_values,
                    allows_backorder: super::helpers::inventory_policy_allows_backorder(
                        &variant.inventory_policy,
                    ),
                });
            }
            result.insert(
                product.id,
                ProductSearchAxisFacts {
                    tenant_id,
                    product_id: product.id,
                    primary_category_id: product.primary_category_id,
                    locale: locale.to_owned(),
                    channel_slug: public_channel_slug.map(str::to_owned),
                    variants: projected,
                },
            );
        }
        if !values.is_empty() || !definitions_by_product.is_empty() || !skus_by_product.is_empty() {
            return Err(
                CoreError::Internal("Foreign owner facts in Search SKU projection".into()).into(),
            );
        }
        Ok(result)
    }
}

#[derive(Debug, FromQueryResult)]
struct VariantTitlePartRow {
    variant_id: Uuid,
    label: String,
}

/// Loads one display title per variant from the localized option labels of its
/// axis assignments, ordered by the product's axis positions.
///
/// This is the write-side source of the seeded `variant_translations.title` and the
/// fallback for read-side titles: a human-readable projection of the sparse tuple
/// (`"Red / M"`), never the machine `combination_identity`. An option without a
/// translation in the requested or fallback locale falls back to its dictionary
/// code; a variant without assignments is titled `Default`.
pub async fn load_variant_display_titles<C: ConnectionTrait>(
    db: &C,
    tenant_id: Uuid,
    product_id: Uuid,
    variant_ids: &[Uuid],
    locale: &str,
    fallback_locale: &str,
) -> CommerceResult<HashMap<Uuid, String>> {
    if variant_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let backend = db.get_database_backend();
    let variant_placeholders = variant_ids
        .iter()
        .enumerate()
        .map(|(index, _)| sql_placeholder(backend, index + 5))
        .collect::<Vec<_>>()
        .join(", ");
    // Bound the owner tuple before dictionary/locale joins. Without the
    // PostgreSQL planner fence, a low cardinality estimate can multiply all
    // eligible options by the SKU set before it joins the actual assignments.
    let materialized = if backend == DbBackend::Postgres {
        "MATERIALIZED "
    } else {
        ""
    };
    let mut values: Vec<sea_orm::Value> = match backend {
        // SQLite's anonymous markers follow the CTE and then the locale joins.
        DbBackend::Sqlite => vec![tenant_id.into(), product_id.into()],
        _ => vec![
            tenant_id.into(),
            locale.into(),
            fallback_locale.into(),
            product_id.into(),
        ],
    };
    values.extend(variant_ids.iter().map(|id| (*id).into()));
    if backend == DbBackend::Sqlite {
        values.extend([locale.into(), fallback_locale.into()]);
    }
    let rows = VariantTitlePartRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            r#"
            WITH selected_axis_options AS {materialized}(
                SELECT pvav.tenant_id, pvav.variant_id, axis.position, axis.id AS axis_id,
                       pvao.option_id
                FROM product_variant_attribute_values pvav
                JOIN product_variants pv
                  ON pv.id = pvav.variant_id AND pv.tenant_id = pvav.tenant_id
                JOIN product_variant_axes axis
                  ON axis.tenant_id = pvav.tenant_id
                 AND axis.product_id = pv.product_id
                 AND axis.attribute_id = pvav.attribute_id
                JOIN product_variant_attribute_value_options pvao
                  ON pvao.tenant_id = pvav.tenant_id AND pvao.value_id = pvav.id
                WHERE pvav.tenant_id = {tenant_ph}
                  AND pvav.detached_at IS NULL
                  AND axis.product_id = {product_ph}
                  AND pvav.variant_id IN ({variant_placeholders})
            )
            SELECT selected.variant_id,
                   COALESCE(paot.label, fallback_paot.label, pao.code) AS label
            FROM selected_axis_options selected
            JOIN product_attribute_options pao
              ON pao.id = selected.option_id AND pao.tenant_id = selected.tenant_id
            LEFT JOIN product_attribute_option_translations paot
              ON paot.option_id = pao.id AND paot.locale = {locale_ph}
            LEFT JOIN product_attribute_option_translations fallback_paot
              ON fallback_paot.option_id = pao.id AND fallback_paot.locale = {fallback_ph}
            ORDER BY selected.variant_id ASC, selected.position ASC, selected.axis_id ASC,
                     selected.option_id ASC
            "#,
            locale_ph = sql_placeholder(backend, 2),
            fallback_ph = sql_placeholder(backend, 3),
            tenant_ph = sql_placeholder(backend, 1),
            product_ph = sql_placeholder(backend, 4),
        ),
        values,
    ))
    .all(db)
    .await?;

    let mut parts_by_variant: HashMap<Uuid, Vec<String>> = HashMap::new();
    for row in rows {
        parts_by_variant
            .entry(row.variant_id)
            .or_default()
            .push(row.label);
    }
    Ok(parts_by_variant
        .into_iter()
        .map(|(variant_id, labels)| {
            let references = labels.iter().map(String::as_str).collect::<Vec<_>>();
            (
                variant_id,
                generate_variant_title_from_axis_values(references.as_slice()),
            )
        })
        .collect())
}

pub(crate) fn resolve_image_alt_text(
    translations: &[entities::product_image_translation::Model],
    locale: &str,
    fallback_locale: Option<&str>,
) -> Option<String> {
    let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
    let selected = translations
        .iter()
        .find(|translation| rustok_api::locale_tags_match(&translation.locale, locale))
        .or_else(|| {
            translations.iter().find(|translation| {
                rustok_api::locale_tags_match(&translation.locale, fallback_locale)
            })
        })
        .or_else(|| translations.iter().min_by(|a, b| a.locale.cmp(&b.locale)));

    selected.and_then(|translation| translation.alt_text.clone())
}

impl CatalogService {
    /// SEO projection for one product: product row + translations + images only.
    /// Four point queries instead of the full detail projection (variants, prices,
    /// inventory, tags, attributes are invisible to SEO mapping).
    pub async fn get_product_seo_projection(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: &str,
    ) -> CommerceResult<Option<crate::dto::ProductSeoProjection>> {
        let Some(product) = entities::product::Entity::find_by_id(product_id)
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?
        else {
            return Ok(None);
        };
        let translations = entities::product_translation::Entity::find()
            .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
            .filter(entities::product_translation::Column::ProductId.eq(product_id))
            .order_by_asc(entities::product_translation::Column::Locale)
            .all(&self.db)
            .await?;
        let images = entities::product_image::Entity::find()
            .filter(entities::product_image::Column::ProductId.eq(product_id))
            .order_by_asc(entities::product_image::Column::Position)
            .order_by_asc(entities::product_image::Column::Id)
            .all(&self.db)
            .await?;
        let mut image_translations =
            Self::load_product_image_translation_map(&self.db, &images).await?;

        Ok(Some(Self::assemble_product_seo_projection(
            product,
            translations,
            images,
            &mut image_translations,
            locale,
            fallback_locale,
        )))
    }

    /// SEO projections for a page of products: four set-based queries regardless of
    /// page size, so scans (diagnostics state loads, bulk summaries, sitemap
    /// candidates) stop paying per-product query fan-out.
    pub async fn get_product_seo_projections(
        &self,
        tenant_id: Uuid,
        product_ids: &[Uuid],
        locale: &str,
        fallback_locale: &str,
    ) -> CommerceResult<Vec<crate::dto::ProductSeoProjection>> {
        if product_ids.is_empty() {
            return Ok(Vec::new());
        }
        let products = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Id.is_in(product_ids.to_vec()))
            .order_by_asc(entities::product::Column::Id)
            .all(&self.db)
            .await?;
        if products.is_empty() {
            return Ok(Vec::new());
        }
        let loaded_ids = products
            .iter()
            .map(|product| product.id)
            .collect::<Vec<_>>();
        let translations = entities::product_translation::Entity::find()
            .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
            .filter(entities::product_translation::Column::ProductId.is_in(loaded_ids.clone()))
            .order_by_asc(entities::product_translation::Column::Locale)
            .all(&self.db)
            .await?;
        let images = entities::product_image::Entity::find()
            .filter(entities::product_image::Column::ProductId.is_in(loaded_ids))
            .order_by_asc(entities::product_image::Column::Position)
            .order_by_asc(entities::product_image::Column::Id)
            .all(&self.db)
            .await?;
        let mut image_translations =
            Self::load_product_image_translation_map(&self.db, &images).await?;

        let mut translations_by_product: HashMap<Uuid, Vec<entities::product_translation::Model>> =
            HashMap::new();
        for translation in translations {
            translations_by_product
                .entry(translation.product_id)
                .or_default()
                .push(translation);
        }
        let mut images_by_product: HashMap<Uuid, Vec<entities::product_image::Model>> =
            HashMap::new();
        for image in images {
            images_by_product
                .entry(image.product_id)
                .or_default()
                .push(image);
        }

        let mut projections = Vec::with_capacity(products.len());
        for product in products {
            let product_translations = translations_by_product
                .remove(&product.id)
                .unwrap_or_default();
            let product_images = images_by_product.remove(&product.id).unwrap_or_default();
            projections.push(Self::assemble_product_seo_projection(
                product,
                product_translations,
                product_images,
                &mut image_translations,
                locale,
                fallback_locale,
            ));
        }
        Ok(projections)
    }

    async fn load_product_image_translation_map(
        db: &sea_orm::DatabaseConnection,
        images: &[entities::product_image::Model],
    ) -> CommerceResult<HashMap<Uuid, Vec<entities::product_image_translation::Model>>> {
        if images.is_empty() {
            return Ok(HashMap::new());
        }
        let image_ids = images.iter().map(|image| image.id).collect::<Vec<_>>();
        let translations = entities::product_image_translation::Entity::find()
            .filter(entities::product_image_translation::Column::ImageId.is_in(image_ids))
            .order_by_asc(entities::product_image_translation::Column::Locale)
            .all(db)
            .await?;
        let mut by_image: HashMap<Uuid, Vec<entities::product_image_translation::Model>> =
            HashMap::new();
        for translation in translations {
            by_image
                .entry(translation.image_id)
                .or_default()
                .push(translation);
        }
        Ok(by_image)
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble_product_seo_projection(
        product: entities::product::Model,
        translations: Vec<entities::product_translation::Model>,
        images: Vec<entities::product_image::Model>,
        image_translations: &mut HashMap<Uuid, Vec<entities::product_image_translation::Model>>,
        locale: &str,
        fallback_locale: &str,
    ) -> crate::dto::ProductSeoProjection {
        crate::dto::ProductSeoProjection {
            id: product.id,
            status: product.status.clone().into(),
            published_at: product.published_at.map(Into::into),
            translations: translations
                .into_iter()
                .map(|translation| ProductTranslationResponse {
                    locale: translation.locale,
                    title: translation.title,
                    handle: translation.handle,
                    description: translation.description,
                    meta_title: translation.meta_title,
                    meta_description: translation.meta_description,
                })
                .collect(),
            images: images
                .into_iter()
                .map(|image| {
                    let translations = image_translations.remove(&image.id).unwrap_or_default();
                    let alt_text =
                        resolve_image_alt_text(&translations, locale, Some(fallback_locale));
                    ProductImageResponse {
                        id: image.id,
                        media_id: image.media_id,
                        url: format_product_media_url(image.media_id),
                        alt_text,
                        position: image.position,
                        translations: translations
                            .into_iter()
                            .map(|translation| ProductImageTranslationResponse {
                                locale: translation.locale,
                                alt_text: translation.alt_text,
                            })
                            .collect(),
                    }
                })
                .collect(),
        }
    }

    pub async fn get_product(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
    ) -> CommerceResult<ProductResponse> {
        self.get_product_with_locale_fallback(tenant_id, product_id, PLATFORM_FALLBACK_LOCALE, None)
            .await
    }

    #[instrument(skip(self))]
    pub async fn get_product_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
    ) -> CommerceResult<ProductResponse> {
        self.get_product_in(
            &self.db,
            tenant_id,
            product_id,
            locale,
            fallback_locale,
            None,
        )
        .await
    }

    pub(crate) async fn get_product_for_catalog_read(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        variant_limit: Option<u64>,
        context: &PortContext,
    ) -> CommerceResult<ProductResponse> {
        self.get_product_projection_in(
            &self.db,
            tenant_id,
            product_id,
            ProductProjectionRead {
                locale,
                fallback_locale,
                variant_limit,
                schema: ProductProjectionSchema::CatalogRead(context),
            },
        )
        .await
    }

    /// Build the public snapshot on the write connection before its commit.
    pub(super) async fn get_product_in<
        C: ConnectionTrait
            + crate::ports::pricing::AsPricingConnection
            + crate::ports::AsInventoryConnection
            + crate::ports::AsTaxonomyConnection,
    >(
        &self,
        conn: &C,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        variant_limit: Option<u64>,
    ) -> CommerceResult<ProductResponse> {
        self.get_product_projection_in(
            conn,
            tenant_id,
            product_id,
            ProductProjectionRead {
                locale,
                fallback_locale,
                variant_limit,
                schema: ProductProjectionSchema::Connection,
            },
        )
        .await
    }

    /// Project the command result, reusing the definitions from preparation when available.
    pub(super) async fn get_product_write_response(
        &self,
        txn: &ProductWriteTransaction,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        schema: Option<&CustomFieldsSchema>,
    ) -> CommerceResult<ProductResponse> {
        self.get_product_projection_in(
            txn,
            tenant_id,
            product_id,
            ProductProjectionRead {
                locale,
                fallback_locale: None,
                variant_limit: None,
                schema: schema.map_or(
                    ProductProjectionSchema::Connection,
                    ProductProjectionSchema::Pinned,
                ),
            },
        )
        .await
    }

    async fn get_product_projection_in<
        C: ConnectionTrait
            + crate::ports::pricing::AsPricingConnection
            + crate::ports::AsInventoryConnection
            + crate::ports::AsTaxonomyConnection,
    >(
        &self,
        conn: &C,
        tenant_id: Uuid,
        product_id: Uuid,
        read: ProductProjectionRead<'_>,
    ) -> CommerceResult<ProductResponse> {
        let ProductProjectionRead {
            locale,
            fallback_locale,
            variant_limit,
            schema,
        } = read;
        debug!(product_id = %product_id, "Fetching product");

        let product = entities::product::Entity::find_by_id(product_id)
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .one(conn)
            .await?
            .ok_or_else(|| {
                warn!(product_id = %product_id, "Product not found");
                CommerceError::ProductNotFound(product_id)
            })?;

        let tag_locale = locale;
        let (translations, variant_axes, variants, images, product_tags, resolved_metadata) = tokio::try_join!(
            async {
                Ok::<_, CommerceError>(
                    entities::product_translation::Entity::find()
                        .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
                        .filter(entities::product_translation::Column::ProductId.eq(product_id))
                        .all(conn)
                        .await?,
                )
            },
            load_product_variant_axes(
                conn,
                tenant_id,
                product_id,
                locale,
                fallback_locale,
                variant_limit.is_some()
            ),
            async {
                Ok::<_, CommerceError>({
                    let mut query = entities::product_variant::Entity::find()
                        .filter(entities::product_variant::Column::TenantId.eq(tenant_id))
                        .filter(entities::product_variant::Column::ProductId.eq(product_id))
                        .order_by_asc(entities::product_variant::Column::Position)
                        .order_by_asc(entities::product_variant::Column::Id);
                    if let Some(limit) = variant_limit {
                        let probe = limit.checked_add(1).ok_or_else(|| {
                            CommerceError::Validation(
                                "public SKU read bound is invalid".to_string(),
                            )
                        })?;
                        query = query.limit(probe);
                    }
                    let rows = query.all(conn).await?;
                    if variant_limit.is_some_and(|limit| rows.len() as u64 > limit) {
                        return Err(CommerceError::Validation(format!(
                            "storefront selection supports at most {MAX_STOREFRONT_PRODUCT_VARIANTS} real SKUs; reconfigure the product before publishing",
                        )));
                    }
                    rows
                })
            },
            async {
                Ok::<_, CommerceError>(
                    entities::product_image::Entity::find()
                        .filter(entities::product_image::Column::ProductId.eq(product_id))
                        .order_by_asc(entities::product_image::Column::Position)
                        .order_by_asc(entities::product_image::Column::Id)
                        .all(conn)
                        .await?,
                )
            },
            self.load_product_tags_in(
                conn,
                tenant_id,
                product_id,
                tag_locale,
                fallback_locale.or(Some(PLATFORM_FALLBACK_LOCALE)),
                match schema {
                    ProductProjectionSchema::CatalogRead(context) => Some(context),
                    ProductProjectionSchema::Connection | ProductProjectionSchema::Pinned(_) =>
                        None,
                },
            ),
            async {
                let fallback = fallback_locale.unwrap_or(locale);
                let loaded;
                let schema = match schema {
                    ProductProjectionSchema::Pinned(schema) => schema,
                    ProductProjectionSchema::CatalogRead(context)
                        if self.flex_schema_source == ProductFlexSchemaSource::Shared
                            && let CatalogFlexSchemaRead::Selected(port) =
                                &self.flex_schema_read_port =>
                    {
                        let port = port.as_ref().ok_or_else(|| {
                            flex_schema_error(PortError::unavailable(
                                "flex.attached_schema_unavailable",
                                "Flex attached schema provider is not selected",
                            ))
                        })?;
                        loaded = catalog_flex_schema(port.as_ref(), context, tenant_id).await?;
                        &loaded
                    }
                    ProductProjectionSchema::Connection
                    | ProductProjectionSchema::CatalogRead(_) => {
                        loaded = self.flex_schema_source.load(conn, tenant_id).await?;
                        &loaded
                    }
                };
                resolve_product_metadata_with_schema(
                    conn,
                    tenant_id,
                    product_id,
                    &product.metadata,
                    locale,
                    fallback,
                    schema,
                )
                .await
            },
        )?;

        let variant_ids: Vec<Uuid> = variants.iter().map(|v| v.id).collect();
        let (
            all_prices,
            variant_translations,
            available_inventory_by_variant,
            mut axis_values_by_variant,
        ) = tokio::try_join!(
            async {
                if variant_ids.is_empty() {
                    Ok::<_, CommerceError>(Vec::new())
                } else if let Some(port) = &self.pricing_port {
                    port.load_catalog_base_prices_for_variants(
                        conn.as_pricing_connection(),
                        tenant_id,
                        product_id,
                        &variant_ids,
                    )
                    .await
                    .map_err(Into::into)
                } else {
                    Ok(Vec::new())
                }
            },
            async {
                if variant_ids.is_empty() {
                    Ok::<_, CommerceError>(Vec::new())
                } else {
                    Ok::<_, CommerceError>(
                        entities::variant_translation::Entity::find()
                            .filter(
                                entities::variant_translation::Column::VariantId
                                    .is_in(variant_ids.clone()),
                            )
                            .order_by_asc(entities::variant_translation::Column::Locale)
                            .all(conn)
                            .await?,
                    )
                }
            },
            async {
                if variant_ids.is_empty() {
                    Ok::<_, CommerceError>(HashMap::new())
                } else if let Some(port) = &self.inventory_port {
                    port.load_available_quantities(
                        conn.as_inventory_connection(),
                        tenant_id,
                        &variant_ids,
                    )
                    .await
                    .map_err(CommerceError::from)
                } else {
                    Ok(HashMap::new())
                }
            },
            load_variant_axis_values(
                conn,
                tenant_id,
                &variant_ids,
                locale,
                fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE),
                variant_limit.is_some()
            ),
        )?;

        validate_catalog_price_snapshot_scope(&variant_ids, &all_prices)?;
        validate_inventory_snapshot_scope(&variant_ids, &available_inventory_by_variant)?;
        let mut prices_by_variant: HashMap<Uuid, Vec<CatalogBasePriceSnapshot>> = HashMap::new();
        for price in all_prices {
            prices_by_variant
                .entry(price.variant_id)
                .or_default()
                .push(price);
        }

        let mut variant_translations_by_variant: HashMap<
            Uuid,
            Vec<entities::variant_translation::Model>,
        > = HashMap::new();
        for translation in variant_translations {
            variant_translations_by_variant
                .entry(translation.variant_id)
                .or_default()
                .push(translation);
        }

        let variant_title_fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        let variant_responses: Vec<VariantResponse> = variants
            .into_iter()
            .map(|variant| {
                let prices = prices_by_variant.remove(&variant.id).unwrap_or_default();

                let price_responses: Vec<PriceResponse> = prices
                    .into_iter()
                    .map(|price| PriceResponse {
                        currency_code: price.currency_code,
                        amount: price.amount,
                        compare_at_amount: price.compare_at_amount,
                        on_sale: price
                            .compare_at_amount
                            .map(|c| c > price.amount)
                            .unwrap_or(false),
                    })
                    .collect();

                let translations = variant_translations_by_variant
                    .remove(&variant.id)
                    .unwrap_or_default();
                let axis_values = axis_values_by_variant
                    .remove(&variant.id)
                    .unwrap_or_default();
                let title = variant_display_title(
                    &translations,
                    &axis_values,
                    locale,
                    variant_title_fallback_locale,
                );
                let available_inventory = resolve_variant_inventory_quantity(
                    variant.id,
                    variant.inventory_quantity,
                    &available_inventory_by_variant,
                );

                VariantResponse {
                    id: variant.id,
                    revision: variant.revision.to_string(),
                    product_id: variant.product_id,
                    image_id: variant.image_id,
                    sku: variant.sku,
                    barcode: variant.barcode,
                    shipping_profile_slug: variant.shipping_profile_slug.clone(),
                    title,
                    translations: translations
                        .into_iter()
                        .map(|translation| VariantTranslationResponse {
                            locale: translation.locale,
                            title: translation.title,
                        })
                        .collect(),
                    combination_identity: variant.combination_identity,
                    axis_values,
                    prices: price_responses,
                    inventory_quantity: available_inventory,
                    inventory_policy: variant.inventory_policy.clone(),
                    in_stock: available_inventory > 0
                        || inventory_policy_allows_backorder(&variant.inventory_policy),
                    weight: variant.weight,
                    weight_unit: variant.weight_unit,
                    position: variant.position,
                }
            })
            .collect();

        let image_ids: Vec<Uuid> = images.iter().map(|image| image.id).collect();
        let image_translations = if !image_ids.is_empty() {
            entities::product_image_translation::Entity::find()
                .filter(entities::product_image_translation::Column::ImageId.is_in(image_ids))
                .order_by_asc(entities::product_image_translation::Column::Locale)
                .all(conn)
                .await?
        } else {
            Vec::new()
        };
        let mut image_translations_by_image: HashMap<
            Uuid,
            Vec<entities::product_image_translation::Model>,
        > = HashMap::new();
        for translation in image_translations {
            image_translations_by_image
                .entry(translation.image_id)
                .or_default()
                .push(translation);
        }

        let fulfillment_requirement =
            ProductFulfillmentRequirement::from_product_type(product.product_type.as_deref());

        let product_brands = entities::product_brand::Entity::find()
            .filter(entities::product_brand::Column::TenantId.eq(tenant_id))
            .filter(entities::product_brand::Column::ProductId.eq(product_id))
            .order_by_desc(entities::product_brand::Column::IsPrimary)
            .order_by_asc(entities::product_brand::Column::Position)
            .order_by_asc(entities::product_brand::Column::CreatedAt)
            .all(conn)
            .await?;

        let brand_responses: Vec<crate::dto::ProductBrandResponse> = product_brands
            .into_iter()
            .map(|brand| crate::dto::ProductBrandResponse {
                id: brand.id,
                brand_id: brand.brand_id,
                is_primary: brand.is_primary,
                role: brand.role,
                position: brand.position,
            })
            .collect();

        let response = ProductResponse {
            id: product.id,
            tenant_id: product.tenant_id,
            status: product.status.into(),
            seller_id: product.seller_id,
            vendor: product.vendor,
            product_type: product.product_type,
            fulfillment_requirement,
            shipping_profile_slug: product
                .shipping_profile_slug
                .clone()
                .or_else(|| extract_shipping_profile_slug(&product.metadata)),
            primary_category_id: product.primary_category_id,
            brands: brand_responses,
            tags: product_tags
                .tags
                .iter()
                .map(|tag| tag.name.clone())
                .collect(),
            // Only the bounded published projection supplies storefront link identities.
            storefront_catalog_tags: if variant_limit.is_some() {
                product_tags.tags
            } else {
                Vec::new()
            },
            metadata: resolved_metadata,
            created_at: product.created_at.into(),
            updated_at: product.updated_at.into(),
            published_at: product.published_at.map(Into::into),
            revision: product.revision,
            translations: translations
                .into_iter()
                .map(|translation| ProductTranslationResponse {
                    locale: translation.locale,
                    title: translation.title,
                    handle: translation.handle,
                    description: translation.description,
                    meta_title: translation.meta_title,
                    meta_description: translation.meta_description,
                })
                .collect(),
            variant_axes,
            variants: variant_responses,
            images: images
                .into_iter()
                .map(|image| {
                    let translations = image_translations_by_image
                        .remove(&image.id)
                        .unwrap_or_default();
                    let alt_text = resolve_image_alt_text(&translations, locale, fallback_locale);
                    ProductImageResponse {
                        id: image.id,
                        media_id: image.media_id,
                        url: format_product_media_url(image.media_id),
                        alt_text,
                        position: image.position,
                        translations: translations
                            .into_iter()
                            .map(|translation| ProductImageTranslationResponse {
                                locale: translation.locale,
                                alt_text: translation.alt_text,
                            })
                            .collect(),
                    }
                })
                .collect(),
            // Admin reads resolve attribute values through the catalog schema service; the
            // storefront projection fills this block for published detail reads.
            storefront_attributes: Vec::new(),
        };

        debug!(
            product_id = %product_id,
            variants_count = response.variants.len(),
            "Product fetched successfully"
        );

        Ok(response)
    }

    pub(super) async fn get_variant_in<
        C: ConnectionTrait
            + crate::ports::pricing::AsPricingConnection
            + crate::ports::AsInventoryConnection
            + crate::ports::AsTaxonomyConnection,
    >(
        &self,
        conn: &C,
        tenant_id: Uuid,
        variant_id: Uuid,
    ) -> CommerceResult<VariantResponse> {
        let variant = entities::product_variant::Entity::find_by_id(variant_id)
            .filter(entities::product_variant::Column::TenantId.eq(tenant_id))
            .one(conn)
            .await?
            .ok_or(CommerceError::VariantNotFound(variant_id))?;

        let variant_ids = [variant_id];
        let (prices, translations, available_inventory_by_variant, mut axis_values_by_variant) = tokio::try_join!(
            async {
                if let Some(port) = &self.pricing_port {
                    port.load_catalog_base_prices_for_variants(
                        conn.as_pricing_connection(),
                        tenant_id,
                        variant.product_id,
                        &variant_ids,
                    )
                    .await
                    .map_err(Into::into)
                } else {
                    Ok(Vec::new())
                }
            },
            async {
                Ok::<_, CommerceError>(
                    entities::variant_translation::Entity::find()
                        .filter(entities::variant_translation::Column::VariantId.eq(variant_id))
                        .order_by_asc(entities::variant_translation::Column::Locale)
                        .all(conn)
                        .await?,
                )
            },
            async {
                if variant_ids.is_empty() {
                    Ok::<_, CommerceError>(HashMap::new())
                } else if let Some(port) = &self.inventory_port {
                    port.load_available_quantities(
                        conn.as_inventory_connection(),
                        tenant_id,
                        &variant_ids,
                    )
                    .await
                    .map_err(CommerceError::from)
                } else {
                    Ok(HashMap::new())
                }
            },
            load_variant_axis_values(
                conn,
                tenant_id,
                &variant_ids,
                PLATFORM_FALLBACK_LOCALE,
                PLATFORM_FALLBACK_LOCALE,
                false
            ),
        )?;

        validate_catalog_price_snapshot_scope(&variant_ids, &prices)?;
        validate_inventory_snapshot_scope(&variant_ids, &available_inventory_by_variant)?;
        let price_responses: Vec<PriceResponse> = prices
            .into_iter()
            .map(|price| PriceResponse {
                currency_code: price.currency_code,
                amount: price.amount,
                compare_at_amount: price.compare_at_amount,
                on_sale: price
                    .compare_at_amount
                    .map(|c| c > price.amount)
                    .unwrap_or(false),
            })
            .collect();

        let axis_values = axis_values_by_variant
            .remove(&variant_id)
            .unwrap_or_default();
        let title = variant_display_title(
            &translations,
            &axis_values,
            PLATFORM_FALLBACK_LOCALE,
            PLATFORM_FALLBACK_LOCALE,
        );
        let available_inventory = resolve_variant_inventory_quantity(
            variant.id,
            variant.inventory_quantity,
            &available_inventory_by_variant,
        );

        Ok(VariantResponse {
            id: variant.id,
            revision: variant.revision.to_string(),
            product_id: variant.product_id,
            image_id: variant.image_id,
            sku: variant.sku,
            barcode: variant.barcode,
            shipping_profile_slug: variant.shipping_profile_slug,
            title,
            translations: translations
                .into_iter()
                .map(|translation| VariantTranslationResponse {
                    locale: translation.locale,
                    title: translation.title,
                })
                .collect(),
            combination_identity: variant.combination_identity,
            axis_values,
            prices: price_responses,
            inventory_quantity: available_inventory,
            inventory_policy: variant.inventory_policy.clone(),
            in_stock: available_inventory > 0
                || inventory_policy_allows_backorder(&variant.inventory_policy),
            weight: variant.weight,
            weight_unit: variant.weight_unit,
            position: variant.position,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image_translation(
        image_id: Uuid,
        locale: &str,
        alt_text: Option<&str>,
    ) -> entities::product_image_translation::Model {
        entities::product_image_translation::Model {
            id: Uuid::new_v4(),
            image_id,
            locale: locale.to_owned(),
            alt_text: alt_text.map(str::to_owned),
        }
    }

    #[test]
    fn catalog_price_snapshot_refuses_foreign_skus_and_duplicate_base_prices() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let price = CatalogBasePriceSnapshot {
            id: Uuid::from_u128(3),
            variant_id: first,
            currency_code: "USD".into(),
            amount: rust_decimal::Decimal::ONE,
            compare_at_amount: None,
        };
        assert!(validate_catalog_price_snapshot_scope(&[first], &[]).is_ok());
        assert!(
            validate_catalog_price_snapshot_scope(&[first], std::slice::from_ref(&price)).is_ok()
        );
        assert!(matches!(
            validate_catalog_price_snapshot_scope(&[second], std::slice::from_ref(&price)),
            Err(CommerceError::Core(CoreError::Internal(_)))
        ));
        assert!(
            validate_catalog_price_snapshot_scope(&[first], &[price.clone(), price.clone()])
                .is_err()
        );
        let mut duplicate_currency = price.clone();
        duplicate_currency.id = Uuid::from_u128(4);
        duplicate_currency.currency_code = "usd".into();
        assert!(
            validate_catalog_price_snapshot_scope(&[first], &[price.clone(), duplicate_currency])
                .is_err()
        );
        let mut other_sku = price.clone();
        other_sku.id = Uuid::from_u128(5);
        other_sku.variant_id = second;
        assert!(
            validate_catalog_price_snapshot_scope(&[first, second], &[price, other_sku]).is_ok()
        );
    }

    fn search_variant(
        variant_id: Uuid,
        allows_backorder: bool,
    ) -> crate::ProductSearchVariantAxisFacts {
        crate::ProductSearchVariantAxisFacts {
            variant_id,
            source_version: 1,
            axis_values: Vec::new(),
            allows_backorder,
        }
    }

    #[test]
    fn search_commerce_projects_channel_availability_without_exposing_counts() {
        let first = Uuid::from_u128(1);
        let second = Uuid::from_u128(2);
        let third = Uuid::from_u128(3);
        let fourth = Uuid::from_u128(4);
        let fifth = Uuid::from_u128(5);
        let price = |id, variant_id, currency: &str, amount| CatalogBasePriceSnapshot {
            id: Uuid::from_u128(id),
            variant_id,
            currency_code: currency.into(),
            amount: rust_decimal::Decimal::new(amount, 2),
            compare_at_amount: None,
        };
        let variants = [
            search_variant(first, false),
            search_variant(second, true),
            search_variant(third, false),
            search_variant(fourth, false),
            search_variant(fifth, true),
        ];
        let result = assemble_search_variant_commerce(
            &variants,
            vec![
                price(6, first, "USD", 123),
                price(7, first, "EUR", 456),
                price(8, second, "USD", 789),
            ],
            HashMap::from([(first, -2), (second, 0), (fourth, 3)]),
        )
        .unwrap();
        assert_eq!(result[0].variant_id, first);
        assert_eq!(result[0].channel_base_prices[0].currency_code, "EUR");
        assert_eq!(
            result[0].channel_base_prices[1].amount,
            rust_decimal::Decimal::new(123, 2)
        );
        assert!(result[0].channel_stock_proven);
        assert!(!result[0].has_channel_stock);
        assert!(!result[0].allows_backorder);
        assert!(!result[0].available_to_order);
        assert_eq!(result[1].channel_base_prices.len(), 1);
        assert!(result[1].channel_stock_proven);
        assert!(!result[1].has_channel_stock);
        assert!(result[1].allows_backorder);
        assert!(result[1].available_to_order);
        assert!(!result[2].channel_stock_proven);
        assert!(!result[2].has_channel_stock);
        assert!(!result[2].available_to_order);
        assert!(result[3].channel_stock_proven);
        assert!(result[3].has_channel_stock);
        assert!(result[3].available_to_order);
        assert!(!result[4].channel_stock_proven);
        assert!(result[4].allows_backorder);
        assert!(result[4].available_to_order);
    }

    #[test]
    fn search_commerce_refuses_foreign_or_invalid_owner_facts() {
        let variant = Uuid::from_u128(1);
        let foreign = Uuid::from_u128(2);
        let price = CatalogBasePriceSnapshot {
            id: Uuid::from_u128(3),
            variant_id: variant,
            currency_code: "USD".into(),
            amount: rust_decimal::Decimal::ONE,
            compare_at_amount: None,
        };
        let one = [search_variant(variant, false)];
        let foreign_variant = [search_variant(foreign, false)];
        let duplicate = [
            search_variant(variant, false),
            search_variant(variant, true),
        ];
        assert!(
            assemble_search_variant_commerce(&one, vec![], HashMap::from([(foreign, 1)])).is_err()
        );
        assert!(
            assemble_search_variant_commerce(&foreign_variant, vec![price.clone()], HashMap::new())
                .is_err()
        );
        assert!(assemble_search_variant_commerce(&duplicate, vec![], HashMap::new()).is_err());
        assert!(
            assemble_search_variant_commerce(
                &one,
                vec![price.clone(), price.clone()],
                HashMap::new()
            )
            .is_err()
        );
        let mut invalid = price.clone();
        invalid.currency_code = "usd".into();
        assert!(assemble_search_variant_commerce(&one, vec![invalid], HashMap::new()).is_err());
        let mut invalid = price.clone();
        invalid.amount = rust_decimal::Decimal::new(1, 3);
        assert!(assemble_search_variant_commerce(&one, vec![invalid], HashMap::new()).is_err());
        let mut invalid = price;
        invalid.amount = rust_decimal::Decimal::new(-1, 0);
        assert!(assemble_search_variant_commerce(&one, vec![invalid], HashMap::new()).is_err());
    }

    #[test]
    fn legacy_inventory_is_used_only_when_inventory_has_no_item_identity() {
        let variant_id = Uuid::new_v4();
        let missing_inventory = HashMap::new();
        assert_eq!(
            resolve_variant_inventory_quantity(variant_id, 7, &missing_inventory),
            7,
        );

        let authoritative_zero = HashMap::from([(variant_id, 0)]);
        assert_eq!(
            resolve_variant_inventory_quantity(variant_id, 7, &authoritative_zero),
            0,
        );

        let authoritative_stock = HashMap::from([(variant_id, 12)]);
        assert_eq!(
            resolve_variant_inventory_quantity(variant_id, 7, &authoritative_stock),
            12,
        );
    }

    #[test]
    fn backorder_policy_is_case_insensitive_and_trimmed_in_catalog_projection() {
        assert!(inventory_policy_allows_backorder("continue"));
        assert!(inventory_policy_allows_backorder(" CONTINUE "));
        assert!(inventory_policy_allows_backorder("Continue"));
        assert!(!inventory_policy_allows_backorder("deny"));
    }

    #[test]
    fn image_alt_text_prefers_requested_locale_then_fallback() {
        let image_id = Uuid::new_v4();
        let translations = vec![
            image_translation(image_id, "en", Some("English alt")),
            image_translation(image_id, "fr", Some("Texte alternatif")),
        ];

        assert_eq!(
            resolve_image_alt_text(&translations, "fr", Some("en")).as_deref(),
            Some("Texte alternatif")
        );
        assert_eq!(
            resolve_image_alt_text(&translations, "de", Some("en")).as_deref(),
            Some("English alt")
        );
        assert_eq!(
            resolve_image_alt_text(&translations, "de", None).as_deref(),
            Some("English alt")
        );
    }

    #[test]
    fn image_alt_text_uses_lexical_locale_when_both_preferences_are_missing() {
        let image_id = Uuid::new_v4();
        let later = image_translation(image_id, "sv", Some("Later"));
        let first = image_translation(image_id, "de", Some("First"));
        for translations in [[later.clone(), first.clone()], [first, later]] {
            assert_eq!(
                resolve_image_alt_text(&translations, "fi", Some("en")).as_deref(),
                Some("First")
            );
        }
    }

    #[test]
    fn image_alt_text_preserves_explicit_null_for_requested_locale() {
        let image_id = Uuid::new_v4();
        let translations = vec![
            image_translation(image_id, "en", Some("English alt")),
            image_translation(image_id, "fr", None),
        ];

        assert_eq!(
            resolve_image_alt_text(&translations, "fr", Some("en")),
            None
        );
    }
    async fn variant_projection_db() -> sea_orm::DatabaseConnection {
        let db = sea_orm::Database::connect("sqlite::memory:")
            .await
            .expect("sqlite in-memory db");
        db.execute_raw(sea_orm::Statement::from_string(
            sea_orm::DatabaseBackend::Sqlite,
            r#"
            CREATE TABLE product_variants (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                product_id TEXT NOT NULL,
                sku TEXT,
                position INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE product_variant_axes (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                product_id TEXT NOT NULL,
                attribute_id TEXT NOT NULL,
                position INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE product_variant_attribute_values (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                variant_id TEXT NOT NULL,
                attribute_id TEXT NOT NULL,
                detached_at TEXT,
                created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE product_variant_attribute_value_options (
                tenant_id TEXT NOT NULL,
                value_id TEXT NOT NULL,
                option_id TEXT NOT NULL,
                PRIMARY KEY (value_id, option_id)
            );
            CREATE TABLE product_variant_axis_values (
                tenant_id TEXT NOT NULL,
                axis_id TEXT NOT NULL,
                option_id TEXT NOT NULL,
                PRIMARY KEY (axis_id, option_id)
            );
            CREATE TABLE product_attributes (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                code TEXT NOT NULL,
                value_type TEXT NOT NULL DEFAULT 'select',
                scope TEXT NOT NULL DEFAULT 'variant',
                archived_at TEXT
            );
            CREATE TABLE product_attribute_options (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                attribute_id TEXT NOT NULL,
                code TEXT NOT NULL,
                archived_at TEXT
            );
            CREATE TABLE product_attribute_option_translations (
                id TEXT PRIMARY KEY,
                option_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                label TEXT NOT NULL
            );
            "#
            .to_string(),
        ))
        .await
        .expect("create variant projection tables");
        db
    }

    async fn seed_variant_projection_fixture(
        db: &sea_orm::DatabaseConnection,
    ) -> (Uuid, Uuid, Uuid) {
        let tenant_id = Uuid::new_v4();
        let product_id = Uuid::new_v4();
        let variant_id = Uuid::new_v4();
        let size_attribute = Uuid::new_v4();
        let color_attribute = Uuid::new_v4();
        let size_axis = Uuid::new_v4();
        let color_axis = Uuid::new_v4();
        let medium_option = Uuid::new_v4();
        let red_option = Uuid::new_v4();
        let size_value = Uuid::new_v4();
        let color_value = Uuid::new_v4();

        let backend = sea_orm::DatabaseBackend::Sqlite;
        for (sql, values) in [
            (
                "INSERT INTO product_variants (id, tenant_id, product_id) VALUES (?, ?, ?)",
                vec![variant_id.into(), tenant_id.into(), product_id.into()],
            ),
            (
                "INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position) VALUES (?, ?, ?, ?, ?)",
                vec![
                    color_axis.into(),
                    tenant_id.into(),
                    product_id.into(),
                    color_attribute.into(),
                    1_i32.into(),
                ],
            ),
            (
                "INSERT INTO product_variant_axes (id, tenant_id, product_id, attribute_id, position) VALUES (?, ?, ?, ?, ?)",
                vec![
                    size_axis.into(),
                    tenant_id.into(),
                    product_id.into(),
                    size_attribute.into(),
                    0_i32.into(),
                ],
            ),
            (
                "INSERT INTO product_attributes (id, tenant_id, code) VALUES (?, ?, ?)",
                vec![size_attribute.into(), tenant_id.into(), "size".into()],
            ),
            (
                "INSERT INTO product_attributes (id, tenant_id, code) VALUES (?, ?, ?)",
                vec![color_attribute.into(), tenant_id.into(), "color".into()],
            ),
            (
                "INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code) VALUES (?, ?, ?, ?)",
                vec![
                    medium_option.into(),
                    tenant_id.into(),
                    size_attribute.into(),
                    "m".into(),
                ],
            ),
            (
                "INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code) VALUES (?, ?, ?, ?)",
                vec![
                    red_option.into(),
                    tenant_id.into(),
                    color_attribute.into(),
                    "red".into(),
                ],
            ),
            (
                "INSERT INTO product_variant_axis_values (tenant_id, axis_id, option_id) VALUES (?, ?, ?)",
                vec![tenant_id.into(), size_axis.into(), medium_option.into()],
            ),
            (
                "INSERT INTO product_variant_axis_values (tenant_id, axis_id, option_id) VALUES (?, ?, ?)",
                vec![tenant_id.into(), color_axis.into(), red_option.into()],
            ),
            (
                "INSERT INTO product_attribute_option_translations (id, option_id, locale, label) VALUES (?, ?, ?, ?)",
                vec![
                    Uuid::new_v4().into(),
                    medium_option.into(),
                    "en".into(),
                    "M".into(),
                ],
            ),
            (
                "INSERT INTO product_attribute_option_translations (id, option_id, locale, label) VALUES (?, ?, ?, ?)",
                vec![
                    Uuid::new_v4().into(),
                    red_option.into(),
                    "en".into(),
                    "Red".into(),
                ],
            ),
            (
                "INSERT INTO product_attribute_option_translations (id, option_id, locale, label) VALUES (?, ?, ?, ?)",
                vec![
                    Uuid::new_v4().into(),
                    red_option.into(),
                    "ru".into(),
                    "Красный".into(),
                ],
            ),
            (
                "INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES (?, ?, ?, ?)",
                vec![
                    color_value.into(),
                    tenant_id.into(),
                    variant_id.into(),
                    color_attribute.into(),
                ],
            ),
            (
                "INSERT INTO product_variant_attribute_values (id, tenant_id, variant_id, attribute_id) VALUES (?, ?, ?, ?)",
                vec![
                    size_value.into(),
                    tenant_id.into(),
                    variant_id.into(),
                    size_attribute.into(),
                ],
            ),
            (
                "INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES (?, ?, ?)",
                vec![tenant_id.into(), color_value.into(), red_option.into()],
            ),
            (
                "INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id) VALUES (?, ?, ?)",
                vec![tenant_id.into(), size_value.into(), medium_option.into()],
            ),
        ] {
            db.execute_raw(sea_orm::Statement::from_sql_and_values(
                backend, sql, values,
            ))
            .await
            .expect("seed fixture row");
        }

        (tenant_id, product_id, variant_id)
    }

    #[tokio::test]
    async fn display_titles_order_parts_by_axis_position_and_localize() {
        let db = variant_projection_db().await;
        let (tenant_id, product_id, variant_id) = seed_variant_projection_fixture(&db).await;

        let titles =
            load_variant_display_titles(&db, tenant_id, product_id, &[variant_id], "ru", "en")
                .await
                .expect("load ru titles");
        assert_eq!(
            titles.get(&variant_id).map(String::as_str),
            Some("M / Красный"),
            "parts follow axis positions, labels resolve in the requested locale"
        );

        let titles =
            load_variant_display_titles(&db, tenant_id, product_id, &[variant_id], "de", "en")
                .await
                .expect("load de titles with en fallback");
        assert_eq!(
            titles.get(&variant_id).map(String::as_str),
            Some("M / Red"),
            "labels resolve through the fallback locale"
        );
    }

    #[tokio::test]
    async fn axis_order_refresh_advances_seeded_titles_without_overwriting_authored_locales() {
        use super::super::commands::VariantAutoTitleSnapshot;
        use sea_orm::TransactionTrait;

        let db = variant_projection_db().await;
        let (tenant_id, product_id, variant_id) = seed_variant_projection_fixture(&db).await;
        let backend = sea_orm::DatabaseBackend::Sqlite;
        db.execute_raw(Statement::from_string(
            backend,
            "CREATE TABLE product_translations (tenant_id TEXT, product_id TEXT, locale TEXT);
             CREATE TABLE product_variant_translations (id TEXT PRIMARY KEY, variant_id TEXT, locale TEXT, title TEXT);",
        ))
        .await
        .unwrap();
        for locale in ["en", "de"] {
            db.execute_raw(Statement::from_sql_and_values(
                backend,
                "INSERT INTO product_translations (tenant_id, product_id, locale) VALUES (?, ?, ?)",
                [tenant_id.into(), product_id.into(), locale.into()],
            ))
            .await
            .unwrap();
        }
        for (locale, title) in [
            ("en", "M / Red"),
            ("ru", "Авторское название"),
            ("fr", "M / Red"),
        ] {
            entities::variant_translation::ActiveModel {
                id: Set(Uuid::new_v4()),
                variant_id: Set(variant_id),
                locale: Set(locale.to_owned()),
                title: Set(Some(title.to_owned())),
            }
            .insert(&db)
            .await
            .unwrap();
        }
        let txn = db.begin().await.unwrap();
        let titles = VariantAutoTitleSnapshot::capture(&txn, tenant_id, product_id, &[variant_id])
            .await
            .unwrap();
        txn.execute_raw(Statement::from_string(
            backend,
            "UPDATE product_variant_axes SET position = 1 - position",
        ))
        .await
        .unwrap();
        titles.refresh(&txn, tenant_id, product_id).await.unwrap();
        txn.commit().await.unwrap();

        let saved = entities::variant_translation::Entity::find()
            .filter(entities::variant_translation::Column::VariantId.eq(variant_id))
            .all(&db)
            .await
            .unwrap()
            .into_iter()
            .map(|row| (row.locale, row.title))
            .collect::<HashMap<_, _>>();
        assert_eq!(saved.len(), 4);
        assert_eq!(saved["en"].as_deref(), Some("Red / M"));
        assert_eq!(saved["fr"].as_deref(), Some("Red / M"));
        assert_eq!(saved["de"].as_deref(), Some("Red / M"));
        assert_eq!(saved["ru"].as_deref(), Some("Авторское название"));
    }

    #[tokio::test]
    async fn display_titles_fall_back_to_option_codes_and_default() {
        let db = variant_projection_db().await;
        let (tenant_id, product_id, variant_id) = seed_variant_projection_fixture(&db).await;
        let unassigned_variant = Uuid::new_v4();

        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "INSERT INTO product_variants (id, tenant_id, product_id) VALUES (?, ?, ?)",
            vec![
                unassigned_variant.into(),
                tenant_id.into(),
                product_id.into(),
            ],
        ))
        .await
        .expect("insert unassigned variant");
        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "DELETE FROM product_attribute_option_translations",
            vec![],
        ))
        .await
        .expect("remove option translations");

        let titles = load_variant_display_titles(
            &db,
            tenant_id,
            product_id,
            &[variant_id, unassigned_variant],
            "en",
            "en",
        )
        .await
        .expect("load titles without translations");
        assert_eq!(
            titles.get(&variant_id).map(String::as_str),
            Some("m / red"),
            "dictionary codes back the labels when no locale resolves"
        );
        assert!(
            !titles.contains_key(&unassigned_variant),
            "a variant without assignments yields no parts; callers title it Default"
        );
    }

    #[tokio::test]
    async fn axis_values_resolve_labels_and_codes_with_fallback() {
        let db = variant_projection_db().await;
        let (tenant_id, _product_id, variant_id) = seed_variant_projection_fixture(&db).await;

        let values = load_variant_axis_values(&db, tenant_id, &[variant_id], "ru", "en", false)
            .await
            .expect("load axis values");
        let mut values = values.get(&variant_id).cloned().unwrap_or_default();
        values.sort_by_key(|value| value.attribute_id);

        assert_eq!(values.len(), 2);
        assert!(values.iter().any(|value| {
            value.code.as_deref() == Some("color") && value.label.as_deref() == Some("Красный")
        }));
        assert!(values.iter().any(|value| {
            value.code.as_deref() == Some("size") && value.label.as_deref() == Some("M")
        }));

        let values = load_variant_axis_values(&db, tenant_id, &[variant_id], "de", "en", false)
            .await
            .expect("load axis values with fallback");
        assert!(
            values
                .get(&variant_id)
                .is_some_and(|values| values.iter().all(|value| value
                    .label
                    .as_deref()
                    .is_some_and(|label| label == "Red" || label == "M"))),
            "labels resolve through the fallback locale"
        );
    }

    #[tokio::test]
    async fn axis_projection_excludes_invalid_or_unused_dictionary_pairs() {
        let db = variant_projection_db().await;
        let (tenant_id, _product_id, variant_id) = seed_variant_projection_fixture(&db).await;
        let backend = sea_orm::DatabaseBackend::Sqlite;
        // A permitted but unassigned choice cannot appear in the canonical projection.
        db.execute_raw(Statement::from_string(
            backend,
            "INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code)
             SELECT '00000000-0000-0000-0000-000000000099', tenant_id, attribute_id, 'green'
             FROM product_attribute_options WHERE code = 'red';
             INSERT INTO product_variant_axis_values (tenant_id, axis_id, option_id)
             SELECT axis.tenant_id, axis.id, '00000000-0000-0000-0000-000000000099'
             FROM product_variant_axes axis JOIN product_attributes a ON a.id = axis.attribute_id
             WHERE a.code = 'color';"
                .to_owned(),
        ))
        .await
        .unwrap();
        let values = load_variant_axis_values(&db, tenant_id, &[variant_id], "en", "en", true)
            .await
            .unwrap();
        assert_eq!(values[&variant_id].len(), 2);
        assert!(
            !values[&variant_id]
                .iter()
                .any(|value| value.label.as_deref() == Some("green"))
        );

        // Even in the portable fixture without production constraints, two
        // simultaneous choices of a select axis must not become alternatives.
        db.execute_raw(Statement::from_string(backend,
            "INSERT INTO product_variant_attribute_value_options (tenant_id, value_id, option_id)
             SELECT v.tenant_id, v.id, '00000000-0000-0000-0000-000000000099'
             FROM product_variant_attribute_values v JOIN product_attributes a ON a.id = v.attribute_id
             WHERE a.code = 'color';".to_owned(),
        )).await.unwrap();
        let values = load_variant_axis_values(&db, tenant_id, &[variant_id], "en", "en", true)
            .await
            .unwrap();
        assert_eq!(values[&variant_id].len(), 1);
        assert_eq!(values[&variant_id][0].code.as_deref(), Some("size"));

        // A surviving value whose option is archived is not a valid axis pair.
        db.execute_raw(Statement::from_string(
            backend,
            "UPDATE product_attribute_options SET archived_at = 'archived' WHERE code = 'm'"
                .to_owned(),
        ))
        .await
        .unwrap();
        let values = load_variant_axis_values(&db, tenant_id, &[variant_id], "en", "en", true)
            .await
            .unwrap();
        assert!(values.get(&variant_id).is_none_or(Vec::is_empty));
    }

    #[tokio::test]
    async fn axis_values_exclude_detached_assignments() {
        let db = variant_projection_db().await;
        let (tenant_id, _product_id, variant_id) = seed_variant_projection_fixture(&db).await;

        db.execute_raw(sea_orm::Statement::from_sql_and_values(
            sea_orm::DatabaseBackend::Sqlite,
            "UPDATE product_variant_attribute_values SET detached_at = ? WHERE tenant_id = ? AND variant_id = ?",
            vec!["detached".into(), tenant_id.into(), variant_id.into()],
        ))
        .await
        .expect("detach assignments");

        let values = load_variant_axis_values(&db, tenant_id, &[variant_id], "en", "en", false)
            .await
            .expect("load axis values");
        assert!(
            values
                .get(&variant_id)
                .is_none_or(|values| values.is_empty()),
            "detached assignments never surface"
        );
    }
}

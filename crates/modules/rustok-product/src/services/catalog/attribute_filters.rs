use rustok_search_ports::embedded::{
    MAX_PRODUCT_AXIS_FACET_OPTIONS, MAX_PRODUCT_AXIS_FACETS, MAX_PRODUCT_AXIS_READ_PRODUCTS,
    MAX_PRODUCT_AXIS_READ_VARIANTS, ProductAxisFacetAdmission, ProductAxisReadAdmission,
    ProductAxisReadScope, ProductAxisWitness,
};
use sea_orm::{Condition, ConnectionTrait, DbBackend, FromQueryResult, Statement, sea_query::Expr};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

use crate::error::{CommerceError, CommerceResult};
use crate::services::catalog_attribute_terms::{
    ProductAttributeFilterValue, parse_product_attribute_filter_value,
};
use crate::services::catalog_schema::AttributeValueType;

use super::ProductAttributeFilter;
use super::helpers::sql_placeholder;
use super::types::{group_product_attribute_filters, validate_product_attribute_filters};

#[derive(Debug, FromQueryResult)]
struct CatalogAttributeFilterDefinitionRow {
    id: Uuid,
    code: String,
    value_type: String,
    is_localized: bool,
}

/// Resolves the list-query attribute selection into one condition per attribute.
///
/// The returned conditions are AND-ed by every caller, so the shape is: several values of one
/// attribute are an OR *inside* one condition, several attributes are an AND between conditions.
/// That mirrors the panel vocabulary (`color=red;size=m` selects any red product with size m) and the
/// term grammar used by the index shadow.
pub(super) async fn load_catalog_attribute_filter_conditions(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    locale: &str,
    fallback_locale: &str,
    filters: &[ProductAttributeFilter],
) -> CommerceResult<Vec<Condition>> {
    validate_product_attribute_filters(filters)?;
    let selections = group_product_attribute_filters(filters);
    if selections.is_empty() {
        return Ok(Vec::new());
    }

    let backend = db.get_database_backend();
    let mut values = vec![tenant_id.into()];
    let placeholders = selections
        .iter()
        .map(|selection| {
            values.push(selection.code.to_ascii_lowercase().into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let tenant_placeholder = sql_placeholder(backend, 1);
    let definitions =
        CatalogAttributeFilterDefinitionRow::find_by_statement(Statement::from_sql_and_values(
            backend,
            format!(
                r#"
                SELECT id, code, value_type, is_localized
                FROM product_attributes
                WHERE tenant_id = {tenant_placeholder}
                  AND archived_at IS NULL
                  AND is_filterable = TRUE
                  AND scope IN ('product', 'both')
                  AND LOWER(code) IN ({placeholders})
                "#
            ),
            values,
        ))
        .all(db)
        .await?
        .into_iter()
        .map(|definition| (definition.code.to_ascii_lowercase(), definition))
        .collect::<HashMap<_, _>>();

    let mut conditions = Vec::with_capacity(selections.len());
    for selection in &selections {
        let definition = definitions
            .get(&selection.code.to_ascii_lowercase())
            .ok_or_else(|| {
                CommerceError::Validation(format!(
                    "attribute {} is not available as a product filter",
                    selection.code
                ))
            })?;
        let value_type =
            AttributeValueType::from_storage(definition.value_type.as_str()).map_err(|_| {
                CommerceError::Validation(format!(
                    "attribute {} has an unsupported stored value type",
                    definition.code
                ))
            })?;
        if !value_type.is_attribute_filterable() {
            return Err(CommerceError::Validation(format!(
                "attribute {} uses {} and cannot be used in attribute_filters",
                definition.code,
                value_type.as_str()
            )));
        }

        // `Condition::any()` is the OR of every selected value of this attribute; a single selected
        // value stays a single branch, so the previous one-value behavior is unchanged.
        let mut attribute_condition = Condition::any();
        for raw_value in &selection.values {
            attribute_condition = attribute_condition.add(build_attribute_filter_condition(
                backend,
                tenant_id,
                definition,
                value_type,
                raw_value.as_str(),
                locale,
                fallback_locale,
            )?);
        }
        conditions.push(attribute_condition);
    }
    Ok(conditions)
}

const CATALOG_AXIS_ATTRIBUTE_SQL: &str = "a.archived_at IS NULL AND a.is_filterable = TRUE
    AND a.value_type = 'select' AND a.scope IN ('variant', 'both')";

/// Resolve the entire axis selection against the canonical tenant dictionary.
/// Structural validation already happened in the published selection type; neither
/// an unknown option nor an option of another attribute is a legitimate zero match.
pub(super) async fn admit_catalog_axis_selection(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    selection: &rustok_product_ports::ProductVariantAxisSelection,
) -> CommerceResult<()> {
    if selection.is_empty() {
        return Ok(());
    }
    let backend = db.get_database_backend();
    let mut values = vec![tenant_id.into()];
    let mut predicates = Vec::with_capacity(selection.pairs().len());
    for pair in selection.pairs() {
        values.push(pair.attribute_id.into());
        let attribute = sql_placeholder(backend, values.len());
        values.push(pair.option_id.into());
        let option = sql_placeholder(backend, values.len());
        predicates.push(format!("(a.id = {attribute} AND o.id = {option})"));
    }
    let rows = CatalogAxisDictionaryPair::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            "SELECT a.id AS attribute_id, o.id AS option_id
             FROM product_attributes a
             JOIN product_attribute_options o
               ON o.tenant_id = a.tenant_id AND o.attribute_id = a.id
             WHERE a.tenant_id = {tenant} AND {CATALOG_AXIS_ATTRIBUTE_SQL}
               AND o.archived_at IS NULL
               AND ({pairs}) LIMIT {limit}",
            tenant = sql_placeholder(backend, 1),
            pairs = predicates.join(" OR "),
            limit = selection.pairs().len() + 1,
        ),
        values,
    ))
    .all(db)
    .await?;
    let admitted = rows
        .iter()
        .map(|row| (row.attribute_id, row.option_id))
        .collect::<std::collections::HashSet<_>>();
    if rows.len() != selection.pairs().len()
        || selection
            .pairs()
            .iter()
            .any(|pair| !admitted.contains(&(pair.attribute_id, pair.option_id)))
    {
        return Err(CommerceError::Validation(
            "variant axis selection contains an unavailable attribute or option".into(),
        ));
    }
    Ok(())
}

impl super::CatalogService {
    /// Resolve current dictionary and effective-category admission in the caller's
    /// Product read transaction. This is not a cacheable authorization token.
    /// Index composition must establish the same owner snapshot for execution.
    /// None means no axis filter; Some(empty) means a valid selection has no
    /// eligible categories. Never fall back from the selected Taxonomy capability.
    pub async fn resolve_catalog_axis_categories_in(
        &self,
        db: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
    ) -> CommerceResult<Option<Vec<Uuid>>> {
        if selection.is_empty() {
            return Ok(None);
        }
        let admission = self
            .load_catalog_axis_admission_in(db, tenant_id, selection)
            .await?;
        let attributes = selection
            .pairs()
            .iter()
            .map(|pair| pair.attribute_id)
            .collect::<Vec<_>>();
        Ok(Some(admission.categories_for_attributes(&attributes)))
    }

    /// Admit requested ranked facets from the current dictionary and effective
    /// category forms. The result is scoped to the caller's read snapshot.
    pub async fn resolve_search_axis_admission_in(
        &self,
        db: &sea_orm::DatabaseTransaction,
        scope: &ProductAxisReadScope,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
        facet_axes: &[Uuid],
    ) -> CommerceResult<ProductAxisReadAdmission> {
        self.resolve_scoped_search_axis_admission_in(db, scope, selection, facet_axes, None)
            .await
    }

    /// Named scope counterpart for an embedded caller that has already admitted Channel.
    pub async fn resolve_scoped_search_axis_admission_in(
        &self,
        db: &sea_orm::DatabaseTransaction,
        scope: &ProductAxisReadScope,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
        facet_axes: &[Uuid],
        channel: Option<&str>,
    ) -> CommerceResult<ProductAxisReadAdmission> {
        let tenant_id = scope.tenant_id;
        if tenant_id.is_nil()
            || facet_axes.len() > MAX_PRODUCT_AXIS_FACETS
            || facet_axes.iter().any(Uuid::is_nil)
        {
            return Err(CommerceError::Validation(
                "Invalid ranked Product axis facets".into(),
            ));
        }
        let mut products = self
            .read_search_axis_witnesses_in(db, scope, channel)
            .await?;
        if facet_axes.is_empty() && selection.is_empty() {
            return Ok(ProductAxisReadAdmission {
                products,
                ..Default::default()
            });
        }

        let requested: BTreeSet<_> = facet_axes.iter().copied().collect();
        let policies = self
            .load_catalog_axis_admission_in(db, tenant_id, selection)
            .await?;
        let mut options = if requested.is_empty() {
            BTreeMap::new()
        } else {
            load_search_axis_facet_options(db, tenant_id, &requested).await?
        };
        let relevant_axes: BTreeSet<_> = requested
            .iter()
            .copied()
            .chain(selection.pairs().iter().map(|pair| pair.attribute_id))
            .collect();
        for witness in products.values_mut() {
            if let Some(category) = witness.category_id {
                witness.eligible_axes = relevant_axes
                    .iter()
                    .copied()
                    .filter(|axis| policies.allows_attribute(category, *axis))
                    .collect();
            }
        }
        load_search_axis_assignments(db, tenant_id, &mut products, &relevant_axes).await?;
        let selected: Vec<_> = selection
            .pairs()
            .iter()
            .map(|pair| pair.attribute_id)
            .collect();
        let mut result = ProductAxisReadAdmission {
            products,
            categories: if selected.is_empty() {
                Vec::new()
            } else {
                policies.categories_for_attributes(&selected)
            },
            facets: BTreeMap::new(),
        };
        for attribute in requested {
            // Removing the bucket's choices does not remove the requirement
            // that this category allows the bucket axis itself.
            let required: Vec<_> = selected
                .iter()
                .copied()
                .filter(|id| *id != attribute)
                .chain([attribute])
                .collect();
            result.facets.insert(
                attribute,
                ProductAxisFacetAdmission {
                    categories: policies.categories_for_attributes(&required),
                    options: options.remove(&attribute).ok_or_else(|| {
                        CommerceError::Validation(
                            "ranked facet contains an unavailable Product axis".into(),
                        )
                    })?,
                },
            );
        }
        Ok(result)
    }

    /// Check current Product eligibility and complete variant revisions for a
    /// bounded caller-authorized cohort. A named channel must have been admitted
    /// by the composing Channel owner; this checks Product's live allowlist only.
    pub async fn read_search_axis_witnesses_in(
        &self,
        db: &sea_orm::DatabaseTransaction,
        scope: &ProductAxisReadScope,
        channel: Option<&str>,
    ) -> CommerceResult<BTreeMap<Uuid, ProductAxisWitness>> {
        if scope.tenant_id.is_nil()
            || scope.products.len() > MAX_PRODUCT_AXIS_READ_PRODUCTS
            || scope.products.iter().any(Uuid::is_nil)
            || rustok_api::normalize_locale_tag(&scope.locale).as_deref()
                != Some(scope.locale.as_str())
            || db.get_database_backend() != DbBackend::Postgres
        {
            return Err(CommerceError::Validation(
                "Invalid Product axis witness scope".into(),
            ));
        }
        let channel = channel
            .map(crate::index_channel_visibility::canonical_channel_slug)
            .transpose()
            .map_err(|_| {
                CommerceError::Validation("Invalid Product axis witness channel".into())
            })?;
        if scope.products.is_empty() {
            return Ok(BTreeMap::new());
        }
        let product_ids = serde_json::json!(scope.products);
        let visible = SearchAxisRootWitness::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT p.id, p.primary_category_id, p.metadata, p.published_at, p.updated_at
             FROM products p JOIN product_translations t
               ON t.tenant_id = p.tenant_id AND t.product_id = p.id AND t.locale = $2
             WHERE p.tenant_id = $1 AND p.status = 'active' AND p.published_at IS NOT NULL
               AND p.id IN (SELECT value::uuid FROM jsonb_array_elements_text($3::jsonb))",
            [
                scope.tenant_id.into(),
                scope.locale.clone().into(),
                product_ids.into(),
            ],
        ))
        .all(db)
        .await?;
        let mut witnesses: BTreeMap<_, _> = visible
            .into_iter()
            .filter(|row| {
                super::helpers::is_metadata_visible_for_public_channel(
                    &row.metadata,
                    channel.as_deref(),
                )
            })
            .map(|row| {
                (
                    row.id,
                    ProductAxisWitness {
                        category_id: row.primary_category_id,
                        published_at: row.published_at,
                        updated_at: row.updated_at,
                        variants: BTreeMap::new(),
                        eligible_axes: Vec::new(),
                        assignments: BTreeMap::new(),
                    },
                )
            })
            .collect();
        if witnesses.is_empty() {
            return Ok(witnesses);
        }
        let ids: Vec<_> = witnesses.keys().copied().collect();
        let skus = SearchAxisSkuWitness::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT p.id AS product_id, v.id AS variant_id, v.index_revision
                 FROM products p
                 CROSS JOIN LATERAL (
                     SELECT id, index_revision FROM product_variants
                     WHERE tenant_id = $1 AND product_id = p.id
                     ORDER BY id LIMIT {}
                 ) v
                 WHERE p.tenant_id = $1
                   AND p.id IN (SELECT value::uuid FROM jsonb_array_elements_text($2::jsonb))",
                MAX_PRODUCT_AXIS_READ_VARIANTS + 1,
            ),
            [scope.tenant_id.into(), serde_json::json!(ids).into()],
        ))
        .all(db)
        .await?;
        for sku in skus {
            let witness = witnesses
                .get_mut(&sku.product_id)
                .ok_or_else(unsupported_sku_witness)?;
            let version = u64::try_from(sku.index_revision)
                .ok()
                .filter(|version| *version > 0)
                .ok_or_else(unsupported_sku_witness)?;
            if sku.variant_id.is_nil()
                || witness.variants.len() >= MAX_PRODUCT_AXIS_READ_VARIANTS
                || witness.variants.insert(sku.variant_id, version).is_some()
            {
                return Err(unsupported_sku_witness());
            }
        }
        if witnesses
            .values()
            .any(|witness| witness.variants.is_empty())
        {
            return Err(unsupported_sku_witness());
        }
        Ok(witnesses)
    }

    pub(super) async fn load_catalog_axis_admission_in(
        &self,
        db: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
    ) -> CommerceResult<crate::services::catalog_schema_service::policy::CatalogAxisCategoryAdmission>
    {
        if self.category_parents_port.is_some() || self.taxonomy_port.is_none() {
            return Err(rustok_core::error::Error::External(
                "Scoped variant axis selection requires transaction-bound Taxonomy schema admission".into(),
            ).into());
        }
        admit_catalog_axis_selection(db, tenant_id, selection).await?;
        let taxonomy = self.taxonomy();
        crate::ProductCatalogSchemaService::catalog_axis_category_admission_in(
            db,
            taxonomy.as_ref(),
            tenant_id,
        )
        .await
    }

    pub(super) async fn load_catalog_axis_conditions(
        &self,
        db: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
    ) -> CommerceResult<Option<Condition>> {
        let Some(categories) = self
            .resolve_catalog_axis_categories_in(db, tenant_id, selection)
            .await?
        else {
            return Ok(None);
        };
        let assignments =
            catalog_axis_assignment_condition(db.get_database_backend(), tenant_id, selection)
                .ok_or_else(|| {
                    CommerceError::Database(sea_orm::DbErr::Custom(
                        "Nonempty catalog axis admission lost its assignment predicate".into(),
                    ))
                })?;
        Ok(Some(
            assignments.add(catalog_axis_category_condition(categories)),
        ))
    }
}

pub(super) fn catalog_axis_category_condition(categories: Vec<Uuid>) -> Condition {
    use sea_orm::ColumnTrait;
    if categories.is_empty() {
        Condition::all().add(Expr::cust("1 = 0"))
    } else {
        Condition::all().add(crate::entities::product::Column::PrimaryCategoryId.is_in(categories))
    }
}

#[derive(FromQueryResult)]
struct CatalogAxisDictionaryPair {
    attribute_id: Uuid,
    option_id: Uuid,
}

#[derive(FromQueryResult)]
struct SearchAxisRootWitness {
    id: Uuid,
    primary_category_id: Option<Uuid>,
    metadata: serde_json::Value,
    published_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(FromQueryResult)]
struct SearchAxisSkuWitness {
    product_id: Uuid,
    variant_id: Uuid,
    index_revision: i64,
}

fn unsupported_sku_witness() -> CommerceError {
    rustok_core::Error::External("Product could not supply a complete bounded SKU witness".into())
        .into()
}

#[derive(FromQueryResult)]
struct SearchAxisAssignmentWitness {
    product_id: Uuid,
    variant_id: Uuid,
    attribute_id: Uuid,
    option_id: Uuid,
}

async fn load_search_axis_assignments(
    db: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    products: &mut BTreeMap<Uuid, ProductAxisWitness>,
    axes: &BTreeSet<Uuid>,
) -> CommerceResult<()> {
    const MAX_ASSIGNMENTS: usize = 32_768;
    let eligible_products: Vec<_> = products
        .iter()
        .filter(|(_, witness)| !witness.eligible_axes.is_empty())
        .map(|(&id, _)| id)
        .collect();
    if eligible_products.is_empty() || axes.is_empty() {
        return Ok(());
    }
    let rows = SearchAxisAssignmentWitness::find_by_statement(Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "SELECT pv.product_id, pvav.variant_id, pvav.attribute_id, pvao.option_id
             {assignments}
             WHERE pvav.tenant_id = $1
               AND pv.product_id IN (SELECT value::uuid FROM jsonb_array_elements_text($2::jsonb))
               AND pvav.attribute_id IN (SELECT value::uuid FROM jsonb_array_elements_text($3::jsonb))
             LIMIT {limit}",
            assignments = crate::index_projection::PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM,
            limit = MAX_ASSIGNMENTS + 1,
        ),
        [tenant_id.into(), serde_json::json!(eligible_products).into(), serde_json::json!(axes).into()],
    )).all(db).await?;
    if rows.len() > MAX_ASSIGNMENTS {
        return Err(unsupported_sku_witness());
    }
    for row in rows {
        let witness = products
            .get_mut(&row.product_id)
            .ok_or_else(unsupported_sku_witness)?;
        if witness
            .eligible_axes
            .binary_search(&row.attribute_id)
            .is_err()
        {
            continue;
        }
        if !witness.variants.contains_key(&row.variant_id)
            || row.option_id.is_nil()
            || witness
                .assignments
                .entry(row.variant_id)
                .or_default()
                .insert(row.attribute_id, row.option_id)
                .is_some()
        {
            return Err(unsupported_sku_witness());
        }
    }
    Ok(())
}

#[derive(FromQueryResult)]
struct CatalogAxisFacetOption {
    attribute_id: Uuid,
    option_id: Option<Uuid>,
}

async fn load_search_axis_facet_options(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    attributes: &BTreeSet<Uuid>,
) -> CommerceResult<BTreeMap<Uuid, Vec<Uuid>>> {
    let backend = db.get_database_backend();
    let params = (2..=attributes.len() + 1)
        .map(|index| sql_placeholder(backend, index))
        .collect::<Vec<_>>()
        .join(", ");
    let rows = CatalogAxisFacetOption::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            "SELECT a.id AS attribute_id, o.id AS option_id
             FROM product_attributes a
             LEFT JOIN product_attribute_options o ON o.tenant_id = a.tenant_id
               AND o.attribute_id = a.id AND o.archived_at IS NULL
             WHERE a.tenant_id = {tenant} AND {CATALOG_AXIS_ATTRIBUTE_SQL}
               AND a.id IN ({params}) ORDER BY a.id, o.id LIMIT {limit}",
            tenant = sql_placeholder(backend, 1),
            limit = MAX_PRODUCT_AXIS_FACET_OPTIONS + attributes.len() + 1,
        ),
        std::iter::once(tenant_id)
            .chain(attributes.iter().copied())
            .map(sea_orm::Value::from)
            .collect::<Vec<_>>(),
    ))
    .all(db)
    .await?;
    if rows.iter().filter(|row| row.option_id.is_some()).count() > MAX_PRODUCT_AXIS_FACET_OPTIONS {
        return Err(CommerceError::Validation(
            "Ranked Product facet dictionary exceeds its read budget".into(),
        ));
    }
    let mut options = BTreeMap::<Uuid, Vec<Uuid>>::new();
    for row in rows {
        let values = options.entry(row.attribute_id).or_default();
        if let Some(option) = row.option_id {
            values.push(option);
        }
    }
    Ok(options)
}

/// The assignment-only part of one Variant existential predicate. Every selected
/// axis is correlated to the SAME variant alias, and every match is backed by an
/// active actual EAV row, its allowed axis value and its dictionary ownership.
/// The list/facet caller must first admit dictionary selections, add effective
/// category schema and selected visibility/availability evidence, and run all
/// root predicates before count/order/page. This is not a standalone public query.
pub(super) fn catalog_axis_assignment_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    selection: &rustok_product_ports::ProductVariantAxisSelection,
) -> Option<Condition> {
    if selection.is_empty() {
        return None;
    }
    let mut values = vec![tenant_id.into()];
    let mut sql = String::from(
        "EXISTS (SELECT 1 FROM product_variants axis_variant
         WHERE axis_variant.tenant_id = {p1}
           AND axis_variant.tenant_id = products.tenant_id
           AND axis_variant.product_id = products.id",
    );
    append_axis_variant_predicates(&mut sql, &mut values, selection, None);
    sql.push(')');
    Some(custom_condition(backend, &sql, values))
}

/// The caller's FROM clause binds axis_variant and facet_selected. Match the
/// bucket and the remaining selected axes against the very same Variant.
pub(super) fn catalog_axis_bucket_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    selection: &rustok_product_ports::ProductVariantAxisSelection,
    facet_attribute: Uuid,
) -> Condition {
    let mut values = vec![tenant_id.into()];
    let mut sql = String::from("axis_variant.tenant_id = {p1}");
    append_axis_variant_predicates(&mut sql, &mut values, selection, Some(facet_attribute));
    custom_condition(backend, &sql, values)
}

fn append_axis_variant_predicates(
    sql: &mut String,
    values: &mut Vec<sea_orm::Value>,
    selection: &rustok_product_ports::ProductVariantAxisSelection,
    facet_attribute: Option<Uuid>,
) {
    for choices in selection
        .pairs()
        .chunk_by(|left, right| left.attribute_id == right.attribute_id)
    {
        values.push(choices[0].attribute_id.into());
        let attribute = format!("{{p{}}}", values.len());
        let mut options = Vec::with_capacity(choices.len());
        for choice in choices {
            values.push(choice.option_id.into());
            options.push(format!("{{p{}}}", values.len()));
        }
        let options = format!("pvao.option_id IN ({})", options.join(", "));
        append_axis_assignment_predicate(sql, &attribute, &options);
    }
    if let Some(attribute_id) = facet_attribute {
        values.push(attribute_id.into());
        let attribute = format!("{{p{}}}", values.len());
        append_axis_assignment_predicate(
            sql,
            &attribute,
            "pvao.option_id = facet_selected.option_id",
        );
    }
}

fn append_axis_assignment_predicate(sql: &mut String, attribute: &str, options: &str) {
    sql.push_str(&format!(
        " AND EXISTS (
            SELECT 1 {assignment_from}
            WHERE pv.id = axis_variant.id
              AND pv.tenant_id = axis_variant.tenant_id
              AND pv.product_id = axis_variant.product_id
              AND pvav.attribute_id = {attribute}
              AND a.is_filterable = TRUE
              AND {options}
         )",
        assignment_from = crate::index_projection::PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM,
    ));
}

fn build_attribute_filter_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    definition: &CatalogAttributeFilterDefinitionRow,
    value_type: AttributeValueType,
    raw_value: &str,
    locale: &str,
    fallback_locale: &str,
) -> CommerceResult<Condition> {
    let value =
        parse_product_attribute_filter_value(definition.code.as_str(), value_type, raw_value)?;
    let condition = match value {
        ProductAttributeFilterValue::Text(value) if definition.is_localized => {
            localized_text_condition(
                backend,
                tenant_id,
                definition.id,
                locale.trim(),
                fallback_locale.trim(),
                value.as_str(),
            )
        }
        ProductAttributeFilterValue::Text(value) => custom_condition(
            backend,
            r#"
            EXISTS (
                SELECT 1
                FROM product_attribute_values pav
                WHERE pav.product_id = products.id
                  AND pav.tenant_id = {p1}
                  AND pav.attribute_id = {p2}
                  AND pav.detached_at IS NULL
                  AND pav.value_text = {p3}
            )
            "#,
            vec![tenant_id.into(), definition.id.into(), value.into()],
        ),
        ProductAttributeFilterValue::Integer(value) => scalar_condition(
            backend,
            tenant_id,
            definition.id,
            "value_integer",
            value.into(),
        ),
        ProductAttributeFilterValue::Decimal(value) => scalar_condition(
            backend,
            tenant_id,
            definition.id,
            "value_decimal",
            value.into(),
        ),
        ProductAttributeFilterValue::Boolean(value) => scalar_condition(
            backend,
            tenant_id,
            definition.id,
            "value_boolean",
            value.into(),
        ),
        ProductAttributeFilterValue::Date(value) => scalar_condition(
            backend,
            tenant_id,
            definition.id,
            "value_date",
            value.into(),
        ),
        ProductAttributeFilterValue::Datetime(value) => scalar_condition(
            backend,
            tenant_id,
            definition.id,
            "value_datetime",
            value.into(),
        ),
        ProductAttributeFilterValue::Option(value) => {
            option_condition(backend, tenant_id, definition.id, value.as_str())
        }
    };
    Ok(condition)
}

fn localized_text_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    attribute_id: Uuid,
    locale: &str,
    fallback_locale: &str,
    raw_value: &str,
) -> Condition {
    if locale == fallback_locale {
        return custom_condition(
            backend,
            r#"
            EXISTS (
                SELECT 1
                FROM product_attribute_values pav
                JOIN product_attribute_value_translations pavt
                  ON pavt.value_id = pav.id
                WHERE pav.product_id = products.id
                  AND pav.tenant_id = {p1}
                  AND pav.attribute_id = {p2}
                  AND pav.detached_at IS NULL
                  AND pavt.locale = {p3}
                  AND pavt.value_text = {p4}
            )
            "#,
            vec![
                tenant_id.into(),
                attribute_id.into(),
                locale.into(),
                raw_value.into(),
            ],
        );
    }

    custom_condition(
        backend,
        r#"
        EXISTS (
            SELECT 1
            FROM product_attribute_values pav
            WHERE pav.product_id = products.id
              AND pav.tenant_id = {p1}
              AND pav.attribute_id = {p2}
              AND pav.detached_at IS NULL
              AND (
                  EXISTS (
                      SELECT 1
                      FROM product_attribute_value_translations requested
                      WHERE requested.value_id = pav.id
                        AND requested.locale = {p3}
                        AND requested.value_text = {p4}
                  )
                  OR (
                      NOT EXISTS (
                          SELECT 1
                          FROM product_attribute_value_translations requested_any
                          WHERE requested_any.value_id = pav.id
                            AND requested_any.locale = {p3}
                            AND NULLIF(TRIM(requested_any.value_text), '') IS NOT NULL
                      )
                      AND EXISTS (
                          SELECT 1
                          FROM product_attribute_value_translations fallback_value
                          WHERE fallback_value.value_id = pav.id
                            AND fallback_value.locale = {p5}
                            AND fallback_value.value_text = {p4}
                      )
                  )
              )
        )
        "#,
        vec![
            tenant_id.into(),
            attribute_id.into(),
            locale.into(),
            raw_value.into(),
            fallback_locale.into(),
        ],
    )
}

fn scalar_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    attribute_id: Uuid,
    column: &str,
    value: sea_orm::Value,
) -> Condition {
    custom_condition(
        backend,
        format!(
            r#"
            EXISTS (
                SELECT 1
                FROM product_attribute_values pav
                WHERE pav.product_id = products.id
                  AND pav.tenant_id = {{p1}}
                  AND pav.attribute_id = {{p2}}
                  AND pav.detached_at IS NULL
                  AND pav.{column} = {{p3}}
            )
            "#
        )
        .as_str(),
        vec![tenant_id.into(), attribute_id.into(), value],
    )
}

fn option_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    attribute_id: Uuid,
    raw_value: &str,
) -> Condition {
    if let Ok(option_id) = Uuid::parse_str(raw_value) {
        return custom_condition(
            backend,
            r#"
            EXISTS (
                SELECT 1
                FROM product_attribute_values pav
                JOIN product_attribute_value_options pavo
                  ON pavo.value_id = pav.id
                 AND pavo.tenant_id = pav.tenant_id
                JOIN product_attribute_options pao
                  ON pao.id = pavo.option_id
                 AND pao.tenant_id = pav.tenant_id
                 AND pao.attribute_id = pav.attribute_id
                 AND pao.archived_at IS NULL
                WHERE pav.product_id = products.id
                  AND pav.tenant_id = {p1}
                  AND pav.attribute_id = {p2}
                  AND pav.detached_at IS NULL
                  AND pavo.option_id = {p3}
            )
            "#,
            vec![tenant_id.into(), attribute_id.into(), option_id.into()],
        );
    }
    custom_condition(
        backend,
        r#"
        EXISTS (
            SELECT 1
            FROM product_attribute_values pav
            JOIN product_attribute_value_options pavo
              ON pavo.value_id = pav.id
             AND pavo.tenant_id = pav.tenant_id
            JOIN product_attribute_options pao
              ON pao.id = pavo.option_id
             AND pao.tenant_id = pav.tenant_id
             AND pao.attribute_id = pav.attribute_id
            WHERE pav.product_id = products.id
              AND pav.tenant_id = {p1}
              AND pav.attribute_id = {p2}
              AND pav.detached_at IS NULL
              AND pao.archived_at IS NULL
              AND pao.code = {p3}
        )
        "#,
        vec![tenant_id.into(), attribute_id.into(), raw_value.into()],
    )
}

fn custom_condition(
    backend: DbBackend,
    sql_template: &str,
    values: Vec<sea_orm::Value>,
) -> Condition {
    let uses_positional_qmark = sql_placeholder(backend, 1) == "?";
    let (sql, expanded_values) = if !uses_positional_qmark {
        let sql = values
            .iter()
            .enumerate()
            .fold(sql_template.to_string(), |sql, (index, _)| {
                sql.replace(
                    format!("{{p{}}}", index + 1).as_str(),
                    sql_placeholder(backend, index + 1).as_str(),
                )
            });
        (sql, values)
    } else {
        let mut sql = String::with_capacity(sql_template.len());
        let mut expanded = Vec::with_capacity(values.len());
        let mut rest = sql_template;
        while let Some(start) = rest.find("{p") {
            sql.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            if let Some(end) = after.find('}')
                && let Ok(index) = after[..end].parse::<usize>()
                && let Some(value) = index.checked_sub(1).and_then(|idx| values.get(idx))
            {
                sql.push('?');
                expanded.push(value.clone());
                rest = &after[end + 1..];
            } else {
                sql.push_str("{p");
                rest = after;
            }
        }
        sql.push_str(rest);
        (sql, expanded)
    };
    Condition::all().add(Expr::cust_with_values(sql, expanded_values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::sea_query::{Alias, Query, SqliteQueryBuilder};

    #[tokio::test]
    async fn axis_assignments_match_one_variant_and_admit_exact_dictionary_pairs() {
        use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};
        use sea_orm::Database;

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE products (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL);
             CREATE TABLE product_variants (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL);
             CREATE TABLE product_attributes (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, archived_at TEXT, is_filterable BOOLEAN NOT NULL, value_type TEXT NOT NULL, scope TEXT NOT NULL);
             CREATE TABLE product_attribute_options (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, attribute_id TEXT NOT NULL, archived_at TEXT);
             CREATE TABLE product_variant_axes (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, product_id TEXT NOT NULL, attribute_id TEXT NOT NULL);
             CREATE TABLE product_variant_axis_values (tenant_id TEXT NOT NULL, axis_id TEXT NOT NULL, option_id TEXT NOT NULL);
             CREATE TABLE product_variant_attribute_values (id TEXT PRIMARY KEY, tenant_id TEXT NOT NULL, variant_id TEXT NOT NULL, attribute_id TEXT NOT NULL, detached_at TEXT);
             CREATE TABLE product_variant_attribute_value_options (tenant_id TEXT NOT NULL, value_id TEXT NOT NULL, option_id TEXT NOT NULL);",
        ).await.unwrap();
        let id = Uuid::from_u128;
        let tenant = id(1);
        let product = id(2);
        let insert = |sql: &str, ids: &[Uuid]| {
            Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                ids.iter()
                    .copied()
                    .map(Into::into)
                    .collect::<Vec<sea_orm::Value>>(),
            )
        };
        db.execute_raw(insert(
            "INSERT INTO products VALUES ($1,$2)",
            &[product, tenant],
        ))
        .await
        .unwrap();
        for variant in [id(10), id(11)] {
            db.execute_raw(insert(
                "INSERT INTO product_variants VALUES ($1,$2,$3)",
                &[variant, tenant, product],
            ))
            .await
            .unwrap();
        }
        for (attribute, axis) in [(id(3), id(30)), (id(4), id(40))] {
            db.execute_raw(insert(
                "INSERT INTO product_attributes VALUES ($1,$2,NULL,TRUE,'select','both')",
                &[attribute, tenant],
            ))
            .await
            .unwrap();
            db.execute_raw(insert(
                "INSERT INTO product_variant_axes VALUES ($1,$2,$3,$4)",
                &[axis, tenant, product, attribute],
            ))
            .await
            .unwrap();
        }
        for (attribute, axis, option) in [
            (3, 30, 31),
            (3, 30, 32),
            (3, 30, 33),
            (4, 40, 41),
            (4, 40, 42),
        ] {
            db.execute_raw(insert(
                "INSERT INTO product_attribute_options VALUES ($1,$2,$3,NULL)",
                &[id(option), tenant, id(attribute)],
            ))
            .await
            .unwrap();
            db.execute_raw(insert(
                "INSERT INTO product_variant_axis_values VALUES ($1,$2,$3)",
                &[tenant, id(axis), id(option)],
            ))
            .await
            .unwrap();
        }
        for (value, variant, attribute, option) in [
            (101, 10, 3, 31),
            (102, 10, 4, 41),
            (103, 11, 3, 32),
            (104, 11, 4, 42),
        ] {
            db.execute_raw(insert(
                "INSERT INTO product_variant_attribute_values VALUES ($1,$2,$3,$4,NULL)",
                &[id(value), tenant, id(variant), id(attribute)],
            ))
            .await
            .unwrap();
            db.execute_raw(insert(
                "INSERT INTO product_variant_attribute_value_options VALUES ($1,$2,$3)",
                &[tenant, id(value), id(option)],
            ))
            .await
            .unwrap();
        }
        let select = |pairs: &[(u128, u128)]| {
            ProductVariantAxisSelection::try_from(
                pairs
                    .iter()
                    .map(|&(a, o)| VariantAxisValueInput {
                        attribute_id: id(a),
                        option_id: id(o),
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap()
        };
        async fn matches(
            db: &sea_orm::DatabaseConnection,
            tenant: Uuid,
            selection: &ProductVariantAxisSelection,
        ) -> bool {
            let mut query = Query::select();
            query.column(Alias::new("id")).from(Alias::new("products"));
            if let Some(condition) =
                catalog_axis_assignment_condition(DbBackend::Sqlite, tenant, selection)
            {
                query.cond_where(condition);
            }
            let statement = DbBackend::Sqlite.build(&query);
            db.query_one_raw(statement).await.unwrap().is_some()
        }

        let red_m = select(&[(3, 31), (4, 41)]);
        let red_l = select(&[(3, 31), (4, 42)]);
        let both = select(&[(3, 31), (3, 32)]);
        let green = select(&[(3, 33)]);
        for selection in [&red_m, &red_l, &both, &green] {
            admit_catalog_axis_selection(&db, tenant, selection)
                .await
                .unwrap();
        }
        assert!(matches(&db, tenant, &red_m).await);
        assert!(!matches(&db, tenant, &red_l).await);
        assert!(matches(&db, tenant, &both).await);
        assert!(!matches(&db, tenant, &green).await);
        assert!(
            admit_catalog_axis_selection(&db, tenant, &select(&[(3, 41)]))
                .await
                .is_err()
        );
        assert!(
            admit_catalog_axis_selection(&db, id(99), &red_m)
                .await
                .is_err()
        );

        // Filterability is mutable query admission, not the actual SKU tuple.
        // A stored Index term can remain unchanged while the current owner
        // rejects that selection. Re-enabling the flag must work without
        // rewriting an assignment or changing its canonical identity.
        let canonical = format!(
            "SELECT pvav.attribute_id, pvao.option_id {} WHERE pv.tenant_id = $1 AND pv.id = $2 ORDER BY pvav.attribute_id",
            crate::index_projection::PRODUCT_VARIANT_AXIS_ASSIGNMENTS_FROM,
        );
        let before =
            CatalogAxisDictionaryPair::find_by_statement(insert(&canonical, &[tenant, id(10)]))
                .all(&db)
                .await
                .unwrap()
                .into_iter()
                .map(|row| (row.attribute_id, row.option_id))
                .collect::<Vec<_>>();
        db.execute_raw(insert(
            "UPDATE product_attributes SET is_filterable = FALSE WHERE id = $1",
            &[id(3)],
        ))
        .await
        .unwrap();
        assert!(
            admit_catalog_axis_selection(&db, tenant, &red_m)
                .await
                .is_err()
        );
        assert!(!matches(&db, tenant, &red_m).await);
        let after =
            CatalogAxisDictionaryPair::find_by_statement(insert(&canonical, &[tenant, id(10)]))
                .all(&db)
                .await
                .unwrap()
                .into_iter()
                .map(|row| (row.attribute_id, row.option_id))
                .collect::<Vec<_>>();
        assert_eq!(before, after);
        db.execute_raw(insert(
            "UPDATE product_attributes SET is_filterable = TRUE WHERE id = $1",
            &[id(3)],
        ))
        .await
        .unwrap();
        admit_catalog_axis_selection(&db, tenant, &red_m)
            .await
            .unwrap();
        assert!(matches(&db, tenant, &red_m).await);

        db.execute_raw(insert(
            "UPDATE product_variant_attribute_values SET detached_at = 'detached' WHERE id = $1",
            &[id(101)],
        ))
        .await
        .unwrap();
        assert!(!matches(&db, tenant, &red_m).await);
        db.execute_raw(insert(
            "UPDATE product_attribute_options SET archived_at = 'archived' WHERE id = $1",
            &[id(32)],
        ))
        .await
        .unwrap();
        assert!(
            admit_catalog_axis_selection(&db, tenant, &both)
                .await
                .is_err()
        );
        assert!(!matches(&db, tenant, &both).await);
    }

    #[test]
    fn localized_text_filter_falls_back_when_requested_translation_is_blank() {
        let sql = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("products"))
            .cond_where(localized_text_condition(
                DbBackend::Sqlite,
                Uuid::new_v4(),
                Uuid::new_v4(),
                "fr",
                "en",
                "rouge",
            ))
            .to_string(SqliteQueryBuilder);

        assert!(
            sql.contains("NULLIF(TRIM(requested_any.value_text), '') IS NOT NULL"),
            "fallback must be suppressed only by a nonblank requested translation: {sql}"
        );
        assert!(sql.contains("fallback_value.locale"), "{sql}");
    }

    #[test]
    fn option_id_and_code_filters_both_enforce_active_same_attribute_dictionary() {
        let tenant_id = Uuid::new_v4();
        let attribute_id = Uuid::new_v4();
        for option in [Uuid::new_v4().to_string(), "red".to_string()] {
            let sql = Query::select()
                .column(Alias::new("id"))
                .from(Alias::new("products"))
                .cond_where(option_condition(
                    DbBackend::Sqlite,
                    tenant_id,
                    attribute_id,
                    &option,
                ))
                .to_string(SqliteQueryBuilder);
            assert!(sql.contains("pao.tenant_id = pav.tenant_id"), "{sql}");
            assert!(sql.contains("pavo.tenant_id = pav.tenant_id"), "{sql}");
            assert!(sql.contains("pao.attribute_id = pav.attribute_id"), "{sql}");
            assert!(sql.contains("pao.archived_at IS NULL"), "{sql}");
            assert!(sql.contains("pav.detached_at IS NULL"), "{sql}");
        }
    }
}

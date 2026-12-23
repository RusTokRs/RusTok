//! Storefront product specifications: the storefront-safe slice of a product's attribute values.
//!
//! The storefront detail contract stops at translations, variants and prices, so a cataloguer fills
//! typed EAV values that no shopper ever sees. This projection resolves them for display:
//!
//! * only attributes safe for the storefront are returned — the attribute is not archived, its
//!   scope is a product scope (`product` or `both`), the storefront flag is on either on the
//!   definition or on the category binding of the product's effective form (the binding wins, the
//!   same merge rule the admin form uses), the binding is not disabled, and the attribute is not a
//!   JSON payload (JSON has no display projection, exactly like it has no filter projection);
//! * labels and option labels are resolved by the owner with the requested locale first and the
//!   fallback locale second, and the attribute code / option code is the last resort;
//! * every value is already formatted for display, including the localized text of localized
//!   attributes, so a storefront never joins `product_attribute*` tables, never resolves an option
//!   id and never guesses a locale.
//!
//! Values detached from the product are dropped; boolean values keep the `true`/`false`
//! vocabulary so each storefront renders its own localized yes/no copy. One row per attribute is a
//! storage invariant (`uq_product_attribute_values`), so the projection is bounded by the product's
//! own data and needs no pagination.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, FromQueryResult, Statement,
};
use uuid::Uuid;

use crate::dto::{StorefrontProductAttributeResponse, StorefrontProductAttributeValueResponse};
use crate::error::{CommerceError, CommerceResult};
use crate::ports::{AsTaxonomyConnection, NativeProductTaxonomyPort};
use crate::search_consistency::{ProductSearchAttributeValue, ProductSearchRootAttributeFacts};
use crate::services::catalog_schema::AttributeValueType;
use crate::services::catalog_schema_service::ProductCatalogSchemaService;
use crate::services::catalog_schema_service::effective_forms::ProductFormHierarchy;

use super::facets::locale_candidates;
use super::helpers::sql_placeholder;

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeValueRow {
    product_id: Uuid,
    id: Uuid,
    attribute_id: Uuid,
    code: String,
    value_type: String,
    is_localized: bool,
    position: i32,
    show_on_storefront: bool,
    is_filterable: bool,
    is_searchable: bool,
    is_sortable: bool,
    value_text: Option<String>,
    value_integer: Option<i64>,
    value_decimal: Option<Decimal>,
    value_boolean: Option<bool>,
    value_date: Option<NaiveDate>,
    value_datetime: Option<DateTime<Utc>>,
}

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeLabelRow {
    attribute_id: Uuid,
    locale: String,
    label: String,
}

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeValueTextRow {
    value_id: Uuid,
    locale: String,
    value_text: Option<String>,
}

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeValueOptionRow {
    product_id: Uuid,
    value_id: Uuid,
    option_id: Uuid,
    option_code: String,
    #[expect(
        dead_code,
        reason = "query result projection captures database column position"
    )]
    option_position: i32,
}

#[derive(Debug, FromQueryResult)]
struct StorefrontAttributeOptionLabelRow {
    option_id: Uuid,
    locale: String,
    label: String,
}

/// One attribute of the product with the display order and visibility the owner resolved for it.
struct AttributeSlice {
    row: StorefrontAttributeValueRow,
    /// Effective storefront flag: the category binding override when present, else the definition.
    show_on_storefront: bool,
    /// Sort key: the category binding position when the attribute is part of the effective form,
    /// else the definition position; ties fall back to the attribute code.
    order: (i32, String),
}

/// Loads the storefront-safe attributes of one product.
///
/// The function is deliberately a plain read over the owner's tables: it needs the effective form
/// of the product (for the category-level storefront override and the display order) and the value
/// rows of the product itself, nothing else.
pub(super) async fn load_storefront_product_attributes(
    db: &DatabaseConnection,
    hierarchy: ProductFormHierarchy<'_>,
    tenant_id: Uuid,
    product_id: Uuid,
    locale: &str,
    fallback_locale: &str,
) -> CommerceResult<Vec<StorefrontProductAttributeResponse>> {
    load_storefront_product_attributes_in(
        db,
        hierarchy,
        tenant_id,
        product_id,
        locale,
        fallback_locale,
    )
    .await
}

/// Keep the same attribute projection for either hierarchy reader. A remote
/// Taxonomy read proves parent membership without joining Product's SQL transaction.
pub(super) async fn load_storefront_product_attributes_in<C>(
    db: &C,
    hierarchy: ProductFormHierarchy<'_>,
    tenant_id: Uuid,
    product_id: Uuid,
    locale: &str,
    fallback_locale: &str,
) -> CommerceResult<Vec<StorefrontProductAttributeResponse>>
where
    C: ConnectionTrait + AsTaxonomyConnection,
{
    let candidates = locale_candidates(locale.trim(), fallback_locale.trim());
    let rows = load_value_rows(db, tenant_id, product_id).await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let form_overrides = load_form_overrides(db, hierarchy, tenant_id, product_id).await?;
    let mut slices = rows
        .into_iter()
        .map(|row| {
            let override_entry = form_overrides.get(&row.attribute_id);
            AttributeSlice {
                show_on_storefront: override_entry
                    .and_then(|entry| entry.show_on_storefront)
                    .unwrap_or(row.show_on_storefront),
                order: override_entry
                    .map(|entry| (entry.position, row.code.clone()))
                    .unwrap_or((row.position, row.code.clone())),
                row,
            }
        })
        .filter(|slice| slice.show_on_storefront)
        .collect::<Vec<_>>();
    slices.sort_by(|left, right| left.order.cmp(&right.order));
    if slices.is_empty() {
        return Ok(Vec::new());
    }

    let value_ids = slices.iter().map(|slice| slice.row.id).collect::<Vec<_>>();
    let attribute_ids = slices
        .iter()
        .map(|slice| slice.row.attribute_id)
        .collect::<Vec<_>>();
    let (labels, localized_texts, option_rows) = tokio::try_join!(
        load_attribute_labels(db, &attribute_ids, &candidates),
        load_localized_value_texts(db, &value_ids, &candidates),
        load_value_options(db, &value_ids, None),
    )?;
    let option_ids = option_rows
        .values()
        .flatten()
        .map(|option| option.option_id)
        .collect::<Vec<_>>();
    let option_labels = load_option_labels(db, &option_ids, &candidates).await?;

    let mut attributes = Vec::with_capacity(slices.len());
    for slice in slices {
        let row = slice.row;
        let Some(value_type) = parse_storefront_value_type(&row) else {
            continue;
        };
        if matches!(value_type, AttributeValueType::Json) {
            continue;
        }

        let values = match value_type {
            AttributeValueType::Select | AttributeValueType::Multiselect => option_rows
                .get(&row.id)
                .map(|options| {
                    options
                        .iter()
                        .map(|option| {
                            let text = option_labels
                                .get(&option.option_id)
                                .cloned()
                                .unwrap_or_else(|| option.option_code.clone());
                            StorefrontProductAttributeValueResponse { text }
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            _ => match format_scalar_value(&row, value_type, &localized_texts) {
                Some(text) => vec![StorefrontProductAttributeValueResponse { text }],
                None => Vec::new(),
            },
        };
        if values.is_empty() {
            continue;
        }

        attributes.push(StorefrontProductAttributeResponse {
            code: row.code.clone(),
            label: labels
                .get(&row.attribute_id)
                .cloned()
                .unwrap_or_else(|| row.code.clone()),
            value_type: row.value_type,
            is_localized: row.is_localized,
            values,
        });
    }

    Ok(attributes)
}

/// The product's own value rows, already narrowed to product-scope, non-archived attributes.
///
/// The storefront flag is *not* filtered here: the category binding of the effective form may
/// override it in either direction, and that merge happens once, in Rust, where both sides are
/// available.
async fn load_value_rows<C>(
    db: &C,
    tenant_id: Uuid,
    product_id: Uuid,
) -> CommerceResult<Vec<StorefrontAttributeValueRow>>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let root_select = ROOT_VALUE_SELECT.replace("$1", &sql_placeholder(backend, 1));
    let product = sql_placeholder(backend, 2);
    StorefrontAttributeValueRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!("{root_select} AND pav.product_id = {product} ORDER BY pa.position, pa.code"),
        [tenant_id.into(), product_id.into()],
    ))
    .all(db)
    .await
    .map_err(Into::into)
}

const ROOT_VALUE_SELECT: &str = "
    SELECT pav.product_id, pav.id, pav.attribute_id, pa.code, pa.value_type,
           pa.is_localized, pa.position, pa.show_on_storefront,
           pa.is_filterable, pa.is_searchable, pa.is_sortable,
           pav.value_text, pav.value_integer, pav.value_decimal, pav.value_boolean,
           pav.value_date, pav.value_datetime
    FROM product_attribute_values pav
    JOIN product_attributes pa
      ON pa.id = pav.attribute_id AND pa.tenant_id = pav.tenant_id
    WHERE pav.tenant_id = $1
      AND pav.detached_at IS NULL
      AND pa.archived_at IS NULL
      AND pa.scope IN ('product', 'both')";

/// Bound the owner document rather than silently truncating its filterable terms.
const MAX_SEARCH_ROOT_ATTRIBUTES: usize = 1_000;
const MAX_SEARCH_ROOT_OPTIONS: usize = 10_000;

// Bound each SQL read as well as each Product. The translation and option
// label readers below further chunk the identity lists that become SQL binds.
const SEARCH_ROOT_PRODUCT_BATCH: usize = 16;
const SEARCH_ROOT_LABEL_BATCH: usize = 1_000;

// These labels are shared dictionary entries, not Product value translations.
// A cache exists only in one owner batch and its fixed locale/snapshot. If a
// dictionary set exceeds the retention bound it is read normally for that
// chunk and not carried across chunks beyond the existing per-read bounds.
#[derive(Default)]
struct SearchRootLabels {
    resolved: HashSet<Uuid>,
    labels: HashMap<Uuid, String>,
}

impl SearchRootLabels {
    fn missing(&mut self, ids: &[Uuid]) -> Vec<Uuid> {
        let missing: Vec<_> = ids
            .iter()
            .copied()
            .filter(|id| !self.resolved.contains(id))
            .collect();
        if self.resolved.len() + missing.len() <= SEARCH_ROOT_LABEL_BATCH
            || self.resolved.is_empty()
        {
            return missing;
        }
        self.resolved.clear();
        self.labels.clear();
        ids.to_vec()
    }

    fn record(&mut self, ids: &[Uuid], labels: HashMap<Uuid, String>) {
        self.resolved.extend(ids);
        self.labels.extend(labels);
    }
}

pub(super) async fn load_search_root_attributes_batch_in(
    db: &DatabaseTransaction,
    taxonomy_port: &NativeProductTaxonomyPort,
    tenant_id: Uuid,
    products: &[(Uuid, Option<Uuid>)],
    locale: &str,
    fallback_locale: &str,
    profile: bool,
) -> CommerceResult<HashMap<Uuid, Vec<ProductSearchRootAttributeFacts>>> {
    use crate::search_projection::{SEARCH_PROJECTION_PROFILE_TARGET, SearchProjectionTimer};

    let mut root_values_us = 0;
    let mut root_forms_us = 0;
    let mut root_dictionary_us = 0;
    let mut root_texts_us = 0;
    let mut root_options_us = 0;
    let mut root_assembly_us = 0;
    let mut output = HashMap::new();
    let mut category_forms = None;
    let candidates = locale_candidates(locale, fallback_locale);
    let mut attribute_labels = SearchRootLabels::default();
    let mut option_labels = SearchRootLabels::default();
    for batch in products.chunks(SEARCH_ROOT_PRODUCT_BATCH) {
        let mut timer = SearchProjectionTimer::new(profile);
        let ids = serde_json::json!(batch.iter().map(|(id, _)| *id).collect::<Vec<_>>());
        let rows = StorefrontAttributeValueRow::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                "SELECT facts.* FROM jsonb_array_elements_text($2::jsonb) AS p(id)
                 CROSS JOIN LATERAL (
                     {ROOT_VALUE_SELECT} AND pav.product_id = p.id::uuid
                     ORDER BY pa.position, pa.code LIMIT {}
                 ) facts
                 ORDER BY facts.product_id, facts.position, facts.code",
                MAX_SEARCH_ROOT_ATTRIBUTES + 1,
            ),
            [tenant_id.into(), ids.into()],
        ))
        .all(db)
        .await?;
        root_values_us += timer.lap_us();
        let mut grouped = HashMap::<Uuid, Vec<StorefrontAttributeValueRow>>::new();
        for row in rows {
            let product_rows = grouped.entry(row.product_id).or_default();
            if product_rows.len() == MAX_SEARCH_ROOT_ATTRIBUTES {
                return Err(CommerceError::Validation(
                    "Search root attribute projection exceeds its read bound".into(),
                ));
            }
            product_rows.push(row);
        }
        let requested_categories: Vec<_> = batch
            .iter()
            .filter(|(product_id, _)| grouped.contains_key(product_id))
            .filter_map(|(_, category_id)| *category_id)
            .collect();
        root_assembly_us += timer.lap_us();
        if !requested_categories.is_empty() {
            if category_forms.is_none() {
                category_forms = Some(
                    ProductCatalogSchemaService::search_category_forms_in(
                        db,
                        taxonomy_port,
                        tenant_id,
                    )
                    .await?,
                );
            }
            if let Some(forms) = &mut category_forms {
                forms.prepare(requested_categories).await?;
            }
        }
        root_forms_us += timer.lap_us();
        let mut selected = Vec::new();
        for &(product_id, primary_category_id) in batch {
            let Some(rows) = grouped.remove(&product_id) else {
                continue;
            };
            // Only schema is shared. Each row and translation still belongs
            // to this Product; absence from the form never revives a value.
            let form = primary_category_id
                .map(|id| {
                    category_forms
                        .as_ref()
                        .ok_or_else(|| {
                            CommerceError::Validation(
                                "Search Product effective form is missing".into(),
                            )
                        })?
                        .form(id)
                })
                .transpose()?;
            selected.extend(select_search_root_attributes(rows, form)?);
        }
        if !grouped.is_empty() {
            return Err(CommerceError::Validation(
                "Unexpected Product in Search attribute batch".into(),
            ));
        }
        root_assembly_us += timer.lap_us();
        if selected.is_empty() {
            continue;
        }
        let mut attribute_ids = selected
            .iter()
            .map(|entry| entry.0.attribute_id)
            .collect::<Vec<_>>();
        attribute_ids.sort_unstable();
        attribute_ids.dedup();
        for ids in attribute_labels
            .missing(&attribute_ids)
            .chunks(SEARCH_ROOT_LABEL_BATCH)
        {
            attribute_labels.record(
                ids,
                super::facets::load_facet_attribute_labels(db, ids, locale, fallback_locale)
                    .await?,
            );
        }
        root_dictionary_us += timer.lap_us();
        let local_value_ids = selected
            .iter()
            .filter(|(row, kind, ..)| {
                row.is_localized
                    && matches!(
                        kind,
                        AttributeValueType::Text
                            | AttributeValueType::Textarea
                            | AttributeValueType::Richtext
                    )
            })
            .map(|entry| entry.0.id)
            .collect::<Vec<_>>();
        let mut localized_texts = HashMap::new();
        for ids in local_value_ids.chunks(SEARCH_ROOT_LABEL_BATCH) {
            localized_texts.extend(load_localized_value_texts(db, ids, &candidates).await?);
        }
        root_texts_us += timer.lap_us();
        // Include all admitted values in this budget, as the single-Product
        // reader did. One Product cannot use a peer's remaining option budget.
        let value_ids = selected.iter().map(|entry| entry.0.id).collect::<Vec<_>>();
        let option_rows = load_value_options(db, &value_ids, Some(MAX_SEARCH_ROOT_OPTIONS)).await?;
        root_options_us += timer.lap_us();
        let mut option_ids = option_rows
            .values()
            .flatten()
            .map(|row| row.option_id)
            .collect::<Vec<_>>();
        option_ids.sort_unstable();
        option_ids.dedup();
        for ids in option_labels
            .missing(&option_ids)
            .chunks(SEARCH_ROOT_LABEL_BATCH)
        {
            option_labels.record(ids, load_option_labels(db, ids, &candidates).await?);
        }
        root_dictionary_us += timer.lap_us();
        append_search_root_attributes(
            &mut output,
            selected,
            &attribute_labels.labels,
            &localized_texts,
            &option_rows,
            &option_labels.labels,
        )?;
        root_assembly_us += timer.lap_us();
    }
    if profile {
        tracing::debug!(target: SEARCH_PROJECTION_PROFILE_TARGET,
            root_values_us, root_forms_us, root_dictionary_us, root_texts_us,
            root_options_us, root_assembly_us, "Named Product root attributes");
    }
    Ok(output)
}

type SearchRootAttribute = (
    StorefrontAttributeValueRow,
    AttributeValueType,
    bool,
    bool,
    bool,
);

fn select_search_root_attributes(
    rows: Vec<StorefrontAttributeValueRow>,
    form: Option<&crate::services::catalog_schema::EffectiveProductForm>,
) -> CommerceResult<Vec<SearchRootAttribute>> {
    let bindings: HashMap<_, _> = form
        .map(|form| {
            form.attributes
                .iter()
                .map(|binding| (binding.attribute_id, binding))
                .collect()
        })
        .unwrap_or_default();
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    for row in rows {
        if row.attribute_id.is_nil() || row.id.is_nil() || !seen.insert(row.attribute_id) {
            return Err(CommerceError::Validation(
                "Invalid or duplicate Search root attribute identity".into(),
            ));
        }
        let binding = bindings.get(&row.attribute_id);
        if form.is_some() && binding.is_none_or(|binding| binding.is_disabled) {
            continue;
        }
        let overrides = binding.map(|binding| &binding.visibility_overrides);
        let flags = effective_search_flags(&row, overrides);
        let value_type = AttributeValueType::from_storage(&row.value_type)
            .map_err(|_| CommerceError::Validation("Invalid Search root attribute type".into()))?;
        if value_type == AttributeValueType::Json {
            continue;
        }
        // Only numeric types have a supported numeric ordering contract here.
        let sortable = flags.2
            && matches!(
                value_type,
                AttributeValueType::Integer | AttributeValueType::Decimal
            );
        if flags.0 || flags.1 || sortable {
            selected.push((row, value_type, flags.0, flags.1, sortable));
        }
    }
    Ok(selected)
}

fn append_search_root_attributes(
    output: &mut HashMap<Uuid, Vec<ProductSearchRootAttributeFacts>>,
    selected: Vec<SearchRootAttribute>,
    labels: &HashMap<Uuid, String>,
    localized_texts: &HashMap<Uuid, String>,
    option_rows: &HashMap<Uuid, Vec<StorefrontAttributeValueOptionRow>>,
    option_labels: &HashMap<Uuid, String>,
) -> CommerceResult<()> {
    for (row, value_type, is_filterable, is_searchable, is_sortable) in selected {
        let values: Vec<ProductSearchAttributeValue> = match value_type {
            AttributeValueType::Select | AttributeValueType::Multiselect => {
                let options = option_rows
                    .get(&row.id)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let mut seen_options = HashSet::new();
                if (value_type == AttributeValueType::Select && options.len() > 1)
                    || options.iter().any(|option| {
                        option.option_id.is_nil() || !seen_options.insert(option.option_id)
                    })
                {
                    return Err(CommerceError::Validation(
                        "Invalid Search root option cardinality".into(),
                    ));
                }
                options
                    .iter()
                    .map(|option| ProductSearchAttributeValue::Option {
                        option_id: option.option_id,
                        code: option.option_code.clone(),
                        label: option_labels
                            .get(&option.option_id)
                            .cloned()
                            .unwrap_or_else(|| option.option_code.clone()),
                    })
                    .collect()
            }
            _ => search_scalar_value(&row, value_type, localized_texts)
                .into_iter()
                .collect(),
        };
        if !values.is_empty() {
            output
                .entry(row.product_id)
                .or_default()
                .push(ProductSearchRootAttributeFacts {
                    attribute_id: row.attribute_id,
                    facet_label: labels
                        .get(&row.attribute_id)
                        .cloned()
                        .unwrap_or_else(|| row.code.clone()),
                    code: row.code,
                    is_filterable,
                    is_searchable,
                    is_sortable,
                    values,
                });
        }
    }
    Ok(())
}

fn effective_search_flags(
    row: &StorefrontAttributeValueRow,
    overrides: Option<&crate::services::catalog_schema::AttributeVisibilityOverrides>,
) -> (bool, bool, bool) {
    (
        overrides
            .and_then(|flags| flags.is_filterable)
            .unwrap_or(row.is_filterable),
        overrides
            .and_then(|flags| flags.is_searchable)
            .unwrap_or(row.is_searchable),
        overrides
            .and_then(|flags| flags.is_sortable)
            .unwrap_or(row.is_sortable),
    )
}

fn search_scalar_value(
    row: &StorefrontAttributeValueRow,
    value_type: AttributeValueType,
    localized: &HashMap<Uuid, String>,
) -> Option<ProductSearchAttributeValue> {
    use ProductSearchAttributeValue as Value;
    match value_type {
        AttributeValueType::Text | AttributeValueType::Textarea | AttributeValueType::Richtext => {
            // Filtering uses requested/fallback translations, never the base
            // text fallback used for display-only storefront specifications.
            if row.is_localized {
                localized.get(&row.id).cloned().map(Value::Text)
            } else {
                row.value_text.clone().map(Value::Text)
            }
        }
        AttributeValueType::Integer => row.value_integer.map(Value::Integer),
        AttributeValueType::Decimal => row.value_decimal.map(Value::Decimal),
        AttributeValueType::Boolean => row.value_boolean.map(Value::Boolean),
        AttributeValueType::Date => row.value_date.map(Value::Date),
        AttributeValueType::Datetime => row.value_datetime.map(Value::Datetime),
        AttributeValueType::Select | AttributeValueType::Multiselect | AttributeValueType::Json => {
            None
        }
    }
}

/// Category-level visibility of the product's effective form, keyed by attribute id.
struct FormOverride {
    /// `Some(value)` when the category binding overrides the definition's storefront flag.
    show_on_storefront: Option<bool>,
    position: i32,
}

async fn load_form_overrides<C>(
    db: &C,
    hierarchy: ProductFormHierarchy<'_>,
    tenant_id: Uuid,
    product_id: Uuid,
) -> CommerceResult<HashMap<Uuid, FormOverride>>
where
    C: ConnectionTrait + AsTaxonomyConnection,
{
    let Some(form) =
        ProductCatalogSchemaService::load_effective_form_for_product_in_with_hierarchy(
            db, hierarchy, tenant_id, product_id,
        )
        .await?
    else {
        return Ok(HashMap::new());
    };

    let mut overrides = HashMap::with_capacity(form.attributes.len());
    for binding in form.attributes {
        if binding.is_disabled {
            // A disabled binding means "not part of this product's form": its value is detached
            // even when the row still exists.
            overrides.insert(
                binding.attribute_id,
                FormOverride {
                    show_on_storefront: Some(false),
                    position: binding.position,
                },
            );
            continue;
        }
        overrides.insert(
            binding.attribute_id,
            FormOverride {
                show_on_storefront: binding.visibility_overrides.show_on_storefront,
                position: binding.position,
            },
        );
    }
    Ok(overrides)
}

async fn load_attribute_labels<C>(
    db: &C,
    attribute_ids: &[Uuid],
    candidates: &[String],
) -> CommerceResult<HashMap<Uuid, String>>
where
    C: ConnectionTrait,
{
    let backend = db.get_database_backend();
    let mut values = Vec::<sea_orm::Value>::new();
    let ids = attribute_ids
        .iter()
        .map(|attribute_id| {
            values.push((*attribute_id).into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut label_values = values;
    let locales = candidates
        .iter()
        .map(|candidate| {
            label_values.push(candidate.clone().into());
            sql_placeholder(backend, label_values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");

    let mut ranked = HashMap::<Uuid, BTreeMap<usize, String>>::new();
    if !candidates.is_empty() {
        let rows = StorefrontAttributeLabelRow::find_by_statement(Statement::from_sql_and_values(
            backend,
            format!(
                r#"
                SELECT attribute_id, locale, label
                FROM product_attribute_translations
                WHERE attribute_id IN ({ids})
                  AND locale IN ({locales})
                "#
            ),
            label_values,
        ))
        .all(db)
        .await?;
        for row in rows {
            let Some(rank) = candidates
                .iter()
                .position(|candidate| candidate == &row.locale)
            else {
                continue;
            };
            let label = row.label;
            if label.trim().is_empty() {
                continue;
            }
            ranked
                .entry(row.attribute_id)
                .or_default()
                .insert(rank, label);
        }
    }

    Ok(ranked
        .into_iter()
        .filter_map(|(attribute_id, by_locale)| {
            let label = by_locale.into_values().next()?;
            Some((attribute_id, label))
        })
        .collect())
}

async fn load_localized_value_texts<C>(
    db: &C,
    value_ids: &[Uuid],
    candidates: &[String],
) -> CommerceResult<HashMap<Uuid, String>>
where
    C: ConnectionTrait,
{
    if candidates.is_empty() {
        return Ok(HashMap::new());
    }
    let backend = db.get_database_backend();
    let mut values = Vec::<sea_orm::Value>::new();
    let ids = value_ids
        .iter()
        .map(|value_id| {
            values.push((*value_id).into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut label_values = values;
    let locales = candidates
        .iter()
        .map(|candidate| {
            label_values.push(candidate.clone().into());
            sql_placeholder(backend, label_values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");

    let mut ranked = HashMap::<Uuid, BTreeMap<usize, String>>::new();
    let rows = StorefrontAttributeValueTextRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            r#"
            SELECT value_id, locale, value_text
            FROM product_attribute_value_translations
            WHERE value_id IN ({ids})
              AND locale IN ({locales})
            "#
        ),
        label_values,
    ))
    .all(db)
    .await?;
    for row in rows {
        let Some(rank) = candidates
            .iter()
            .position(|candidate| candidate == &row.locale)
        else {
            continue;
        };
        let Some(text) = row.value_text.filter(|text| !text.trim().is_empty()) else {
            continue;
        };
        ranked.entry(row.value_id).or_default().insert(rank, text);
    }

    Ok(ranked
        .into_iter()
        .filter_map(|(value_id, by_locale)| {
            let text = by_locale.into_values().next()?;
            Some((value_id, text))
        })
        .collect())
}

async fn load_value_options<C>(
    db: &C,
    value_ids: &[Uuid],
    limit: Option<usize>,
) -> CommerceResult<HashMap<Uuid, Vec<StorefrontAttributeValueOptionRow>>>
where
    C: ConnectionTrait,
{
    if value_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let backend = db.get_database_backend();
    let (predicate, values) = if backend == DbBackend::Postgres && limit.is_some() {
        // Search's bounded batches vary in size. One UUID-array parameter
        // keeps the same statement shape and membership semantics.
        (
            "pavo.value_id = ANY($1::uuid[])".to_owned(),
            vec![value_ids.to_vec().into()],
        )
    } else {
        let mut values = Vec::<sea_orm::Value>::new();
        let ids = value_ids
            .iter()
            .map(|value_id| {
                values.push((*value_id).into());
                sql_placeholder(backend, values.len())
            })
            .collect::<Vec<_>>()
            .join(", ");
        (format!("pavo.value_id IN ({ids})"), values)
    };

    let rank = if limit.is_some() {
        // A partition that reaches limit + 1 is rejected in Rust. It never
        // publishes a prefix, so only the final, successful rows need the
        // canonical option sort; the overflow witness needs no total order.
        ", ROW_NUMBER() OVER (PARTITION BY pav.product_id) AS row_num"
    } else {
        ""
    };
    let select = format!(
        "SELECT pav.product_id, pavo.value_id, pavo.option_id,
                pao.code AS option_code, pao.position AS option_position{rank}
         FROM product_attribute_value_options pavo
         JOIN product_attribute_values pav
           ON pav.id = pavo.value_id AND pav.tenant_id = pavo.tenant_id
         JOIN product_attribute_options pao
           ON pao.id = pavo.option_id AND pao.tenant_id = pav.tenant_id
          AND pao.attribute_id = pav.attribute_id AND pao.archived_at IS NULL
         WHERE {predicate}"
    );
    let select = match limit {
        Some(limit) => format!(
            "SELECT * FROM ({select}) ranked WHERE row_num <= {}",
            limit + 1
        ),
        None => select,
    };
    let rows =
        StorefrontAttributeValueOptionRow::find_by_statement(Statement::from_sql_and_values(
            backend,
            format!("{select} ORDER BY value_id, option_position, option_code, option_id"),
            values,
        ))
        .all(db)
        .await?;
    let mut by_value = HashMap::<Uuid, Vec<StorefrontAttributeValueOptionRow>>::new();
    let mut counts = HashMap::<Uuid, usize>::new();
    for row in rows {
        if let Some(limit) = limit {
            let count = counts.entry(row.product_id).or_default();
            if *count == limit {
                return Err(CommerceError::Validation(
                    "Search root option projection exceeds its read bound".into(),
                ));
            }
            *count += 1;
        }
        by_value.entry(row.value_id).or_default().push(row);
    }
    Ok(by_value)
}

async fn load_option_labels<C>(
    db: &C,
    option_ids: &[Uuid],
    candidates: &[String],
) -> CommerceResult<HashMap<Uuid, String>>
where
    C: ConnectionTrait,
{
    if option_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut unique = Vec::with_capacity(option_ids.len());
    let mut seen = HashSet::with_capacity(option_ids.len());
    for option_id in option_ids {
        if seen.insert(*option_id) {
            unique.push(*option_id);
        }
    }

    let backend = db.get_database_backend();
    let mut values = Vec::<sea_orm::Value>::new();
    let ids = unique
        .iter()
        .map(|option_id| {
            values.push((*option_id).into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let mut label_values = values;
    let locales = candidates
        .iter()
        .map(|candidate| {
            label_values.push(candidate.clone().into());
            sql_placeholder(backend, label_values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");

    let mut ranked = HashMap::<Uuid, BTreeMap<usize, String>>::new();
    if !candidates.is_empty() {
        let rows =
            StorefrontAttributeOptionLabelRow::find_by_statement(Statement::from_sql_and_values(
                backend,
                format!(
                    r#"
                    SELECT option_id, locale, label
                    FROM product_attribute_option_translations
                    WHERE option_id IN ({ids})
                      AND locale IN ({locales})
                    "#
                ),
                label_values,
            ))
            .all(db)
            .await?;
        for row in rows {
            let Some(rank) = candidates
                .iter()
                .position(|candidate| candidate == &row.locale)
            else {
                continue;
            };
            ranked
                .entry(row.option_id)
                .or_default()
                .insert(rank, row.label);
        }
    }

    Ok(ranked
        .into_iter()
        .filter_map(|(option_id, by_locale)| {
            let label = by_locale.into_values().next()?;
            Some((option_id, label))
        })
        .collect())
}

// Both deliberate degradation paths use the same bounded event; no stored payload is rendered.
fn record_attribute_projection_skip(
    row: &StorefrontAttributeValueRow,
    reason: &'static str,
    expected: &'static str,
) {
    tracing::warn!(
        owner = "rustok_product",
        operation = "storefront_product_attributes",
        boundary = "product_storefront_attribute_projection",
        reason,
        expected,
        value_id_non_nil = !row.id.is_nil(),
        attribute_id_non_nil = !row.attribute_id.is_nil(),
        attribute_code_length = row.code.chars().count(),
        stored_type_length = row.value_type.chars().count(),
        is_localized = row.is_localized,
        "storefront attribute projection omitted an unsupported or missing value"
    );
}

fn parse_storefront_value_type(row: &StorefrontAttributeValueRow) -> Option<AttributeValueType> {
    match AttributeValueType::from_storage(&row.value_type) {
        Ok(value_type) => Some(value_type),
        Err(_) => {
            record_attribute_projection_skip(row, "unsupported_type", "supported_attribute_type");
            None
        }
    }
}

/// Formats one scalar (non-dictionary) value for display.
///
/// Returns `None` for a stored value that does not match its declared type: a storefront read
/// must not fail because one row is inconsistent, so the value is dropped and logged instead.
fn format_scalar_value(
    row: &StorefrontAttributeValueRow,
    value_type: AttributeValueType,
    localized_texts: &HashMap<Uuid, String>,
) -> Option<String> {
    let missing = |expected: &'static str| {
        record_attribute_projection_skip(row, "missing_scalar", expected);
        None
    };

    match value_type {
        AttributeValueType::Text | AttributeValueType::Textarea | AttributeValueType::Richtext
            if row.is_localized =>
        {
            localized_texts
                .get(&row.id)
                .cloned()
                .or_else(|| {
                    row.value_text
                        .clone()
                        .filter(|text| !text.trim().is_empty())
                })
                .or_else(|| missing("localized text"))
        }
        AttributeValueType::Text | AttributeValueType::Textarea | AttributeValueType::Richtext => {
            row.value_text
                .clone()
                .filter(|text| !text.trim().is_empty())
                .or_else(|| missing("text"))
        }
        AttributeValueType::Integer => row
            .value_integer
            .map(|value| value.to_string())
            .or_else(|| missing("integer")),
        AttributeValueType::Decimal => row
            .value_decimal
            .map(|value| value.normalize().to_string())
            .or_else(|| missing("decimal")),
        AttributeValueType::Boolean => row
            .value_boolean
            .map(|value| if value { "true" } else { "false" }.to_string())
            .or_else(|| missing("boolean")),
        AttributeValueType::Date => row
            .value_date
            .map(|value| value.format("%Y-%m-%d").to_string())
            .or_else(|| missing("date")),
        AttributeValueType::Datetime => row
            .value_datetime
            .map(|value| value.to_rfc3339())
            .or_else(|| missing("datetime")),
        // Dictionary types are resolved through the option dictionary; JSON never reaches here.
        AttributeValueType::Select | AttributeValueType::Multiselect | AttributeValueType::Json => {
            None
        }
    }
}

#[cfg(test)]
mod search_root_label_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires an isolated RUSTOK_INDEX_TEST_DATABASE_URL PostgreSQL database"]
    async fn ranked_option_cap_and_canonical_order_survive_array_binding() {
        use sea_orm::{Database, TransactionTrait};

        let url = std::env::var("RUSTOK_INDEX_TEST_DATABASE_URL").expect("explicit test database");
        let db = Database::connect(&url).await.unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        let tx = db.begin().await.unwrap();
        let [
            tenant,
            foreign,
            product_a,
            product_b,
            attribute,
            another_attribute,
            a,
            b,
            c,
            blue,
            red,
            blue_tie,
            archived,
            wrong_attribute,
            wrong_tenant,
        ] = std::array::from_fn(|_| Uuid::new_v4());
        tx.execute_unprepared(&format!(
            r#"
            CREATE TEMP TABLE product_attribute_values (
                id uuid PRIMARY KEY, tenant_id uuid, product_id uuid, attribute_id uuid
            );
            CREATE TEMP TABLE product_attribute_options (
                id uuid PRIMARY KEY, tenant_id uuid, attribute_id uuid, position integer,
                code text, archived_at timestamptz
            );
            CREATE TEMP TABLE product_attribute_value_options (
                tenant_id uuid, value_id uuid, option_id uuid, PRIMARY KEY (value_id, option_id)
            );
            INSERT INTO product_attribute_values VALUES
              ('{a}', '{tenant}', '{product_a}', '{attribute}'),
              ('{b}', '{tenant}', '{product_b}', '{attribute}'),
              ('{c}', '{tenant}', '{product_a}', '{attribute}');
            INSERT INTO product_attribute_options VALUES
              ('{red}', '{tenant}', '{attribute}', 1, 'red', NULL),
              ('{blue}', '{tenant}', '{attribute}', 1, 'blue', NULL),
              ('{blue_tie}', '{tenant}', '{attribute}', 1, 'blue', NULL),
              ('{archived}', '{tenant}', '{attribute}', 0, 'archived', now()),
              ('{wrong_attribute}', '{tenant}', '{another_attribute}', 0, 'wrong-attribute', NULL),
              ('{wrong_tenant}', '{foreign}', '{attribute}', 0, 'wrong-tenant', NULL);
            INSERT INTO product_attribute_value_options VALUES
              ('{tenant}', '{a}', '{red}'), ('{tenant}', '{a}', '{blue}'),
              ('{tenant}', '{a}', '{blue_tie}'), ('{tenant}', '{a}', '{archived}'),
              ('{tenant}', '{a}', '{wrong_attribute}'), ('{foreign}', '{a}', '{wrong_tenant}'),
              ('{tenant}', '{b}', '{wrong_tenant}'),
              ('{tenant}', '{b}', '{blue}'), ('{tenant}', '{c}', '{red}');
        "#
        ))
        .await
        .unwrap();
        let options = load_value_options(&tx, &[b, a, a], Some(3)).await.unwrap();
        let mut blue_ids = [blue, blue_tie];
        blue_ids.sort_unstable();
        assert_eq!(
            options[&a]
                .iter()
                .map(|option| option.option_id)
                .collect::<Vec<_>>(),
            [blue_ids[0], blue_ids[1], red]
        );
        assert_eq!(options[&b][0].option_id, blue);
        assert!(matches!(
            load_value_options(&tx, &[a, b, c], Some(3)).await,
            Err(CommerceError::Validation(message)) if message.contains("exceeds its read bound")
        ));
        assert!(
            load_value_options(&tx, &[], Some(3))
                .await
                .unwrap()
                .is_empty()
        );
        tx.rollback().await.unwrap();
    }

    #[test]
    fn dictionary_reuses_known_absence_and_reloads_on_retention_overflow() {
        let mut dictionary = SearchRootLabels::default();
        let ids: Vec<_> = (1..=SEARCH_ROOT_LABEL_BATCH)
            .map(|id| Uuid::from_u128(id as u128))
            .collect();
        assert_eq!(dictionary.missing(&ids), ids);
        dictionary.record(&ids, HashMap::from([(ids[0], "Color".into())]));
        assert!(dictionary.missing(&[ids[0], ids[1]]).is_empty());
        assert!(!dictionary.labels.contains_key(&ids[1]));

        let next = [ids[0], Uuid::from_u128(SEARCH_ROOT_LABEL_BATCH as u128 + 1)];
        assert_eq!(dictionary.missing(&next), next);
        assert!(dictionary.labels.is_empty());
        dictionary.record(&next, HashMap::from([(next[1], "Size".into())]));
        assert!(dictionary.missing(&next).is_empty());
        assert_eq!(dictionary.labels[&next[1]], "Size");
    }
}

#[cfg(test)]
mod diagnostic_projection_tests {
    use super::*;

    fn row() -> StorefrontAttributeValueRow {
        StorefrontAttributeValueRow {
            product_id: Uuid::from_u128(88),
            id: Uuid::new_v4(),
            attribute_id: Uuid::new_v4(),
            code: "private-attribute-code".into(),
            value_type: "text".into(),
            is_localized: false,
            position: 0,
            show_on_storefront: true,
            is_filterable: true,
            is_searchable: false,
            is_sortable: true,
            value_text: None,
            value_integer: None,
            value_decimal: None,
            value_boolean: None,
            value_date: None,
            value_datetime: None,
        }
    }

    #[test]
    fn search_flags_respect_explicit_false_and_true_overrides() {
        let row = row();
        let overrides = crate::services::catalog_schema::AttributeVisibilityOverrides {
            is_filterable: Some(false),
            is_searchable: Some(true),
            is_sortable: Some(false),
            ..Default::default()
        };
        assert_eq!(effective_search_flags(&row, None), (true, false, true));
        assert_eq!(
            effective_search_flags(&row, Some(&overrides)),
            (false, true, false)
        );
    }

    #[test]
    fn search_scalar_keeps_zero_false_and_exact_decimal_without_display_fallback() {
        let mut row = row();
        row.value_integer = Some(0);
        row.value_decimal = Some(Decimal::new(123456789, 8));
        row.value_boolean = Some(false);
        row.value_text = Some("base display only".into());
        row.is_localized = true;
        let mut localized = HashMap::new();
        assert_eq!(
            search_scalar_value(&row, AttributeValueType::Integer, &localized),
            Some(ProductSearchAttributeValue::Integer(0))
        );
        assert_eq!(
            search_scalar_value(&row, AttributeValueType::Decimal, &localized),
            Some(ProductSearchAttributeValue::Decimal(Decimal::new(
                123456789, 8
            )))
        );
        assert_eq!(
            search_scalar_value(&row, AttributeValueType::Boolean, &localized),
            Some(ProductSearchAttributeValue::Boolean(false))
        );
        assert_eq!(
            search_scalar_value(&row, AttributeValueType::Text, &localized),
            None
        );
        localized.insert(row.id, "localized".into());
        assert_eq!(
            search_scalar_value(&row, AttributeValueType::Text, &localized),
            Some(ProductSearchAttributeValue::Text("localized".into()))
        );
    }

    #[test]
    fn unsupported_storage_type_remains_omitted_without_an_error_envelope() {
        let mut value = row();
        value.value_type = "private-unsupported-type".into();
        assert!(parse_storefront_value_type(&value).is_none());
        value.value_type = "text".into();
        assert!(matches!(
            parse_storefront_value_type(&value),
            Some(AttributeValueType::Text)
        ));
        value.value_type = "json".into();
        assert!(matches!(
            parse_storefront_value_type(&value),
            Some(AttributeValueType::Json)
        ));
    }

    #[test]
    fn missing_scalars_remain_omitted() {
        for value_type in [
            AttributeValueType::Text,
            AttributeValueType::Integer,
            AttributeValueType::Decimal,
            AttributeValueType::Boolean,
            AttributeValueType::Date,
            AttributeValueType::Datetime,
        ] {
            assert_eq!(
                format_scalar_value(&row(), value_type, &HashMap::new()),
                None
            );
        }
    }

    #[test]
    fn false_and_zero_are_valid_values_not_missing_data() {
        let mut value = row();
        value.value_boolean = Some(false);
        value.value_integer = Some(0);
        value.value_decimal = Some(Decimal::ZERO);
        for (kind, expected) in [
            (AttributeValueType::Boolean, "false"),
            (AttributeValueType::Integer, "0"),
            (AttributeValueType::Decimal, "0"),
        ] {
            assert_eq!(
                format_scalar_value(&value, kind, &HashMap::new()).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn localized_text_precedes_base_and_blank_base_remains_omitted() {
        let mut value = row();
        value.is_localized = true;
        value.value_text = Some("base".into());
        let translated = HashMap::from([(value.id, "translated".into())]);
        assert_eq!(
            format_scalar_value(&value, AttributeValueType::Text, &translated).as_deref(),
            Some("translated")
        );
        assert_eq!(
            format_scalar_value(&value, AttributeValueType::Text, &HashMap::new()).as_deref(),
            Some("base")
        );
        value.value_text = Some("  ".into());
        assert_eq!(
            format_scalar_value(&value, AttributeValueType::Text, &HashMap::new()),
            None
        );
    }
}

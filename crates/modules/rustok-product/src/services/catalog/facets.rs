//! Storefront catalog facets: per-attribute bucket counts for the current filter set.
//!
//! Facets are computed by the owner so that a consumer never reads Product attribute tables and
//! never re-implements filter semantics. Every bucket count uses exactly the same product filter
//! set as the storefront list (tenant, active and published products, channel visibility,
//! category, exact tag, Brand, price and search) plus every *other* attribute filter. A facet's own
//! filter is excluded, which is the standard "OR within one attribute, AND between attributes"
//! drill-down behaviour.
//!
//! Bucket values are only enumerated for value types whose dictionary is bounded: `select` and
//! `multiselect` buckets are option ids (the same vocabulary `attribute_filters=code=<option id>`
//! accepts), `boolean` buckets are `true`/`false`. Free text and numeric types keep an empty
//! bucket list (`is_enumerable = false`): the UI keeps its value input instead of pretending to
//! enumerate an unbounded domain, and every facet still reports how many products carry a value.

use sea_orm::sea_query::{Alias, Expr, ExprTrait, JoinType, Order, Query};
use sea_orm::{
    Condition, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, FromQueryResult,
    QueryFilter, Statement, sea_query,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Instant,
};
use uuid::Uuid;

use rustok_api::{PLATFORM_FALLBACK_LOCALE, PortContext};

use crate::entities::product::{Entity as ProductEntity, ProductStatus};
use crate::error::{CommerceError, CommerceResult};
use crate::services::catalog_schema::AttributeValueType;

use super::ProductAttributeFilter;
use super::attribute_filters::load_catalog_attribute_filter_conditions;
use super::helpers::{
    begin_catalog_read_snapshot, catalog_sql_deadline, configure_catalog_read_sql,
    load_category_filter_subtree, product_channel_visibility_condition, sql_placeholder,
};
use super::queries::product_title_search_condition;
use super::types::MAX_ATTRIBUTE_FILTERS;

/// Maximum number of facets one request may ask for; mirrors the attribute-filter limit.
pub const MAX_CATALOG_FACETS: usize = MAX_ATTRIBUTE_FILTERS;
/// Maximum number of bucket values one enumerable facet returns.
pub const MAX_CATALOG_FACET_VALUES: usize = rustok_product_ports::MAX_STOREFRONT_FACET_VALUES;

pub use rustok_product_ports::{StorefrontCatalogFacet, StorefrontCatalogFacetValue};

#[derive(Debug, FromQueryResult)]
struct FacetDefinitionRow {
    id: Uuid,
    code: String,
    value_type: String,
    is_localized: bool,
}

#[derive(Debug, FromQueryResult)]
struct FacetAttributeLabelRow {
    attribute_id: Uuid,
    locale: String,
    label: String,
}

#[derive(Debug, FromQueryResult)]
struct FacetOptionLabelRow {
    option_id: Uuid,
    locale: String,
    label: String,
}

#[derive(Debug, FromQueryResult)]
struct FacetOptionCodeRow {
    id: Uuid,
    code: String,
}

#[derive(Debug, FromQueryResult)]
struct FacetOptionBucketRow {
    option_id: Uuid,
    product_count: i64,
}

#[derive(Debug, FromQueryResult)]
struct FacetBooleanBucketRow {
    value_boolean: bool,
    product_count: i64,
}

#[derive(Debug, FromQueryResult)]
struct FacetCountRow {
    product_count: i64,
}

impl super::CatalogService {
    /// Computes storefront facet counts for the requested attribute codes.
    ///
    /// `list_query` carries the current storefront selection; its pagination fields are ignored
    /// because facets describe the whole filtered catalog, not one page.
    #[tracing::instrument(skip(self))]
    pub async fn storefront_catalog_facets(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: &super::StorefrontProductListQuery,
        facet_codes: &[String],
    ) -> CommerceResult<Vec<StorefrontCatalogFacet>> {
        self.storefront_catalog_facets_with_context(
            tenant_id,
            locale,
            fallback_locale,
            public_channel_slug,
            list_query,
            facet_codes,
            None,
            None,
        )
        .await
    }

    pub(crate) async fn storefront_catalog_facets_with_context(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: &super::StorefrontProductListQuery,
        facet_codes: &[String],
        brand_id: Option<Uuid>,
        context: Option<&PortContext>,
    ) -> CommerceResult<Vec<StorefrontCatalogFacet>> {
        let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        super::types::validate_storefront_product_search(list_query.search.as_deref())?;
        super::tags::validate_storefront_product_tag(list_query.tag_id)?;
        super::helpers::validate_storefront_brand(brand_id)?;
        if let Some(filter) = &list_query.price_filter {
            filter
                .validate_against(list_query.currency_code.as_deref())
                .map_err(|_| CommerceError::Validation("Invalid storefront price filter".into()))?;
        }
        load_catalog_facets(
            self,
            context,
            tenant_id,
            locale,
            fallback_locale,
            CatalogFacetScope::Storefront {
                public_channel_slug,
            },
            CatalogFacetFilters {
                search: list_query.search.as_deref(),
                vendor: None,
                category_id: list_query.category_id,
                tag_id: list_query.tag_id,
                brand_id,
                price_filter: list_query.price_filter.as_ref(),
                attribute_filters: list_query.attribute_filters.as_slice(),
            },
            facet_codes,
        )
        .await
    }

    /// Owner-only axis facets; delegates to the shared snapshot operation.
    #[allow(clippy::too_many_arguments)]
    pub async fn storefront_variant_axis_facets(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: &super::StorefrontProductListQuery,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
        attribute_ids: &[Uuid],
        brand_id: Option<Uuid>,
        context: Option<&PortContext>,
    ) -> CommerceResult<Vec<rustok_product_ports::StorefrontVariantAxisFacet>> {
        Ok(self
            .storefront_scoped_catalog_facets(
                tenant_id,
                locale,
                fallback_locale,
                public_channel_slug,
                list_query,
                selection,
                &[],
                attribute_ids,
                brand_id,
                context,
            )
            .await?
            .axis_facets)
    }

    /// Product facets omit only the root filter for their own code. Axis facets
    /// omit only the selected pairs for their own axis UUID. Both populations
    /// use one snapshot and one effective-category admission, not two reads.
    #[allow(clippy::too_many_arguments)]
    pub async fn storefront_scoped_catalog_facets(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: &super::StorefrontProductListQuery,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
        facet_codes: &[String],
        attribute_ids: &[Uuid],
        brand_id: Option<Uuid>,
        context: Option<&PortContext>,
    ) -> CommerceResult<rustok_product_ports::StorefrontScopedCatalogFacets> {
        let codes = normalize_facet_codes(facet_codes)?;
        if attribute_ids.len() > MAX_CATALOG_FACETS
            || attribute_ids.iter().any(Uuid::is_nil)
            || codes.len() + attribute_ids.len() > MAX_CATALOG_FACETS
        {
            return Err(CommerceError::Validation(
                "Invalid scoped facet attributes".into(),
            ));
        }
        if selection.is_empty() && attribute_ids.is_empty() {
            return Ok(rustok_product_ports::StorefrontScopedCatalogFacets {
                product_facets: self
                    .storefront_catalog_facets_with_context(
                        tenant_id,
                        locale,
                        fallback_locale,
                        public_channel_slug,
                        list_query,
                        &codes,
                        brand_id,
                        context,
                    )
                    .await?,
                axis_facets: Vec::new(),
            });
        }
        if list_query.price_filter.is_some() || list_query.probe_price_filter {
            return Err(CommerceError::Validation(
                "Scoped variant axis selection does not yet support catalog price filtering".into(),
            ));
        }
        if self.category_parents_port.is_some() || self.taxonomy_port.is_none() {
            return Err(rustok_core::error::Error::External(
                "Scoped variant axis facets require transaction-bound Taxonomy schema admission"
                    .into(),
            )
            .into());
        }
        super::types::validate_storefront_product_search(list_query.search.as_deref())?;
        super::tags::validate_storefront_product_tag(list_query.tag_id)?;
        super::helpers::validate_storefront_brand(brand_id)?;
        let fallback = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        let deadline =
            catalog_sql_deadline(Instant::now(), context.and_then(|ctx| ctx.deadline_ms));
        let tx = begin_catalog_read_snapshot(&self.db).await?;
        let result = async {
            configure_catalog_read_sql(&tx, deadline).await?;
            let admission = self
                .load_catalog_axis_admission_in(&tx, tenant_id, selection)
                .await?;
            // Validate every root filter, even one later self-excluded by a facet.
            let root_conditions = load_catalog_attribute_filter_conditions(
                &tx,
                tenant_id,
                locale,
                fallback,
                &list_query.attribute_filters,
            )
            .await?;
            let subtree = match list_query.category_id {
                Some(id) => Some(
                    self.storefront_category_subtree_on(&tx, tenant_id, id, context, deadline)
                        .await?,
                ),
                None => None,
            };
            let filters = CatalogFacetFilters {
                search: list_query.search.as_deref(),
                vendor: None,
                category_id: list_query.category_id,
                tag_id: list_query.tag_id,
                brand_id,
                price_filter: None,
                attribute_filters: &list_query.attribute_filters,
            };
            let scope = CatalogFacetScope::Storefront {
                public_channel_slug,
            };
            configure_catalog_read_sql(&tx, deadline).await?;
            let axis_condition = super::attribute_filters::catalog_axis_assignment_condition(
                tx.get_database_backend(),
                tenant_id,
                selection,
            )
            .map(|condition| {
                let required = selection
                    .pairs()
                    .iter()
                    .map(|pair| pair.attribute_id)
                    .collect::<Vec<_>>();
                condition.add(super::attribute_filters::catalog_axis_category_condition(
                    admission.categories_for_attributes(&required),
                ))
            });
            let product_facets = if codes.is_empty() {
                Vec::new()
            } else {
                load_catalog_facets_in_snapshot(
                    &tx,
                    self,
                    deadline,
                    tenant_id,
                    locale,
                    fallback,
                    scope,
                    filters,
                    &codes,
                    subtree.as_deref(),
                    axis_condition.as_ref(),
                )
                .await?
            };
            let axis_facets = load_axis_facets_in_snapshot(
                &tx,
                deadline,
                tenant_id,
                locale,
                fallback,
                scope,
                filters,
                root_conditions,
                subtree.as_deref(),
                selection,
                attribute_ids,
                &admission,
            )
            .await?;
            Ok::<_, CommerceError>(rustok_product_ports::StorefrontScopedCatalogFacets {
                product_facets,
                axis_facets,
            })
        }
        .await;
        match result {
            Ok(facets) => {
                tx.commit().await?;
                Ok(facets)
            }
            Err(error) => {
                tx.rollback().await?;
                Err(error)
            }
        }
    }

    /// Computes admin facet counts for the requested attribute codes.
    ///
    /// The admin scope counts every product of the tenant — drafts and archived rows included —
    /// and narrows to a single lifecycle status only when the admin list does. Search, category and
    /// the *other* attribute filters are shared with the admin list, so a bucket count answers
    /// "what would this admin filter produce if I picked this bucket". Pagination fields of the
    /// list query are ignored: facets describe the whole filtered catalog, not one page.
    #[tracing::instrument(skip(self))]
    pub async fn admin_catalog_facets(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        list_query: &super::AdminProductListQuery,
        vendor: Option<&str>,
        facet_codes: &[String],
    ) -> CommerceResult<Vec<StorefrontCatalogFacet>> {
        let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        super::types::validate_storefront_product_search(list_query.search.as_deref())?;
        let admin_status = list_query.status.map(ProductStatus::from);
        load_catalog_facets(
            self,
            None,
            tenant_id,
            locale,
            fallback_locale,
            CatalogFacetScope::Admin {
                status: admin_status.as_ref(),
            },
            CatalogFacetFilters {
                search: list_query.search.as_deref(),
                vendor: vendor.map(str::trim).filter(|value| !value.is_empty()),
                category_id: list_query.category_id,
                tag_id: None,
                brand_id: None,
                price_filter: None,
                attribute_filters: list_query.attribute_filters.as_slice(),
            },
            facet_codes,
        )
        .await
    }
}

/// Which product population a facet count describes.
///
/// The counting rules below (definitions, buckets, labels, truncation) are identical for both
/// scopes; only the product predicate differs, so the admin grids reuse the storefront machinery
/// instead of growing a second, drifting facet implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CatalogFacetScope<'a> {
    /// Published, channel-visible products: the storefront population.
    Storefront {
        public_channel_slug: Option<&'a str>,
    },
    /// Every product of the tenant, optionally narrowed to one lifecycle status: the admin grids.
    Admin { status: Option<&'a ProductStatus> },
}

/// The catalog filter set a facet count shares with its list query.
#[derive(Clone, Copy, Debug)]
pub(super) struct CatalogFacetFilters<'a> {
    pub search: Option<&'a str>,
    pub vendor: Option<&'a str>,
    pub category_id: Option<Uuid>,
    pub tag_id: Option<Uuid>,
    pub brand_id: Option<Uuid>,
    pub price_filter: Option<&'a crate::StorefrontPriceFilter>,
    pub attribute_filters: &'a [ProductAttributeFilter],
}

#[allow(clippy::too_many_arguments)]
async fn load_axis_facets_in_snapshot(
    db: &DatabaseTransaction,
    deadline: Option<Instant>,
    tenant_id: Uuid,
    locale: &str,
    fallback: &str,
    scope: CatalogFacetScope<'_>,
    filters: CatalogFacetFilters<'_>,
    root_conditions: Vec<Condition>,
    subtree: Option<&[Uuid]>,
    selection: &rustok_product_ports::ProductVariantAxisSelection,
    attribute_ids: &[Uuid],
    admission: &crate::services::catalog_schema_service::policy::CatalogAxisCategoryAdmission,
) -> CommerceResult<Vec<rustok_product_ports::StorefrontVariantAxisFacet>> {
    let root = facet_products_condition(
        db.get_database_backend(),
        tenant_id,
        scope,
        &filters,
        root_conditions,
        subtree,
    );
    let mut seen = HashSet::new();
    let mut facets = Vec::new();
    for &attribute_id in attribute_ids.iter().filter(|id| seen.insert(**id)) {
        configure_catalog_read_sql(db, deadline).await?;
        let definition = FacetDefinitionRow::find_by_statement(Statement::from_sql_and_values(
            db.get_database_backend(),
            "SELECT id, code, value_type, is_localized FROM product_attributes WHERE tenant_id = $1 AND id = $2 AND archived_at IS NULL AND is_filterable = TRUE AND value_type = 'select' AND scope IN ('variant', 'both')",
            vec![tenant_id.into(), attribute_id.into()],
        )).one(db).await?.ok_or_else(|| CommerceError::Validation(
            "Axis facet attribute is not available".into(),
        ))?;
        let other = selection.without_axis(attribute_id);
        let mut required = other
            .pairs()
            .iter()
            .map(|pair| pair.attribute_id)
            .collect::<Vec<_>>();
        required.push(attribute_id);
        let categories = admission.categories_for_attributes(&required);
        let mut condition =
            root.clone()
                .add(super::attribute_filters::catalog_axis_category_condition(
                    categories,
                ));
        condition = condition.add(super::attribute_filters::catalog_axis_bucket_condition(
            db.get_database_backend(),
            tenant_id,
            &other,
            attribute_id,
        ));
        configure_catalog_read_sql(db, deadline).await?;
        let (total_products, mut buckets) =
            aggregate_axis_facet(db, attribute_id, &condition).await?;
        let is_truncated = buckets.len() > MAX_CATALOG_FACET_VALUES;
        buckets.truncate(MAX_CATALOG_FACET_VALUES);
        let ids = buckets.iter().map(|row| row.option_id).collect::<Vec<_>>();
        configure_catalog_read_sql(db, deadline).await?;
        let labels = if ids.is_empty() {
            HashMap::new()
        } else {
            load_facet_option_labels(db, &ids, locale, fallback).await?
        };
        let attribute_labels =
            load_facet_attribute_labels(db, &[definition.id], locale, fallback).await?;
        facets.push(rustok_product_ports::StorefrontVariantAxisFacet {
            attribute_id,
            label: attribute_labels
                .get(&attribute_id)
                .cloned()
                .unwrap_or_else(|| definition.code.clone()),
            code: definition.code,
            total_products,
            is_truncated,
            values: buckets
                .into_iter()
                .map(|row| StorefrontCatalogFacetValue {
                    value: row.option_id.to_string(),
                    label: labels
                        .get(&row.option_id)
                        .cloned()
                        .unwrap_or_else(|| row.option_id.to_string()),
                    count: std::cmp::max(row.product_count, 0) as u64,
                })
                .collect(),
        });
    }
    Ok(facets)
}

/// Counts the requested facets under one scope and filter set.
async fn load_catalog_facets(
    catalog: &super::CatalogService,
    context: Option<&PortContext>,
    tenant_id: Uuid,
    locale: &str,
    fallback_locale: &str,
    scope: CatalogFacetScope<'_>,
    filters: CatalogFacetFilters<'_>,
    facet_codes: &[String],
) -> CommerceResult<Vec<StorefrontCatalogFacet>> {
    let deadline = catalog_sql_deadline(Instant::now(), context.and_then(|ctx| ctx.deadline_ms));
    let codes = normalize_facet_codes(facet_codes)?;
    if codes.is_empty() {
        return Ok(Vec::new());
    }

    // SQL parts of one facet result must describe the same committed state:
    // a dictionary or channel change between queries cannot mix old and new counts.
    let tx = begin_catalog_read_snapshot(&catalog.db).await?;
    let facets = async {
        // Resolve once inside the Product snapshot. Storefront uses the same
        // selected Taxonomy provider as the list; admin stays on its native path.
        let category_subtree = match (filters.category_id, scope) {
            (Some(category_id), CatalogFacetScope::Storefront { .. }) => Some(
                catalog
                    .storefront_category_subtree_on(&tx, tenant_id, category_id, context, deadline)
                    .await?,
            ),
            (Some(category_id), CatalogFacetScope::Admin { .. }) => {
                let taxonomy = catalog.taxonomy();
                Some(
                    load_category_filter_subtree(&tx, taxonomy.as_ref(), tenant_id, category_id)
                        .await?,
                )
            }
            (None, _) => None,
        };
        load_catalog_facets_in_snapshot(
            &tx,
            catalog,
            deadline,
            tenant_id,
            locale,
            fallback_locale,
            scope,
            filters,
            &codes,
            category_subtree.as_deref(),
            None,
        )
        .await
    }
    .await;
    match facets {
        Ok(facets) => {
            tx.commit().await?;
            Ok(facets)
        }
        Err(error) => {
            tx.rollback().await?;
            Err(error)
        }
    }
}

async fn load_catalog_facets_in_snapshot(
    db: &DatabaseTransaction,
    catalog: &super::CatalogService,
    deadline: Option<Instant>,
    tenant_id: Uuid,
    locale: &str,
    fallback_locale: &str,
    scope: CatalogFacetScope<'_>,
    filters: CatalogFacetFilters<'_>,
    codes: &[String],
    category_subtree: Option<&[Uuid]>,
    axis_condition: Option<&Condition>,
) -> CommerceResult<Vec<StorefrontCatalogFacet>> {
    configure_catalog_read_sql(db, deadline).await?;
    let definitions = load_facet_definitions(db, tenant_id, codes).await?;
    configure_catalog_read_sql(db, deadline).await?;
    let attribute_ids = definitions
        .iter()
        .map(|definition| definition.id)
        .collect::<Vec<_>>();
    let labels = load_facet_attribute_labels(db, &attribute_ids, locale, fallback_locale).await?;

    // A drill-down facet omits its own attribute. Price eligibility must
    // therefore cover their shared non-attribute population, never just the
    // Product grid's selected attribute buckets or its current page.
    let price_membership =
        if let Some(filter) = filters.price_filter.filter(|_| !definitions.is_empty()) {
            let CatalogFacetScope::Storefront {
                public_channel_slug,
            } = scope
            else {
                return Err(CommerceError::Validation(
                    "Price filtering is storefront-only".into(),
                ));
            };
            let candidates = ProductEntity::find().filter(facet_products_condition(
                db.get_database_backend(),
                tenant_id,
                scope,
                &filters,
                Vec::new(),
                category_subtree,
            ));
            let prices = catalog
                .match_storefront_price_filter(
                    db,
                    tenant_id,
                    candidates,
                    public_channel_slug,
                    filter,
                    deadline,
                )
                .await?;
            Some(super::queries::storefront_price_membership(&prices))
        } else {
            None
        };

    let mut facets = Vec::with_capacity(definitions.len());
    let mut option_ids = Vec::<Uuid>::new();
    let mut option_bucket_slots = Vec::<(usize, Vec<Uuid>)>::new();

    for definition in &definitions {
        let value_type =
            AttributeValueType::from_storage(&definition.value_type).map_err(|_| {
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

        let other_filters = root_filters_without_facet(filters.attribute_filters, &definition.code);
        configure_catalog_read_sql(db, deadline).await?;
        let other_conditions = load_catalog_attribute_filter_conditions(
            db,
            tenant_id,
            locale,
            fallback_locale,
            other_filters.as_slice(),
        )
        .await?;
        let mut products_condition = facet_products_condition(
            db.get_database_backend(),
            tenant_id,
            scope,
            &filters,
            other_conditions,
            category_subtree,
        );

        configure_catalog_read_sql(db, deadline).await?;
        if let Some(membership) = &price_membership {
            products_condition = products_condition.add(membership.clone());
        }
        if let Some(axis_condition) = axis_condition {
            products_condition = products_condition.add(axis_condition.clone());
        }
        let total_products = count_facet_total(db, &definition.id, &products_condition).await?;

        let is_enumerable = value_type.is_enumerable_facet();
        let mut values = Vec::new();
        let mut is_truncated = false;
        if is_enumerable {
            configure_catalog_read_sql(db, deadline).await?;
            let buckets = aggregate_facet_buckets(db, definition, &products_condition).await?;
            let mut collected = Vec::with_capacity(buckets.len());
            let mut slot_option_ids = Vec::new();
            for (bucket, count) in buckets {
                if collected.len() == MAX_CATALOG_FACET_VALUES {
                    is_truncated = true;
                    break;
                }
                if let Ok(option_id) = Uuid::parse_str(&bucket) {
                    option_ids.push(option_id);
                    slot_option_ids.push(option_id);
                }
                collected.push((bucket, count));
            }
            let slot = facets.len();
            option_bucket_slots.push((slot, slot_option_ids));
            values = collected
                .into_iter()
                .map(|(value, count)| StorefrontCatalogFacetValue {
                    // Dictionary buckets get their localized label below; a bucket without a
                    // dictionary entry (boolean) keeps its raw value as the label.
                    label: value.clone(),
                    value,
                    count,
                })
                .collect();
        }

        facets.push(StorefrontCatalogFacet {
            applied_brand_id: filters.brand_id,
            applied_price_filter: filters.price_filter.cloned(),
            code: definition.code.clone(),
            label: labels
                .get(&definition.id)
                .cloned()
                .unwrap_or_else(|| definition.code.clone()),
            value_type: definition.value_type.clone(),
            is_localized: definition.is_localized,
            is_enumerable,
            is_truncated,
            values,
            total_products,
        });
    }

    if !option_ids.is_empty() {
        configure_catalog_read_sql(db, deadline).await?;
        let option_labels =
            load_facet_option_labels(db, &option_ids, locale, fallback_locale).await?;
        for (slot, ids) in option_bucket_slots {
            if let Some(facet) = facets.get_mut(slot) {
                for (value, option_id) in facet.values.iter_mut().zip(ids) {
                    if let Some(label) = option_labels.get(&option_id) {
                        value.label = label.clone();
                    }
                }
            }
        }
    }

    Ok(facets)
}

/// Validates, trims and de-duplicates the requested facet codes, keeping the caller's order.
fn normalize_facet_codes(facet_codes: &[String]) -> CommerceResult<Vec<String>> {
    let mut seen = HashSet::with_capacity(facet_codes.len());
    let mut codes = Vec::with_capacity(facet_codes.len());
    for raw in facet_codes {
        let code = raw.trim();
        if code.is_empty() {
            return Err(CommerceError::Validation(
                "facet codes must not be empty".to_string(),
            ));
        }
        if code.chars().count() > 128 {
            return Err(CommerceError::Validation(
                "facet codes must be max 128 characters".to_string(),
            ));
        }
        let normalized = code.to_ascii_lowercase();
        if !seen.insert(normalized) {
            continue;
        }
        if codes.len() == MAX_CATALOG_FACETS {
            return Err(CommerceError::Validation(format!(
                "facets support at most {MAX_CATALOG_FACETS} attributes"
            )));
        }
        codes.push(code.to_string());
    }
    Ok(codes)
}

async fn load_facet_definitions(
    db: &impl ConnectionTrait,
    tenant_id: Uuid,
    codes: &[String],
) -> CommerceResult<Vec<FacetDefinitionRow>> {
    let backend = db.get_database_backend();
    let mut values = vec![tenant_id.into()];
    let placeholders = codes
        .iter()
        .enumerate()
        .map(|(index, code)| {
            values.push(code.to_ascii_lowercase().into());
            sql_placeholder(backend, index + 2)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let tenant_placeholder = sql_placeholder(backend, 1);
    let rows = FacetDefinitionRow::find_by_statement(Statement::from_sql_and_values(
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
    .await?;

    let resolved = rows
        .into_iter()
        .map(|row| (row.code.to_ascii_lowercase(), row))
        .collect::<HashMap<_, _>>();
    let mut definitions = Vec::with_capacity(codes.len());
    for code in codes {
        let definition = resolved.get(&code.to_ascii_lowercase()).ok_or_else(|| {
            CommerceError::Validation(format!(
                "attribute {code} is not available as a product filter"
            ))
        })?;
        definitions.push(FacetDefinitionRow {
            id: definition.id,
            code: definition.code.clone(),
            value_type: definition.value_type.clone(),
            is_localized: definition.is_localized,
        });
    }
    Ok(definitions)
}

/// Loads the facet label of every requested attribute, preferring `facet_label` over `label`,
/// then the requested locale over the fallback locale, then the attribute code.
pub(super) async fn load_facet_attribute_labels(
    db: &impl ConnectionTrait,
    attribute_ids: &[Uuid],
    locale: &str,
    fallback_locale: &str,
) -> CommerceResult<HashMap<Uuid, String>> {
    let locale = locale.trim();
    let fallback_locale = fallback_locale.trim();
    let candidates = locale_candidates(locale, fallback_locale);
    if attribute_ids.is_empty() || candidates.is_empty() {
        return Ok(HashMap::new());
    }

    let backend = db.get_database_backend();
    let mut values = Vec::<sea_orm::Value>::new();
    let id_placeholders = attribute_ids
        .iter()
        .map(|attribute_id| {
            values.push((*attribute_id).into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let locale_placeholders = candidates
        .iter()
        .map(|candidate| {
            values.push(candidate.clone().into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");

    let rows = FacetAttributeLabelRow::find_by_statement(Statement::from_sql_and_values(
        backend,
        format!(
            r#"
            SELECT attribute_id, locale, COALESCE(facet_label, label) AS label
            FROM product_attribute_translations
            WHERE attribute_id IN ({id_placeholders})
              AND locale IN ({locale_placeholders})
            "#
        ),
        values,
    ))
    .all(db)
    .await?;

    let mut by_attribute = HashMap::<Uuid, BTreeMap<usize, String>>::new();
    for row in rows {
        let Some(rank) = candidates
            .iter()
            .position(|candidate| candidate == &row.locale)
        else {
            continue;
        };
        by_attribute
            .entry(row.attribute_id)
            .or_default()
            .insert(rank, row.label);
    }

    Ok(by_attribute
        .into_iter()
        .filter_map(|(attribute_id, labels)| {
            labels
                .into_iter()
                .next()
                .map(|(_, label)| (attribute_id, label))
        })
        .collect())
}

async fn load_facet_option_labels(
    db: &impl ConnectionTrait,
    option_ids: &[Uuid],
    locale: &str,
    fallback_locale: &str,
) -> CommerceResult<HashMap<Uuid, String>> {
    let candidates = locale_candidates(locale.trim(), fallback_locale.trim());
    let backend = db.get_database_backend();
    let mut values = Vec::<sea_orm::Value>::new();
    let id_placeholders = option_ids
        .iter()
        .map(|option_id| {
            values.push((*option_id).into());
            sql_placeholder(backend, values.len())
        })
        .collect::<Vec<_>>()
        .join(", ");

    let mut labels = HashMap::<Uuid, BTreeMap<usize, String>>::new();
    if !candidates.is_empty() {
        let mut label_values = values.clone();
        let locale_placeholders = candidates
            .iter()
            .map(|candidate| {
                label_values.push(candidate.clone().into());
                sql_placeholder(backend, label_values.len())
            })
            .collect::<Vec<_>>()
            .join(", ");
        let rows = FacetOptionLabelRow::find_by_statement(Statement::from_sql_and_values(
            backend,
            format!(
                r#"
                SELECT option_id, locale, label
                FROM product_attribute_option_translations
                WHERE option_id IN ({id_placeholders})
                  AND locale IN ({locale_placeholders})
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
            labels
                .entry(row.option_id)
                .or_default()
                .insert(rank, row.label);
        }
    }

    // Active options without a translation row fall back to the dictionary code so a bucket is
    // never rendered as a raw identifier when the dictionary still knows the option.
    let missing = option_ids
        .iter()
        .filter(|option_id| !labels.contains_key(option_id))
        .copied()
        .collect::<Vec<_>>();
    let mut resolved = labels
        .into_iter()
        .filter_map(|(option_id, by_locale)| {
            by_locale
                .into_iter()
                .next()
                .map(|(_, label)| (option_id, label))
        })
        .collect::<HashMap<_, _>>();
    if !missing.is_empty() {
        let mut code_values = Vec::<sea_orm::Value>::new();
        let missing_placeholders = missing
            .iter()
            .map(|option_id| {
                code_values.push((*option_id).into());
                sql_placeholder(backend, code_values.len())
            })
            .collect::<Vec<_>>()
            .join(", ");
        let rows = FacetOptionCodeRow::find_by_statement(Statement::from_sql_and_values(
            backend,
            format!(
                r#"
                SELECT id, code
                FROM product_attribute_options
                WHERE id IN ({missing_placeholders})
                "#
            ),
            code_values,
        ))
        .all(db)
        .await?;
        for row in rows {
            resolved.insert(row.id, row.code);
        }
    }

    Ok(resolved)
}

/// Locale candidates in resolution order: requested, then fallback (when different).
///
/// Shared with the storefront attribute projection: both read the owner's translation tables and
/// must resolve a locale the same way.
pub(super) fn locale_candidates(locale: &str, fallback_locale: &str) -> Vec<String> {
    let mut candidates = Vec::with_capacity(2);
    if !locale.is_empty() {
        candidates.push(locale.to_string());
    }
    if !fallback_locale.is_empty() && fallback_locale != locale {
        candidates.push(fallback_locale.to_string());
    }
    candidates
}

/// Canonical storage literal of one lifecycle status.
///
/// The literal comes from a typed enum and never from request text, which keeps the inline
/// comparison safe while staying portable: PostgreSQL stores the column as `product_status_enum`,
/// so a bound text parameter would not resolve, and the same SQL must also run on the SQLite test
/// schema.
fn facet_status_literal(status: &ProductStatus) -> &'static str {
    match status {
        ProductStatus::Draft => "draft",
        ProductStatus::Active => "active",
        ProductStatus::Archived => "archived",
    }
}

/// Builds the product population a facet count describes for the given scope.
fn facet_scope_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    scope: CatalogFacetScope<'_>,
) -> Condition {
    let mut condition = Condition::all().add(Expr::cust_with_values(
        format!("products.tenant_id = {}", sql_placeholder(backend, 1)),
        vec![sea_orm::Value::from(tenant_id)],
    ));
    match scope {
        CatalogFacetScope::Storefront {
            public_channel_slug,
        } => {
            condition = condition
                .add(Expr::cust("products.status = 'active'"))
                .add(Expr::cust("products.published_at IS NOT NULL"))
                .add(product_channel_visibility_condition(
                    backend,
                    public_channel_slug,
                ));
        }
        CatalogFacetScope::Admin { status } => {
            // No status filter means "every lifecycle status", which is what an unfiltered admin
            // grid shows; a set one is narrowed by the literal above.
            if let Some(status) = status {
                condition = condition.add(Expr::cust(format!(
                    "products.status = '{}'",
                    facet_status_literal(status)
                )));
            }
        }
    }
    condition
}

/// Builds the product filter set shared by every facet query.
///
/// `other_conditions` are the already-resolved attribute-filter conditions of every *other*
/// selected attribute.
fn facet_products_condition(
    backend: DbBackend,
    tenant_id: Uuid,
    scope: CatalogFacetScope<'_>,
    filters: &CatalogFacetFilters<'_>,
    other_conditions: Vec<Condition>,
    category_subtree: Option<&[Uuid]>,
) -> Condition {
    let mut condition = facet_scope_condition(backend, tenant_id, scope);
    if let Some(brand_id) = filters.brand_id {
        condition = condition.add(super::helpers::storefront_brand_condition(
            tenant_id, brand_id,
        ));
    }
    if let Some(tag_id) = filters.tag_id {
        condition = condition.add(super::tags::storefront_product_tag_condition(
            tenant_id, tag_id,
        ));
    }
    if let Some(subtree) = category_subtree {
        if subtree.is_empty() {
            // Unknown or deleted category: the filter matches no products.
            condition = condition.add(Expr::cust("1 = 0"));
        } else {
            let placeholders = subtree
                .iter()
                .enumerate()
                .map(|(index, _)| sql_placeholder(backend, index + 1))
                .collect::<Vec<_>>()
                .join(", ");
            condition = condition.add(Expr::cust_with_values(
                format!("products.primary_category_id IN ({placeholders})"),
                subtree
                    .iter()
                    .map(|id| sea_orm::Value::from(*id))
                    .collect::<Vec<_>>(),
            ));
        }
    }
    if let Some(vendor) = filters
        .vendor
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        condition =
            condition.add(Expr::col((Alias::new("products"), Alias::new("vendor"))).eq(vendor));
    }
    if let Some(search) = super::types::effective_product_title_search(filters.search) {
        condition = condition.add(product_title_search_condition(backend, tenant_id, search));
    }
    for other in other_conditions {
        condition = condition.add(other);
    }
    condition
}

/// Count the complete root population and each actual option bucket in SQL.
/// The same correlated predicate supplies both totals; no pagination or SKU
/// multiplicity can change the number of distinct Product identities.
async fn aggregate_axis_facet(
    db: &impl ConnectionTrait,
    attribute_id: Uuid,
    condition: &Condition,
) -> CommerceResult<(u64, Vec<FacetOptionBucketRow>)> {
    let mut base = Query::select();
    base.from(Alias::new("products"))
        .join_as(JoinType::InnerJoin, Alias::new("product_variants"), Alias::new("axis_variant"),
            Expr::cust("axis_variant.product_id = products.id AND axis_variant.tenant_id = products.tenant_id"))
        .join_as(JoinType::InnerJoin, Alias::new("product_variant_attribute_values"), Alias::new("facet_value"),
            Expr::cust("facet_value.variant_id = axis_variant.id AND facet_value.tenant_id = axis_variant.tenant_id AND facet_value.detached_at IS NULL"))
        .join_as(JoinType::InnerJoin, Alias::new("product_variant_attribute_value_options"), Alias::new("facet_selected"),
            Expr::cust("facet_selected.value_id = facet_value.id AND facet_selected.tenant_id = facet_value.tenant_id"))
        .and_where(Expr::col((Alias::new("facet_value"), Alias::new("attribute_id"))).eq(attribute_id))
        .cond_where(condition.clone());
    let backend = db.get_database_backend();
    let mut total = base.clone();
    total.expr_as(
        Expr::cust("COUNT(DISTINCT products.id)"),
        Alias::new("product_count"),
    );
    let total = FacetCountRow::find_by_statement(backend.build(&total))
        .one(db)
        .await?
        .ok_or_else(|| {
            CommerceError::Database(sea_orm::DbErr::Custom("Axis facet total missing".into()))
        })?;
    base.column((Alias::new("facet_selected"), Alias::new("option_id")))
        .expr_as(
            Expr::cust("COUNT(DISTINCT products.id)"),
            Alias::new("product_count"),
        )
        .group_by_col((Alias::new("facet_selected"), Alias::new("option_id")))
        .order_by_expr(Expr::cust("product_count"), Order::Desc)
        .order_by(
            (Alias::new("facet_selected"), Alias::new("option_id")),
            Order::Asc,
        )
        .limit(MAX_CATALOG_FACET_VALUES as u64 + 1);
    let buckets = FacetOptionBucketRow::find_by_statement(backend.build(&base))
        .all(db)
        .await?;
    Ok((std::cmp::max(total.product_count, 0) as u64, buckets))
}

fn root_filters_without_facet(
    filters: &[ProductAttributeFilter],
    code: &str,
) -> Vec<ProductAttributeFilter> {
    filters
        .iter()
        .filter(|filter| !filter.code.eq_ignore_ascii_case(code))
        .cloned()
        .collect()
}

/// Attributes whose bucket vocabulary is bounded and therefore enumerable for a storefront UI.
trait EnumerableFacet {
    fn is_enumerable_facet(&self) -> bool;
}

impl EnumerableFacet for AttributeValueType {
    fn is_enumerable_facet(&self) -> bool {
        matches!(self, Self::Select | Self::Multiselect | Self::Boolean)
    }
}

async fn count_facet_total(
    db: &impl ConnectionTrait,
    attribute_id: &Uuid,
    products_condition: &Condition,
) -> CommerceResult<u64> {
    let mut query = facet_base_query(db.get_database_backend(), attribute_id);
    query
        .expr_as(
            Expr::cust("COUNT(DISTINCT products.id)"),
            Alias::new("product_count"),
        )
        .cond_where(products_condition.clone());
    let statement = db.get_database_backend().build(&query);
    let row = FacetCountRow::find_by_statement(statement).one(db).await?;
    Ok(row
        .map(|row| std::cmp::Ord::max(row.product_count, 0) as u64)
        .unwrap_or(0))
}

async fn aggregate_facet_buckets(
    db: &impl ConnectionTrait,
    definition: &FacetDefinitionRow,
    products_condition: &Condition,
) -> CommerceResult<Vec<(String, u64)>> {
    let value_type = AttributeValueType::from_storage(&definition.value_type).map_err(|_| {
        CommerceError::Validation(format!(
            "attribute {} has an unsupported stored value type",
            definition.code
        ))
    })?;

    let backend = db.get_database_backend();
    let pav = Alias::new("facet_pav");
    let mut query = facet_base_query(backend, &definition.id);
    // Buckets are selected as their native column types and rendered to strings in Rust: casting
    // a uuid column to text would depend on the backend's storage encoding, and the same SQL runs
    // on PostgreSQL and the portable SQLite test schema.
    let buckets = match value_type {
        AttributeValueType::Select | AttributeValueType::Multiselect => {
            let pavo = Alias::new("facet_pavo");
            let pao = Alias::new("facet_pao");
            query
                .column((pavo.clone(), Alias::new("option_id")))
                .expr_as(
                    Expr::cust("COUNT(DISTINCT products.id)"),
                    Alias::new("product_count"),
                )
                .join_as(
                    JoinType::InnerJoin,
                    Alias::new("product_attribute_value_options"),
                    pavo.clone(),
                    Expr::col((pavo.clone(), Alias::new("value_id")))
                        .equals((pav.clone(), Alias::new("id"))),
                )
                .join_as(
                    JoinType::InnerJoin,
                    Alias::new("product_attribute_options"),
                    pao.clone(),
                    Expr::col((pao.clone(), Alias::new("id")))
                        .equals((pavo.clone(), Alias::new("option_id"))),
                )
                // A facet must not advertise an archived, foreign-tenant, or
                // different-attribute option that its own filter cannot select.
                .and_where(
                    Expr::col((pavo.clone(), Alias::new("tenant_id")))
                        .equals((pav.clone(), Alias::new("tenant_id"))),
                )
                .and_where(
                    Expr::col((pao.clone(), Alias::new("tenant_id")))
                        .equals((pav.clone(), Alias::new("tenant_id"))),
                )
                .and_where(
                    Expr::col((pao.clone(), Alias::new("attribute_id")))
                        .equals((pav.clone(), Alias::new("attribute_id"))),
                )
                .and_where(Expr::col((pao, Alias::new("archived_at"))).is_null())
                .group_by_col((pavo.clone(), Alias::new("option_id")))
                .cond_where(products_condition.clone())
                .order_by_expr(Expr::cust("product_count"), Order::Desc)
                .order_by((pavo.clone(), Alias::new("option_id")), Order::Asc)
                // One extra row distinguishes "exactly the limit" from "truncated".
                .limit((MAX_CATALOG_FACET_VALUES as u64) + 1);

            let statement = backend.build(&query);
            FacetOptionBucketRow::find_by_statement(statement)
                .all(db)
                .await?
                .into_iter()
                .map(|row| {
                    (
                        row.option_id.to_string(),
                        std::cmp::Ord::max(row.product_count, 0) as u64,
                    )
                })
                .collect::<Vec<_>>()
        }
        AttributeValueType::Boolean => {
            query
                .column((pav.clone(), Alias::new("value_boolean")))
                .expr_as(
                    Expr::cust("COUNT(DISTINCT products.id)"),
                    Alias::new("product_count"),
                )
                .group_by_col((pav.clone(), Alias::new("value_boolean")))
                .cond_where(products_condition.clone())
                .order_by_expr(Expr::cust("product_count"), Order::Desc)
                .order_by((pav.clone(), Alias::new("value_boolean")), Order::Asc)
                .limit((MAX_CATALOG_FACET_VALUES as u64) + 1);

            let statement = backend.build(&query);
            FacetBooleanBucketRow::find_by_statement(statement)
                .all(db)
                .await?
                .into_iter()
                .map(|row| {
                    (
                        row.value_boolean.to_string(),
                        std::cmp::Ord::max(row.product_count, 0) as u64,
                    )
                })
                .collect::<Vec<_>>()
        }
        _ => Vec::new(),
    };
    Ok(buckets)
}

/// `FROM products JOIN product_attribute_values facet_pav ON ...` with the tenant, attribute and
/// detached-value guard every facet query needs.
fn facet_base_query(backend: DbBackend, attribute_id: &Uuid) -> sea_query::SelectStatement {
    let pav = Alias::new("facet_pav");
    let mut query = Query::select();
    query
        .from(Alias::new("products"))
        .join_as(
            JoinType::InnerJoin,
            Alias::new("product_attribute_values"),
            pav.clone(),
            Expr::col((pav.clone(), Alias::new("product_id")))
                .equals((Alias::new("products"), Alias::new("id"))),
        )
        .and_where(
            Expr::col((pav.clone(), Alias::new("tenant_id")))
                .eq(Expr::col((Alias::new("products"), Alias::new("tenant_id")))),
        )
        .and_where(Expr::cust_with_values(
            format!("facet_pav.attribute_id = {}", sql_placeholder(backend, 1)),
            vec![sea_orm::Value::from(*attribute_id)],
        ))
        .and_where(Expr::col((pav, Alias::new("detached_at"))).is_null());
    query
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_bucket_predicate_correlates_selected_and_bucket_assignments() {
        use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};
        let selection = ProductVariantAxisSelection::try_from(vec![VariantAxisValueInput {
            attribute_id: Uuid::from_u128(3),
            option_id: Uuid::from_u128(31),
        }])
        .unwrap();
        let sql = Query::select()
            .column(Alias::new("id"))
            .from(Alias::new("products"))
            .cond_where(
                super::super::attribute_filters::catalog_axis_bucket_condition(
                    DbBackend::Sqlite,
                    Uuid::from_u128(1),
                    &selection,
                    Uuid::from_u128(4),
                ),
            )
            .to_string(sea_query::SqliteQueryBuilder);
        assert_eq!(sql.matches("pv.id = axis_variant.id").count(), 2);
        assert!(sql.contains("pvao.option_id = facet_selected.option_id"));
        assert!(sql.contains("pvav.detached_at IS NULL"));
    }

    #[test]
    fn scoped_facet_self_exclusion_never_removes_the_other_scope() {
        use rustok_product_ports::{ProductVariantAxisSelection, VariantAxisValueInput};
        let color = Uuid::from_u128(10);
        let size = Uuid::from_u128(20);
        let root = vec![
            ProductAttributeFilter {
                code: "Color".into(),
                value: "cotton-red".into(),
            },
            ProductAttributeFilter {
                code: "material".into(),
                value: "cotton".into(),
            },
        ];
        let axes = ProductVariantAxisSelection::try_from(vec![
            VariantAxisValueInput {
                attribute_id: color,
                option_id: Uuid::from_u128(11),
            },
            VariantAxisValueInput {
                attribute_id: size,
                option_id: Uuid::from_u128(21),
            },
        ])
        .unwrap();
        let remaining_root = root_filters_without_facet(&root, "color");
        assert_eq!(remaining_root, vec![root[1].clone()]);
        assert_eq!(axes.pairs().len(), 2);
        let remaining_axes = axes.without_axis(color);
        assert_eq!(remaining_axes.pairs(), &[axes.pairs()[1].clone()]);
        assert_eq!(root.len(), 2);
        assert_eq!(root[0].code, "Color");
    }

    fn codes(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn facet_codes_are_trimmed_deduplicated_and_bounded() {
        let normalized =
            normalize_facet_codes(&codes(&[" color ", "COLOR", "size"])).expect("valid");
        assert_eq!(normalized, codes(&["color", "size"]));

        assert!(normalize_facet_codes(&codes(&["   "])).is_err());
        assert!(normalize_facet_codes(&codes(&["x".repeat(129).as_str()])).is_err());
        let too_many = (0..=MAX_CATALOG_FACETS)
            .map(|index| format!("code_{index}"))
            .collect::<Vec<_>>();
        let error = normalize_facet_codes(&too_many).expect_err("facet limit");
        assert!(error.to_string().contains("at most"));
    }

    #[test]
    fn only_bounded_dictionaries_are_enumerable() {
        assert!(AttributeValueType::Select.is_enumerable_facet());
        assert!(AttributeValueType::Multiselect.is_enumerable_facet());
        assert!(AttributeValueType::Boolean.is_enumerable_facet());
        assert!(!AttributeValueType::Text.is_enumerable_facet());
        assert!(!AttributeValueType::Integer.is_enumerable_facet());
        assert!(!AttributeValueType::Decimal.is_enumerable_facet());
        assert!(!AttributeValueType::Date.is_enumerable_facet());
        assert!(!AttributeValueType::Json.is_enumerable_facet());
    }

    #[test]
    fn locale_candidates_prefer_the_requested_locale() {
        assert_eq!(locale_candidates("de", "en"), vec!["de", "en"]);
        assert_eq!(locale_candidates("en", "en"), vec!["en"]);
        assert_eq!(locale_candidates("", "en"), vec!["en"]);
    }

    #[test]
    fn bucket_limit_leaves_room_to_detect_truncation() {
        assert_eq!(MAX_CATALOG_FACET_VALUES, 20);
        const { assert!(MAX_CATALOG_FACETS >= 4) };
    }
}

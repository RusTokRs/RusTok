use crate::ports::NativeProductTaxonomyPort;
use std::collections::{BTreeSet, HashMap, HashSet};

use async_trait::async_trait;
use rustok_core::{Error, Result};
use rustok_search_ports::embedded::{
    SearchConsistencyEntry, SearchConsistencyKey, SearchConsistencyReadPort,
};
use rustok_taxonomy_ports::{MAX_PRODUCT_CATEGORY_PARENT_IDS, MAX_TAXONOMY_CATEGORY_DEPTH};
use sea_orm::{ConnectionTrait, DatabaseTransaction, DbBackend, FromQueryResult, Statement};
use uuid::Uuid;

use crate::{CommerceError, CommerceResult, VariantAxisValueResponse};

/// Product-owned localized source inputs, not yet a document-storage or
/// transport contract. They include Variant identities, axis labels and the
/// backorder decision, but never merchant SKU/barcode or combination identity.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchAxisFacts {
    pub tenant_id: Uuid,
    pub product_id: Uuid,
    pub primary_category_id: Option<Uuid>,
    pub locale: String,
    pub channel_slug: Option<String>,
    pub variants: Vec<ProductSearchVariantAxisFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchVariantAxisFacts {
    pub variant_id: Uuid,
    pub source_version: u64,
    pub axis_values: Vec<VariantAxisValueResponse>,
    pub allows_backorder: bool,
}

/// Exact-locale public Product document inputs, from one caller-owned snapshot.
/// `direct_category_ids` are canonical Product assignments; `category_ids` adds
/// active structural/collection ancestors proven by Taxonomy. Virtual-rule
/// evaluation remains separate. Channel-selected base prices and per-SKU
/// availability flags are not personalized quotes or stock reservations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchDocumentFacts {
    pub axes: ProductSearchAxisFacts,
    pub direct_category_ids: Vec<Uuid>,
    pub category_ids: Vec<Uuid>,
    pub root_attributes: Vec<ProductSearchRootAttributeFacts>,
    pub variant_commerce: Vec<ProductSearchVariantCommerceFacts>,
    pub allowed_channel_slugs: Vec<String>,
    pub title: String,
    pub handle: String,
    pub description: Option<String>,
    pub vendor: Option<String>,
    pub meta_title: Option<String>,
    pub meta_description: Option<String>,
    pub published_at: chrono::DateTime<chrono::Utc>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

/// Transaction-bound related-owner inputs for one actual SKU. Inventory counts
/// are deliberately not exported: the proof bit distinguishes a missing channel
/// identity from an explicit zero, while the other flags preserve stock and
/// backorder admission. Base prices follow the document channel but exclude
/// price-list, regional and quantity tiers; they are not a personalized quote.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchVariantCommerceFacts {
    pub variant_id: Uuid,
    pub channel_base_prices: Vec<ProductSearchBasePriceFacts>,
    pub channel_stock_proven: bool,
    pub has_channel_stock: bool,
    pub allows_backorder: bool,
    pub available_to_order: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchBasePriceFacts {
    pub currency_code: String,
    pub amount: rust_decimal::Decimal,
    pub compare_at_amount: Option<rust_decimal::Decimal>,
}

/// Searchable/filterable/sortable root EAV facts. Option identity and the typed
/// scalar are retained separately from localized display labels.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProductSearchRootAttributeFacts {
    pub attribute_id: Uuid,
    pub code: String,
    pub facet_label: String,
    pub is_filterable: bool,
    pub is_searchable: bool,
    pub is_sortable: bool,
    pub values: Vec<ProductSearchAttributeValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum ProductSearchAttributeValue {
    Text(String),
    Integer(i64),
    Decimal(rust_decimal::Decimal),
    Boolean(bool),
    Date(chrono::NaiveDate),
    Datetime(chrono::DateTime<chrono::Utc>),
    Option {
        option_id: Uuid,
        code: String,
        label: String,
    },
}

#[derive(FromQueryResult)]
struct SearchDirectCategoryRow {
    product_id: Uuid,
    id: Uuid,
}

#[derive(FromQueryResult)]
struct SearchCategoryAncestorRow {
    id: Uuid,
    kind: String,
    is_active: bool,
    is_live: bool,
}

/// Product owns the primary category and explicit additional navigation/collection
/// assignments. The primary mirror and virtual materializations are not independent
/// membership authorities. This operation deliberately does not infer ancestors.
pub(crate) async fn load_search_direct_category_ids_batch<C: ConnectionTrait>(
    connection: &C,
    tenant_id: Uuid,
    product_ids: &[Uuid],
) -> CommerceResult<HashMap<Uuid, Vec<Uuid>>> {
    use rustok_search_ports::embedded::MAX_PRODUCT_AXIS_READ_PRODUCTS;

    if product_ids.is_empty() {
        return Ok(HashMap::new());
    }
    if tenant_id.is_nil()
        || product_ids.len() > MAX_PRODUCT_AXIS_READ_PRODUCTS
        || product_ids.iter().any(Uuid::is_nil)
        || product_ids.iter().collect::<HashSet<_>>().len() != product_ids.len()
    {
        return Err(CommerceError::Validation(
            "Invalid Search category membership scope".into(),
        ));
    }
    let placeholders = (2..=product_ids.len() + 1)
        .map(|index| format!("${index}"))
        .collect::<Vec<_>>()
        .join(", ");
    let values =
        std::iter::once(tenant_id.into()).chain(product_ids.iter().copied().map(Into::into));
    let limit = MAX_PRODUCT_CATEGORY_PARENT_IDS;
    let rows = SearchDirectCategoryRow::find_by_statement(Statement::from_sql_and_values(
        connection.get_database_backend(),
        format!(
            "WITH scoped AS (
                 SELECT id, tenant_id, primary_category_id FROM products
                 WHERE tenant_id = $1 AND id IN ({placeholders})
             ), membership AS (
                 SELECT p.id AS product_id, p.primary_category_id AS category_id FROM scoped p
                 UNION
                 SELECT p.id, pc.category_id FROM scoped p
                 JOIN product_categories pc ON pc.tenant_id = p.tenant_id AND pc.product_id = p.id
                 WHERE pc.assignment_kind IN ('navigation', 'collection')
             ), ranked AS (
                 SELECT m.product_id, c.id,
                        ROW_NUMBER() OVER (PARTITION BY m.product_id ORDER BY c.id) AS row_num
                 FROM membership m
                 JOIN catalog_categories c ON c.id = m.category_id AND c.tenant_id = $1
                 WHERE c.deleted_at IS NULL AND c.is_active = TRUE
                   AND c.kind IN ('structural', 'collection')
             )
             SELECT product_id, id FROM ranked WHERE row_num <= {}
             ORDER BY product_id, id",
            limit + 1,
        ),
        values,
    ))
    .all(connection)
    .await?;
    let mut output = HashMap::<Uuid, Vec<Uuid>>::new();
    for row in rows {
        let categories = output.entry(row.product_id).or_default();
        if row.id.is_nil() || categories.len() == limit {
            return Err(CommerceError::Validation(
                "Search direct category membership exceeds its bound or contains an invalid identity".into(),
            ));
        }
        categories.push(row.id);
    }
    Ok(output)
}

/// Resolve direct Product memberships and all public structural/collection ancestors
/// from Taxonomy in the same caller-owned transaction. Product's category rows are
/// consulted only for the Product-owned active/deleted/kind admission flags.
pub(crate) async fn load_search_category_ids_in(
    txn: &DatabaseTransaction,
    taxonomy: &NativeProductTaxonomyPort,
    tenant_id: Uuid,
    direct_category_ids: &[Uuid],
) -> CommerceResult<Vec<Uuid>> {
    if tenant_id.is_nil()
        || direct_category_ids.len() > MAX_PRODUCT_CATEGORY_PARENT_IDS
        || direct_category_ids.iter().any(Uuid::is_nil)
    {
        return Err(CommerceError::Validation(
            "Invalid Search category hierarchy scope".into(),
        ));
    }
    let direct = direct_category_ids.iter().copied().collect::<BTreeSet<_>>();
    if direct.len() != direct_category_ids.len() {
        return Err(CommerceError::Validation(
            "Duplicate Search direct category identity".into(),
        ));
    }
    if direct.is_empty() {
        return Ok(Vec::new());
    }

    let mut requested = direct.clone();
    let mut frontier = direct.iter().copied().collect::<Vec<_>>();
    let mut parents_by_id = HashMap::new();
    for depth in 0..=MAX_TAXONOMY_CATEGORY_DEPTH {
        if frontier.is_empty() {
            break;
        }
        let parents = taxonomy
            .load_product_category_parents_in_tx(txn, tenant_id, &frontier)
            .await?;
        if parents.len() != frontier.len() || frontier.iter().any(|id| !parents.contains_key(id)) {
            return Err(CommerceError::Validation(
                "Taxonomy returned incomplete Search category parent proof".into(),
            ));
        }

        let mut next = BTreeSet::new();
        for category_id in frontier {
            let parent_id = parents.get(&category_id).copied().flatten();
            if let Some(parent_id) = parent_id {
                if parent_id.is_nil() || depth == MAX_TAXONOMY_CATEGORY_DEPTH {
                    return Err(CommerceError::Validation(
                        "Search category hierarchy is invalid or exceeds its depth bound".into(),
                    ));
                }
                if requested.insert(parent_id) {
                    if requested.len() > MAX_PRODUCT_CATEGORY_PARENT_IDS {
                        return Err(CommerceError::Validation(
                            "Search category hierarchy exceeds its identity bound".into(),
                        ));
                    }
                    next.insert(parent_id);
                }
            }
            parents_by_id.insert(category_id, parent_id);
        }
        frontier = next.into_iter().collect();
    }
    if !frontier.is_empty()
        || parents_by_id.len() != requested.len()
        || requested.iter().any(|id| !parents_by_id.contains_key(id))
    {
        return Err(CommerceError::Validation(
            "Taxonomy Search category hierarchy proof is incomplete".into(),
        ));
    }

    let ancestor_ids = requested.difference(&direct).copied().collect::<Vec<_>>();
    let mut eligible_ancestors = HashSet::new();
    if !ancestor_ids.is_empty() {
        let placeholders = (0..ancestor_ids.len())
            .map(|index| format!("${}", index + 2))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT id, kind::text AS kind, is_active, (deleted_at IS NULL) AS is_live
             FROM catalog_categories
             WHERE tenant_id = $1 AND id IN ({placeholders})
             ORDER BY id"
        );
        let mut values: Vec<sea_orm::Value> = Vec::with_capacity(ancestor_ids.len() + 1);
        values.push(tenant_id.into());
        values.extend(ancestor_ids.iter().copied().map(Into::into));
        let rows = SearchCategoryAncestorRow::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            values,
        ))
        .all(txn)
        .await?;
        if rows.len() != ancestor_ids.len() {
            return Err(CommerceError::Validation(
                "Product category ancestor mirror is incomplete".into(),
            ));
        }
        let expected = ancestor_ids.iter().copied().collect::<HashSet<_>>();
        let mut observed = HashSet::new();
        for row in rows {
            if row.id.is_nil() || !expected.contains(&row.id) || !observed.insert(row.id) {
                return Err(CommerceError::Validation(
                    "Product category ancestor mirror contains invalid identities".into(),
                ));
            }
            if !matches!(row.kind.as_str(), "structural" | "collection" | "virtual") {
                return Err(CommerceError::Validation(
                    "Product category ancestor has an unknown category kind".into(),
                ));
            }
            if row.is_live
                && row.is_active
                && matches!(row.kind.as_str(), "structural" | "collection")
            {
                eligible_ancestors.insert(row.id);
            }
        }
        if observed != expected {
            return Err(CommerceError::Validation(
                "Product category ancestor mirror did not cover Taxonomy identities".into(),
            ));
        }
    }

    assemble_search_category_membership_ids(
        direct_category_ids,
        &parents_by_id,
        &eligible_ancestors,
    )
}

fn assemble_search_category_membership_ids(
    direct_category_ids: &[Uuid],
    parents_by_id: &HashMap<Uuid, Option<Uuid>>,
    eligible_ancestors: &HashSet<Uuid>,
) -> CommerceResult<Vec<Uuid>> {
    let mut result = BTreeSet::new();
    let mut direct_seen = HashSet::new();
    for direct_id in direct_category_ids {
        if direct_id.is_nil() || !direct_seen.insert(*direct_id) {
            return Err(CommerceError::Validation(
                "Search category memberships contain invalid or duplicate direct identities".into(),
            ));
        }
        result.insert(*direct_id);
        let mut current = *direct_id;
        let mut path = HashSet::new();
        for depth in 0..=MAX_TAXONOMY_CATEGORY_DEPTH {
            if !path.insert(current) {
                return Err(CommerceError::Validation(
                    "Search category hierarchy contains a cycle".into(),
                ));
            }
            let parent_id = parents_by_id.get(&current).ok_or_else(|| {
                CommerceError::Validation(
                    "Search category hierarchy is missing parent proof".into(),
                )
            })?;
            let Some(parent_id) = parent_id else {
                break;
            };
            if parent_id.is_nil() || path.contains(parent_id) {
                return Err(CommerceError::Validation(
                    "Search category hierarchy contains an invalid parent or cycle".into(),
                ));
            }
            if depth == MAX_TAXONOMY_CATEGORY_DEPTH {
                return Err(CommerceError::Validation(
                    "Search category hierarchy exceeds its depth bound".into(),
                ));
            }
            if eligible_ancestors.contains(parent_id) {
                result.insert(*parent_id);
            }
            current = *parent_id;
        }
    }
    if result.len() > MAX_PRODUCT_CATEGORY_PARENT_IDS {
        return Err(CommerceError::Validation(
            "Search category membership projection exceeds its identity bound".into(),
        ));
    }
    Ok(result.into_iter().collect())
}

/// Check complete canonical membership before reducing to the filterable
/// subset. Missing/ambiguous/detached assignments must not be hidden by an
/// effective visibility override. Reject duplicate actual combinations before
/// reducing the tuple: distinct SKUs may share the same filterable subset.
pub(crate) fn filter_complete_search_axis_tuple(
    configured: &[Uuid],
    values: Vec<VariantAxisValueResponse>,
    filterable: &HashSet<Uuid>,
    seen: &mut HashSet<Vec<(Uuid, Uuid)>>,
) -> CommerceResult<Vec<VariantAxisValueResponse>> {
    if values.len() != configured.len()
        || values.iter().zip(configured).any(|(value, attribute)| {
            value.attribute_id != *attribute || attribute.is_nil() || value.option_id.is_nil()
        })
        || configured.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(CommerceError::Validation(
            "Incomplete or ambiguous Search SKU axis tuple".into(),
        ));
    }
    let canonical = values
        .iter()
        .map(|value| (value.attribute_id, value.option_id))
        .collect::<Vec<_>>();
    if !seen.insert(canonical) {
        return Err(CommerceError::Validation(
            "Duplicate Search SKU axis tuple".into(),
        ));
    }
    Ok(values
        .into_iter()
        .filter(|value| filterable.contains(&value.attribute_id))
        .collect())
}

/// An admitted Product must have SKUs, and an axis-free Product has exactly
/// one default SKU. An incomplete source graph is not an empty public result.
pub(crate) fn validate_search_variant_cardinality(
    axis_count: usize,
    variant_count: usize,
) -> CommerceResult<()> {
    if variant_count == 0 || (axis_count == 0 && variant_count != 1) {
        return Err(CommerceError::Validation(
            "Invalid Search SKU cardinality".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod axis_facts_tests {
    use super::*;

    fn pair(attribute: u128, option: u128) -> VariantAxisValueResponse {
        VariantAxisValueResponse {
            attribute_id: Uuid::from_u128(attribute),
            option_id: Uuid::from_u128(option),
            code: Some(format!("axis-{attribute}")),
            label: Some(format!("option-{option}")),
        }
    }

    #[test]
    fn search_projection_validates_complete_tuple_before_visibility_reduction() {
        let configured = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let visible = HashSet::from([configured[1]]);
        let red = pair(1, 11);
        let medium = pair(2, 21);
        let mut seen = HashSet::new();
        assert_eq!(
            filter_complete_search_axis_tuple(
                &configured,
                vec![red.clone(), medium.clone()],
                &visible,
                &mut seen,
            )
            .unwrap(),
            vec![medium.clone()]
        );
        assert!(
            filter_complete_search_axis_tuple(
                &configured,
                vec![medium.clone()],
                &visible,
                &mut seen,
            )
            .is_err()
        );
        assert!(
            filter_complete_search_axis_tuple(
                &configured,
                vec![red.clone(), pair(1, 12)],
                &visible,
                &mut seen,
            )
            .is_err()
        );
        assert!(
            filter_complete_search_axis_tuple(
                &configured,
                vec![red, pair(2, 0)],
                &visible,
                &mut seen,
            )
            .is_err()
        );
        assert!(
            filter_complete_search_axis_tuple(&[], vec![], &visible, &mut seen)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn distinct_actual_tuples_can_share_the_same_filterable_subset() {
        let configured = [Uuid::from_u128(1), Uuid::from_u128(2)];
        let visible = HashSet::from([configured[1]]);
        let mut seen = HashSet::new();
        let red = vec![pair(1, 11), pair(2, 21)];
        let blue = vec![pair(1, 12), pair(2, 21)];
        let first =
            filter_complete_search_axis_tuple(&configured, red.clone(), &visible, &mut seen)
                .unwrap();
        let second =
            filter_complete_search_axis_tuple(&configured, blue, &visible, &mut seen).unwrap();
        assert_eq!(first, second);
        assert!(filter_complete_search_axis_tuple(&configured, red, &visible, &mut seen,).is_err());
    }

    #[test]
    fn search_requires_a_complete_sku_graph() {
        assert!(validate_search_variant_cardinality(0, 0).is_err());
        assert!(validate_search_variant_cardinality(0, 2).is_err());
        assert!(validate_search_variant_cardinality(2, 0).is_err());
        assert!(validate_search_variant_cardinality(0, 1).is_ok());
        assert!(validate_search_variant_cardinality(2, 1).is_ok());
        assert!(validate_search_variant_cardinality(2, 3).is_ok());
    }
}

#[cfg(test)]
mod search_category_membership_tests {
    use super::*;

    fn id(value: u128) -> Uuid {
        Uuid::from_u128(value)
    }

    #[test]
    fn expands_active_ancestors_and_deduplicates_shared_parents() {
        let direct = [id(1), id(2)];
        let parents = HashMap::from([
            (id(1), Some(id(3))),
            (id(2), Some(id(3))),
            (id(3), Some(id(4))),
            (id(4), None),
        ]);
        let eligible = HashSet::from([id(3), id(4)]);
        assert_eq!(
            assemble_search_category_membership_ids(&direct, &parents, &eligible).unwrap(),
            vec![id(1), id(2), id(3), id(4)],
        );
    }

    #[test]
    fn retains_direct_collection_but_omits_inactive_or_virtual_ancestors() {
        let direct = [id(1)];
        let parents = HashMap::from([
            (id(1), Some(id(2))),
            (id(2), Some(id(3))),
            (id(3), Some(id(4))),
            (id(4), None),
        ]);
        let eligible = HashSet::from([id(4)]);
        assert_eq!(
            assemble_search_category_membership_ids(&direct, &parents, &eligible).unwrap(),
            vec![id(1), id(4)],
        );
    }

    #[test]
    fn rejects_missing_parent_proof_and_cycles() {
        let direct = [id(1)];
        let missing = HashMap::from([(id(1), Some(id(2)))]);
        assert!(
            assemble_search_category_membership_ids(&direct, &missing, &HashSet::new()).is_err()
        );

        let cycle = HashMap::from([(id(1), Some(id(2))), (id(2), Some(id(1)))]);
        assert!(
            assemble_search_category_membership_ids(&direct, &cycle, &HashSet::from([id(2)]))
                .is_err()
        );
    }

    #[test]
    fn rejects_paths_beyond_the_taxonomy_depth_bound() {
        let mut parents = HashMap::new();
        for value in 1..=(MAX_TAXONOMY_CATEGORY_DEPTH as u128 + 1) {
            parents.insert(id(value), Some(id(value + 1)));
        }
        parents.insert(id(MAX_TAXONOMY_CATEGORY_DEPTH as u128 + 2), None);
        let eligible = (2..=(MAX_TAXONOMY_CATEGORY_DEPTH as u128 + 2))
            .map(id)
            .collect::<HashSet<_>>();
        assert!(assemble_search_category_membership_ids(&[id(1)], &parents, &eligible).is_err());
    }

    #[test]
    fn rejects_duplicate_and_nil_direct_memberships() {
        let parents = HashMap::from([(id(1), None)]);
        assert!(
            assemble_search_category_membership_ids(&[id(1), id(1)], &parents, &HashSet::new(),)
                .is_err()
        );
        assert!(
            assemble_search_category_membership_ids(
                &[Uuid::nil()],
                &HashMap::new(),
                &HashSet::new(),
            )
            .is_err()
        );
    }
}

#[cfg(test)]
mod document_facts_tests {
    use super::*;

    #[tokio::test]
    async fn direct_memberships_use_owner_primary_and_live_explicit_assignments() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE products (id TEXT, tenant_id TEXT, primary_category_id TEXT);
             CREATE TABLE product_categories (tenant_id TEXT, product_id TEXT, category_id TEXT, assignment_kind TEXT);
             CREATE TABLE catalog_categories (id TEXT, tenant_id TEXT, kind TEXT, is_active BOOLEAN, deleted_at TEXT);",
        ).await.unwrap();
        let id = Uuid::from_u128;
        let tenant = id(1);
        let foreign = id(2);
        let product = id(10);
        let statement = |sql: &str, values: Vec<sea_orm::Value>| {
            Statement::from_sql_and_values(DbBackend::Sqlite, sql, values)
        };
        db.execute_raw(statement(
            "INSERT INTO products VALUES ($1, $2, $3)",
            vec![product.into(), tenant.into(), id(11).into()],
        ))
        .await
        .unwrap();
        let other = id(99);
        db.execute_raw(statement(
            "INSERT INTO products VALUES ($1, $2, $3)",
            vec![other.into(), tenant.into(), Option::<Uuid>::None.into()],
        ))
        .await
        .unwrap();
        for (category, owner, kind, active, deleted) in [
            (11, tenant, "structural", true, None),
            (12, tenant, "collection", true, None),
            (13, tenant, "virtual", true, None),
            (14, tenant, "structural", false, None),
            (15, tenant, "structural", true, Some("deleted")),
            (16, foreign, "structural", true, None),
            (17, tenant, "structural", true, None),
            (18, tenant, "structural", true, None),
        ] {
            db.execute_raw(statement(
                "INSERT INTO catalog_categories VALUES ($1, $2, $3, $4, $5)",
                vec![
                    id(category).into(),
                    owner.into(),
                    kind.into(),
                    active.into(),
                    deleted.map(str::to_owned).into(),
                ],
            ))
            .await
            .unwrap();
        }
        for (owner, target, category, kind) in [
            (tenant, product, 11, "navigation"),
            (tenant, product, 12, "collection"),
            (tenant, product, 13, "navigation"),
            (tenant, product, 14, "navigation"),
            (tenant, product, 15, "navigation"),
            (tenant, product, 16, "navigation"),
            (tenant, product, 17, "primary"),
            (foreign, product, 18, "navigation"),
            (tenant, id(99), 18, "navigation"),
        ] {
            db.execute_raw(statement(
                "INSERT INTO product_categories VALUES ($1, $2, $3, $4)",
                vec![
                    owner.into(),
                    target.into(),
                    id(category).into(),
                    kind.into(),
                ],
            ))
            .await
            .unwrap();
        }
        let requested = [product, other, id(101)];
        let actual = load_search_direct_category_ids_batch(&db, tenant, &requested)
            .await
            .unwrap();
        assert_eq!(
            actual,
            HashMap::from([(product, vec![id(11), id(12)]), (other, vec![id(18)]),])
        );
        assert!(
            load_search_direct_category_ids_batch(&db, foreign, &requested)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            load_search_direct_category_ids_batch(&db, tenant, &[product, product])
                .await
                .is_err()
        );
    }
}

// Mirrors the neutral-channel visibility in project_search_document_facts_in:
// an absent allowlist or an explicit empty array admits a published active product.
pub(crate) const NEUTRAL_SEARCH_PRODUCT_SQL: &str = r#"
    p.status = 'active' AND p.published_at IS NOT NULL
    AND jsonb_typeof(p.metadata) = 'object'
    AND (
        NOT (p.metadata ? 'channel_visibility')
        OR p.metadata #> '{channel_visibility,allowed_channel_slugs}' = '[]'::jsonb
    )
"#;

#[derive(FromQueryResult)]
struct NeutralSearchLocaleRow {
    locale: String,
}

/// Select only eligible exact-locale copies before applying the entity bound.
pub(crate) async fn load_neutral_search_product_locales(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    product_id: Uuid,
    limit: i64,
) -> Result<Vec<String>> {
    let sql = format!(
        r#"SELECT t.locale
           FROM products p
           INNER JOIN product_translations t
             ON t.product_id = p.id AND t.tenant_id = p.tenant_id
           WHERE p.tenant_id = $1 AND p.id = $2 AND {NEUTRAL_SEARCH_PRODUCT_SQL}
           ORDER BY t.locale COLLATE "C"
           LIMIT $3"#,
    );
    let rows = NeutralSearchLocaleRow::find_by_statement(Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        [tenant_id.into(), product_id.into(), limit.into()],
    ))
    .all(transaction)
    .await
    .map_err(Error::Database)?;
    Ok(rows.into_iter().map(|row| row.locale).collect())
}

/// Enumerates the exact-locale candidates of today's neutral public corpus.
/// A restricted product needs a separate admitted channel read. Its facts must
/// not be counted as expected in the unscoped projection.
pub(crate) struct SearchConsistencyReader;

#[async_trait]
impl SearchConsistencyReadPort for SearchConsistencyReader {
    async fn page(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        after: Option<&SearchConsistencyKey>,
        limit: usize,
    ) -> Result<Vec<SearchConsistencyEntry>> {
        let cap = limit.clamp(1, 100) as i64;
        let mut values = vec![tenant_id.into(), cap.into()];
        let seek = if let Some(after) = after {
            values.push(after.document_id.into());
            values.push(after.locale.clone().into());
            r#" AND (p.id, t.locale COLLATE "C") > ($3, $4)"#
        } else {
            ""
        };
        let sql = format!(
            r#"SELECT p.id AS document_id, t.locale, 'commerce'::text AS source_module,
                      p.status::text AS status, COALESCE(t.title, '') AS title, p.updated_at
               FROM products p JOIN product_translations t
                 ON t.product_id = p.id AND t.tenant_id = p.tenant_id
               WHERE p.tenant_id = $1 AND {NEUTRAL_SEARCH_PRODUCT_SQL}{seek}
               ORDER BY p.id, t.locale COLLATE "C" LIMIT $2"#
        );
        SearchConsistencyEntry::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            sql,
            values,
        ))
        .all(transaction)
        .await
        .map_err(Error::Database)
    }

    async fn source_tenant_page(
        &self,
        transaction: &DatabaseTransaction,
        after: Option<Uuid>,
        limit: usize,
    ) -> Result<Vec<Uuid>> {
        let cap = limit.clamp(1, 100) as i64;
        let (sql, values) = if let Some(after) = after {
            (
                "SELECT DISTINCT tenant_id FROM products WHERE TRUE AND tenant_id > $1 ORDER BY tenant_id LIMIT $2",
                vec![after.into(), cap.into()],
            )
        } else {
            (
                "SELECT DISTINCT tenant_id FROM products WHERE TRUE ORDER BY tenant_id LIMIT $1",
                vec![cap.into()],
            )
        };
        transaction
            .query_all_raw(Statement::from_sql_and_values(
                transaction.get_database_backend(),
                sql,
                values,
            ))
            .await
            .map_err(Error::Database)?
            .into_iter()
            .map(|row| row.try_get("", "tenant_id").map_err(Error::Database))
            .collect()
    }
}

#[cfg(test)]
mod postgres_corpus_tests {
    use super::*;
    use sea_orm::{Database, TransactionTrait};

    #[tokio::test]
    #[ignore = "requires an isolated RUSTOK_SEARCH_TEST_DATABASE_URL"]
    async fn neutral_search_corpus_pages_only_exact_public_product_copies() {
        let db = Database::connect(std::env::var("RUSTOK_SEARCH_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let txn = db.begin().await.unwrap();
        txn.execute_unprepared(
            r#"CREATE TEMP TABLE products (
                   id uuid PRIMARY KEY, tenant_id uuid NOT NULL, status text NOT NULL,
                   published_at timestamptz, updated_at timestamptz NOT NULL, metadata jsonb NOT NULL
               ) ON COMMIT DROP;
               CREATE TEMP TABLE product_translations (
                   product_id uuid NOT NULL, tenant_id uuid NOT NULL,
                   locale text NOT NULL, title text NOT NULL
               ) ON COMMIT DROP;
               INSERT INTO products
               SELECT lpad(n::text, 32, '0')::uuid,
                      (CASE WHEN n = 7 THEN '00000000-0000-0000-0000-000000000002'
                            ELSE '00000000-0000-0000-0000-000000000001' END)::uuid,
                      CASE n WHEN 2 THEN 'draft' WHEN 3 THEN 'archived' ELSE 'active' END,
                      CASE WHEN n = 4 THEN NULL ELSE now() END, now(),
                      CASE n WHEN 5 THEN '{"channel_visibility":{"allowed_channel_slugs":["web"]}}'::jsonb
                             WHEN 6 THEN '{"channel_visibility":{"allowed_channel_slugs":[null]}}'::jsonb
                             WHEN 8 THEN '{"channel_visibility":{"allowed_channel_slugs":[]}}'::jsonb
                             ELSE '{}'::jsonb END
               FROM generate_series(1, 8) n;
               INSERT INTO product_translations
               SELECT id, tenant_id, 'en', 'English' FROM products;
               INSERT INTO product_translations
               SELECT id, tenant_id, 'ru', 'Russian' FROM products
               WHERE id = '00000000-0000-0000-0000-000000000001';
               INSERT INTO product_translations
               SELECT id, '00000000-0000-0000-0000-000000000002', 'de', 'Foreign copy'
               FROM products WHERE id = '00000000-0000-0000-0000-000000000001';"#,
        )
        .await
        .unwrap();
        let reader = SearchConsistencyReader;
        let mut next = None;
        for (product_id, locale) in [(1, "en"), (1, "ru"), (8, "en")] {
            let page = reader
                .page(&txn, Uuid::from_u128(1), next.as_ref(), 1)
                .await
                .unwrap();
            assert_eq!(page.len(), 1);
            let key = page[0].key();
            assert_eq!(
                (key.document_id, key.locale.as_str()),
                (Uuid::from_u128(product_id), locale),
            );
            next = Some(key);
        }
        assert!(
            reader
                .page(&txn, Uuid::from_u128(1), next.as_ref(), 1)
                .await
                .unwrap()
                .is_empty()
        );
        let tenant_id = Uuid::from_u128(1);
        for (id, expected) in [(1, &["en", "ru"][..]), (2, &[][..]), (5, &[][..])] {
            assert_eq!(
                load_neutral_search_product_locales(&txn, tenant_id, Uuid::from_u128(id), 2)
                    .await
                    .unwrap(),
                expected,
            );
        }
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE products SET published_at = NULL WHERE tenant_id = $1 AND id = $2",
            [tenant_id.into(), Uuid::from_u128(1).into()],
        ))
        .await
        .unwrap();
        assert!(
            load_neutral_search_product_locales(&txn, tenant_id, Uuid::from_u128(1), 2)
                .await
                .unwrap()
                .is_empty()
        );
        txn.rollback().await.unwrap();
    }
}

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    pin::Pin,
};

use async_trait::async_trait;
use sea_orm::{
    AccessMode, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend,
    IsolationLevel, QueryResult, Statement, TransactionTrait, Value,
};

use rustok_api::search_publication::SearchPublicationCopy;
use rustok_core::{Error, Result, table_search::postgres_web_query};
use rustok_search_ports::embedded::{
    MAX_PRODUCT_AXIS_FACET_BUCKETS, MAX_PRODUCT_AXIS_FACET_OPTIONS, MAX_PRODUCT_AXIS_FACETS,
    MAX_PRODUCT_AXIS_READ_PRODUCTS, MAX_PRODUCT_AXIS_READ_VARIANTS, ProductAxisReadAdmission,
    ProductAxisReadScope, ProductAxisWitness,
};

use crate::TrustedStorefrontChannel;
use crate::engine::{
    SearchConnectorDescriptor, SearchEngine, SearchEngineKind, SearchFacetBucket, SearchFacetGroup,
    SearchQuery, SearchResult, SearchResultItem,
};
use crate::ranking::SearchRankingProfile;
use crate::storefront_product_channel_visibility::storefront_channel_visibility_sql;

/// Per-request audience scope applied inside the SQL filter.
///
/// The scope is a pure restriction: modules listed in `gated_source_modules` are kept
/// only for the explicitly authorized document ids, while every other module keeps
/// its normal visibility predicates. An empty scope is a no-op, so public modules are
/// never bounded by it.
#[derive(Clone, Debug, Default)]
pub struct SearchAudienceDocumentScope {
    gated_source_modules: Vec<String>,
    authorized_documents: Vec<(String, uuid::Uuid)>,
    exact_copies: Vec<(String, String, SearchPublicationCopy)>,
}

impl SearchAudienceDocumentScope {
    pub fn is_unrestricted(&self) -> bool {
        self.gated_source_modules.is_empty()
    }

    pub fn gated_source_modules(&self) -> &[String] {
        &self.gated_source_modules
    }

    pub fn authorized_documents(&self) -> &[(String, uuid::Uuid)] {
        &self.authorized_documents
    }

    pub fn unrestricted() -> Self {
        Self::default()
    }

    /// Builds a validated scope. Invalid module names or nil document ids are
    /// programming errors, because both values originate inside Search.
    pub fn new(
        gated_source_modules: Vec<String>,
        authorized_documents: Vec<(String, uuid::Uuid)>,
    ) -> Result<Self> {
        let mut gated_source_modules = gated_source_modules
            .into_iter()
            .map(|module| module.trim().to_ascii_lowercase())
            .collect::<Vec<_>>();
        if gated_source_modules
            .iter()
            .any(|module| !is_valid_source_module(module))
        {
            return Err(Error::Internal(
                "Search audience scope received an invalid source module name".to_string(),
            ));
        }
        gated_source_modules.sort();
        gated_source_modules.dedup();

        let mut authorized_documents = authorized_documents;
        for (module, id) in &mut authorized_documents {
            *module = module.trim().to_ascii_lowercase();
            if id.is_nil() || !gated_source_modules.contains(module) {
                return Err(Error::Internal(
                    "Search audience scope received a foreign or nil authorized document"
                        .to_string(),
                ));
            }
        }
        authorized_documents.sort_unstable();
        authorized_documents.dedup();

        Ok(Self {
            gated_source_modules,
            authorized_documents,
            exact_copies: Vec::new(),
        })
    }

    pub(crate) fn with_exact_copies(
        mut self,
        copies: Vec<(String, String, SearchPublicationCopy)>,
    ) -> Result<Self> {
        if copies.iter().any(|(source, _, copy)| {
            !self.gated_source_modules.contains(source)
                || copy.id.is_nil()
                || self
                    .authorized_documents
                    .iter()
                    .any(|(module, _)| module == source)
        }) {
            return Err(Error::Internal(
                "Invalid exact Search audience scope".into(),
            ));
        }
        self.exact_copies = copies;
        Ok(self)
    }
}

fn is_valid_source_module(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '-' | '_'))
}

pub struct PgSearchEngine {
    db: DatabaseConnection,
}

impl PgSearchEngine {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub(crate) fn connection(&self) -> &DatabaseConnection {
        &self.db
    }

    /// Storefront Search with the caller-supplied audience scope.
    ///
    /// Module visibility is decided by [`crate::SearchAudienceRegistry`] before this
    /// call: the executor passes the declared module scope through `query.source_modules`
    /// and the authorized document ids through the scope. The engine never guesses which
    /// module is gated.
    pub async fn search_storefront(
        &self,
        query: SearchQuery,
        channel: &TrustedStorefrontChannel,
    ) -> Result<SearchResult> {
        self.search_scoped(query, Some(channel), None, None).await
    }

    /// Storefront Search restricted to an authorized document scope.
    pub async fn search_storefront_scoped(
        &self,
        query: SearchQuery,
        channel: &TrustedStorefrontChannel,
        audience_scope: &SearchAudienceDocumentScope,
    ) -> Result<SearchResult> {
        self.search_scoped(query, Some(channel), Some(audience_scope), None)
            .await
    }

    /// Run the embedded same-SKU filter over the neutral Product corpus.
    ///
    /// The composing host must authorize the Product IDs for the same tenant,
    /// locale and neutral corpus. The callback admits the selected dictionary
    /// pairs and supplies live publication and SKU revision witnesses for that
    /// cohort in the ranked read snapshot. This is not a public transport or
    /// a proof of completeness outside the host's authorized cohort.
    pub async fn search_admitted_product_axes<F>(
        &self,
        query: SearchQuery,
        audience_scope: &SearchAudienceDocumentScope,
        pairs: &[(uuid::Uuid, uuid::Uuid)],
        facet_axes: &[uuid::Uuid],
        admit: F,
    ) -> Result<SearchResult>
    where
        F: for<'tx> FnOnce(
                &'tx DatabaseTransaction,
                &'tx ProductAxisReadScope,
            ) -> AxisAdmissionFuture<'tx>
            + Send,
    {
        if query.query.trim().is_empty() {
            return Err(Error::Validation(
                "Product axis search requires search text".into(),
            ));
        }
        if !query.published_only
            || query.channel_id.is_some()
            || !query.locale.as_deref().is_some_and(|locale| {
                rustok_api::normalize_locale_tag(locale).as_deref() == Some(locale)
            })
            || !audience_scope
                .gated_source_modules()
                .iter()
                .any(|source| source == "commerce")
            || audience_scope
                .exact_copies
                .iter()
                .any(|(source, _, _)| source == "commerce")
        {
            return Err(Error::Validation(
                "Product axis search requires admitted neutral public Product scope and an exact locale".into(),
            ));
        }
        if audience_scope
            .authorized_documents()
            .iter()
            .filter(|(source, _)| source == "commerce")
            .count()
            > MAX_PRODUCT_AXIS_READ_PRODUCTS
        {
            return Err(Error::Validation(
                "Product axis audience exceeds its read budget".into(),
            ));
        }
        let selection = ProductAxisFilter::new(pairs)?;
        if facet_axes.len() > MAX_PRODUCT_AXIS_FACETS || facet_axes.iter().any(uuid::Uuid::is_nil) {
            return Err(Error::Validation(
                "Invalid Product axis facet request".into(),
            ));
        }
        let neutral = TrustedStorefrontChannel::default();
        let axes = ProductAxisRequest {
            selection,
            facets: facet_axes.iter().copied().collect(),
            admit: Box::new(admit),
        };
        self.search_scoped(query, Some(&neutral), Some(audience_scope), Some(axes))
            .await
    }

    async fn search_scoped(
        &self,
        query: SearchQuery,
        storefront_channel: Option<&TrustedStorefrontChannel>,
        audience_scope: Option<&SearchAudienceDocumentScope>,
        product_axes: Option<ProductAxisRequest<'_>>,
    ) -> Result<SearchResult> {
        if self.db.get_database_backend() != DbBackend::Postgres {
            return Err(Error::External(
                "PgSearchEngine requires PostgreSQL backend".to_string(),
            ));
        }

        let trimmed_query = query.query.trim().to_string();
        if trimmed_query.is_empty() {
            return Ok(SearchResult {
                items: Vec::new(),
                total: 0,
                took_ms: 0,
                engine: SearchEngineKind::Postgres,
                ranking_profile: query.ranking_profile,
                facets: empty_facets(),
            });
        }

        let tenant_id = query.tenant_id.ok_or_else(|| {
            Error::Validation("search preview currently requires tenant_id".to_string())
        })?;
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "search preview currently requires non-nil tenant_id".to_string(),
            ));
        }
        let locale = query.locale.clone().unwrap_or_default();
        let limit = query.limit.clamp(1, 50) as i64;
        let offset = i64::try_from(query.offset)
            .map_err(|_| Error::Validation("search offset exceeds the supported range".into()))?;
        let started_at = std::time::Instant::now();
        // A Product request admits current dictionary/category policy in
        // the same read snapshot used for count, page, facets and typo fallback.
        let tx = self
            .db
            .begin_with_config(
                Some(IsolationLevel::RepeatableRead),
                Some(AccessMode::ReadOnly),
            )
            .await
            .map_err(Error::Database)?;
        let product_axes = match product_axes {
            Some(ProductAxisRequest {
                mut selection,
                facets,
                admit,
            }) => {
                let audience = audience_scope.ok_or_else(|| {
                    Error::Internal("Product axis search lost its authorized audience".into())
                })?;
                let scope = ProductAxisReadScope {
                    tenant_id,
                    locale: locale.clone(),
                    products: audience
                        .authorized_documents()
                        .iter()
                        .filter(|(source, _)| source == "commerce")
                        .map(|(_, id)| *id)
                        .collect(),
                };
                let admission = admit(&tx, &scope).await?;
                if admission
                    .products
                    .keys()
                    .any(|id| scope.products.binary_search(id).is_err())
                {
                    return Err(Error::Internal(
                        "Product axis admission returned a foreign Product".into(),
                    ));
                }
                ensure_product_axis_documents_current(&tx, &scope, &admission.products).await?;
                selection.set_admission(facets, admission)?;
                Some(selection)
            }
            None => None,
        };
        let request = RankedSearchRequest {
            tenant_id,
            locale: &locale,
            trimmed_query: &trimmed_query,
            query: &query,
            storefront_channel,
            audience_scope,
            product_axes: product_axes.as_ref(),
            named: None,
            offset,
            limit,
        };
        let mut result = run_fts_search(&tx, &request).await?;

        // A zero-hit exact query can still have useful self-excluded choices.
        // Keep hits and facets in one ranked corpus rather than replacing
        // those exact-text choices with typo candidates.
        if result.total == 0
            && !result
                .facets
                .iter()
                .any(|group| group.name.starts_with("axis:"))
            && should_run_typo_fallback(&trimmed_query)
        {
            result = run_typo_tolerant_search(&tx, &request).await?;
        }

        tx.commit().await.map_err(Error::Database)?;
        result.took_ms = started_at.elapsed().as_millis() as u64;
        Ok(result)
    }
}

#[path = "pg_named_product_search.rs"]
mod named_product;
pub use named_product::{
    MAX_NAMED_PRODUCT_SEARCH_CANDIDATES, MAX_NAMED_PRODUCT_SEARCH_VARIANTS,
    NamedProductSearchAdmission, NamedProductSearchCandidates, NamedProductSearchError,
    NamedProductSearchInput,
};

#[async_trait]
impl SearchEngine for PgSearchEngine {
    fn kind(&self) -> SearchEngineKind {
        SearchEngineKind::Postgres
    }

    fn descriptor(&self) -> SearchConnectorDescriptor {
        SearchConnectorDescriptor::postgres_default()
    }

    async fn search(&self, query: SearchQuery) -> Result<SearchResult> {
        self.search_scoped(query, None, None, None).await
    }
}

#[derive(Clone)]
struct FilterClause {
    clause: String,
    values: Vec<Value>,
}

fn build_filter_clause(
    query: &SearchQuery,
    starting_param: usize,
    storefront_channel: Option<&TrustedStorefrontChannel>,
    audience_scope: Option<&SearchAudienceDocumentScope>,
) -> FilterClause {
    let mut clauses = Vec::new();
    let mut values = Vec::new();
    let mut next_param = starting_param;

    if query.published_only {
        clauses.push("is_public = TRUE".to_string());
    }
    if let Some(scope) = audience_scope.filter(|scope| !scope.is_unrestricted()) {
        // Gated modules are visible only for the ids their owner authorized. Every
        // other declared module keeps its normal visibility predicates, so public
        // modules are never bounded by the audience scan.
        let gated_params = bind_list(scope.gated_source_modules(), &mut values, &mut next_param);
        if scope.authorized_documents().is_empty() && scope.exact_copies.is_empty() {
            clauses.push(format!("source_module NOT IN ({gated_params})"));
        } else {
            // A UUID approved by Blog must never authorize a Forum document
            // carrying the same UUID (or vice versa). Bind owner + id together.
            let mut permitted = vec![format!("source_module NOT IN ({gated_params})")];
            for module in scope.gated_source_modules() {
                let ids = scope
                    .authorized_documents()
                    .iter()
                    .filter(|(owner, _)| owner == module)
                    .map(|(_, id)| *id)
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    continue;
                }
                let owner_param = next_param;
                values.push(module.clone().into());
                next_param += 1;
                let ids_params = bind_uuid_list(&ids, &mut values, &mut next_param);
                permitted.push(format!(
                    "(source_module = ${owner_param} AND document_id IN ({ids_params}))"
                ));
            }
            if !scope.exact_copies.is_empty() {
                let exact = scope
                    .exact_copies
                    .iter()
                    .map(|(source, entity, copy)| {
                        serde_json::json!({
                            "owner": source, "entity": entity, "id": copy.id, "lang": copy.locale,
                            "revision": copy.revision.get(), "expected_title": copy.title,
                        })
                    })
                    .collect::<Vec<_>>();
                let param = next_param;
                values.push(serde_json::Value::Array(exact).into());
                next_param += 1;
                permitted.push(format!(
                    "(ranked.source_module, ranked.entity_type, ranked.document_id, ranked.locale,
                      ranked.payload #> '{{module_record,revision}}', ranked.title) IN (
                      SELECT owner, entity, id, lang, to_jsonb(revision), expected_title
                      FROM jsonb_to_recordset(${param}::jsonb)
                      AS admitted(owner text, entity text, id uuid, lang text, revision numeric, expected_title text))"
                ));
            }
            clauses.push(format!("({})", permitted.join(" OR ")));
        }
    }

    if let Some(channel) = storefront_channel {
        clauses.push(storefront_channel_visibility_sql(
            "source_module",
            "entity_type",
            "payload",
            channel,
            &mut values,
            &mut next_param,
        ));
    }

    if !query.entity_types.is_empty() {
        clauses.push(format!(
            "entity_type IN ({})",
            bind_list(&query.entity_types, &mut values, &mut next_param)
        ));
    }
    if !query.source_modules.is_empty() {
        clauses.push(format!(
            "source_module IN ({})",
            bind_list(&query.source_modules, &mut values, &mut next_param)
        ));
    }
    if !query.statuses.is_empty() {
        clauses.push(format!(
            "status IN ({})",
            bind_list(&query.statuses, &mut values, &mut next_param)
        ));
    }
    if !query.category_ids.is_empty() {
        let category_params = bind_uuid_list(&query.category_ids, &mut values, &mut next_param);
        let category_facet_values = query
            .category_ids
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>();
        let category_facet_params = bind_list(&category_facet_values, &mut values, &mut next_param);
        clauses.push(format!(
            "(
                id IN ({category_params})
                OR ranked.facets ->> 'category_id' IN ({category_facet_params})
                OR (
                    (
                        CASE
                            WHEN jsonb_typeof(ranked.facets -> 'category_ids') = 'array'
                            THEN ranked.facets -> 'category_ids'
                            ELSE '[]'::jsonb
                        END
                    ) ?| ARRAY[{category_facet_params}]
                )
            )"
        ));
    }
    if let Some(tag) = query.tag.as_deref() {
        // A locale-aware Blog tag is an exact owner-supplied facet key,
        // not a substring test on the already paged search result. Bind the
        // text and apply the condition to count, facets and result selection.
        let tag_param = next_param;
        values.push(tag.to_owned().into());
        next_param += 1;
        clauses.push(format!(
            "source_module = 'blog' AND entity_type = 'blog_post' AND (facets -> 'tag_keys') ? ${tag_param}"
        ));
    }
    for filter in &query.attribute_filters {
        let attribute_param = next_param;
        values.push(filter.attribute_code.clone().into());
        next_param += 1;

        // The existing attribute filter is a Product-level predicate. An axis
        // value must not satisfy it (and independent predicates cannot match
        // different SKUs as if they were one variant).
        let mut attribute_clauses = vec![
            "iav.value ->> 'variant_id' IS NULL".to_string(),
            format!("iav.value ->> 'attribute_code' = ${attribute_param}"),
            "COALESCE(iav.value -> 'is_filterable', 'false'::jsonb) = 'true'::jsonb".to_string(),
            "COALESCE(iav.value -> 'is_detached', 'false'::jsonb) = 'false'::jsonb".to_string(),
            channel_scope_clause("iav", query, &mut values, &mut next_param),
        ];

        if !filter.values.is_empty() {
            attribute_clauses.push(format!(
                "iav.value ->> 'facet_bucket_key' IN ({})",
                bind_list(&filter.values, &mut values, &mut next_param)
            ));
        }
        if let Some(min) = filter.min.as_ref() {
            let min_param = next_param;
            values.push(min.clone().into());
            next_param += 1;
            attribute_clauses.push(format!(
                "CASE
                    WHEN COALESCE(iav.value ->> 'value_number', '') ~ '^-?[0-9]+(\\.[0-9]+)?$'
                         AND ${min_param} ~ '^-?[0-9]+(\\.[0-9]+)?$'
                    THEN (iav.value ->> 'value_number')::numeric >= ${min_param}::numeric
                    ELSE iav.value ->> 'sort_value' >= ${min_param}
                END"
            ));
        }
        if let Some(max) = filter.max.as_ref() {
            let max_param = next_param;
            values.push(max.clone().into());
            next_param += 1;
            attribute_clauses.push(format!(
                "CASE
                    WHEN COALESCE(iav.value ->> 'value_number', '') ~ '^-?[0-9]+(\\.[0-9]+)?$'
                         AND ${max_param} ~ '^-?[0-9]+(\\.[0-9]+)?$'
                    THEN (iav.value ->> 'value_number')::numeric <= ${max_param}::numeric
                    ELSE iav.value ->> 'sort_value' <= ${max_param}
                END"
            ));
        }

        clauses.push(format!(
            "source_module = 'commerce' AND entity_type = 'product' AND EXISTS (
                SELECT 1
                FROM jsonb_array_elements(
                    CASE
                        WHEN jsonb_typeof(ranked.facets -> 'attribute_values') = 'array'
                        THEN ranked.facets -> 'attribute_values'
                        ELSE '[]'::jsonb
                    END
                ) AS iav(value)
                WHERE {}
            )",
            attribute_clauses.join(" AND ")
        ));
    }

    let clause = if clauses.is_empty() {
        "TRUE".to_string()
    } else {
        clauses.join(" AND ")
    };

    FilterClause { clause, values }
}

type AxisAdmissionFuture<'tx> =
    Pin<Box<dyn Future<Output = Result<ProductAxisReadAdmission>> + Send + 'tx>>;

struct ProductAxisRequest<'a> {
    selection: ProductAxisFilter,
    facets: BTreeSet<uuid::Uuid>,
    admit: Box<
        dyn for<'tx> FnOnce(
                &'tx DatabaseTransaction,
                &'tx ProductAxisReadScope,
            ) -> AxisAdmissionFuture<'tx>
            + Send
            + 'a,
    >,
}

#[derive(serde::Deserialize)]
struct IndexedAxisSku {
    variant_id: uuid::Uuid,
    source_version: u64,
    axis_values: Vec<IndexedAxisPair>,
}

#[derive(serde::Deserialize)]
struct IndexedAxisPair {
    attribute_id: uuid::Uuid,
    option_id: uuid::Uuid,
}

fn stale_product_axis_projection() -> Error {
    Error::External(
        "Product SKU projection is stale or incomplete; refresh it before ranked axis search"
            .into(),
    )
}

async fn ensure_product_axis_documents_current(
    db: &DatabaseTransaction,
    scope: &ProductAxisReadScope,
    expected: &BTreeMap<uuid::Uuid, ProductAxisWitness>,
) -> Result<()> {
    if expected.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = expected.keys().copied().collect();
    let axes: BTreeSet<_> = expected
        .values()
        .flat_map(|witness| witness.eligible_axes.iter().copied())
        .collect();
    // Transfer only revision and relevant option identities, not labels or
    // commerce data. A duplicate canonical/legacy copy is also stale.
    let rows = db.query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "SELECT document_id, document_key, published_at, updated_at, is_public, status,
                    facets ->> 'category_id' AS category_id,
                    CASE WHEN jsonb_typeof(payload -> 'variant_axes') = 'array' THEN
                        CASE WHEN jsonb_array_length(payload -> 'variant_axes') <= {MAX_PRODUCT_AXIS_READ_VARIANTS}
                        THEN (SELECT jsonb_agg(jsonb_build_object('variant_id', sku -> 'variant_id',
                                   'source_version', sku -> 'source_version',
                                   'axis_values', CASE WHEN jsonb_typeof(sku -> 'axis_values') = 'array'
                                     THEN (SELECT COALESCE(jsonb_agg(jsonb_build_object(
                                               'attribute_id', axis -> 'attribute_id',
                                               'option_id', axis -> 'option_id')), '[]'::jsonb)
                                           FROM jsonb_array_elements(sku -> 'axis_values') AS axis
                                           WHERE $5::jsonb ? (axis ->> 'attribute_id'))
                                   END))
                              FROM jsonb_array_elements(payload -> 'variant_axes') AS sku)
                        END END AS versions
             FROM search_documents
             WHERE tenant_id = $1 AND locale = $2 AND source_module = 'commerce'
               AND entity_type = 'product'
               AND document_id IN (SELECT value::uuid FROM jsonb_array_elements_text($3::jsonb))
             LIMIT $4",
        ),
        [scope.tenant_id.into(), scope.locale.clone().into(), serde_json::json!(ids).into(),
         ((expected.len() + 1) as i64).into(), serde_json::json!(axes).into()],
    )).await.map_err(Error::Database)?;
    if rows.len() != expected.len() {
        return Err(stale_product_axis_projection());
    }
    let mut seen = BTreeSet::new();
    for row in rows {
        let id: uuid::Uuid = row.try_get("", "document_id").map_err(Error::Database)?;
        let witness = expected
            .get(&id)
            .ok_or_else(stale_product_axis_projection)?;
        let key: String = row.try_get("", "document_key").map_err(Error::Database)?;
        let category: Option<String> = row.try_get("", "category_id").map_err(Error::Database)?;
        let published_at: Option<chrono::DateTime<chrono::Utc>> =
            row.try_get("", "published_at").map_err(Error::Database)?;
        let updated_at: chrono::DateTime<chrono::Utc> =
            row.try_get("", "updated_at").map_err(Error::Database)?;
        let status: String = row.try_get("", "status").map_err(Error::Database)?;
        let public: bool = row.try_get("", "is_public").map_err(Error::Database)?;
        let versions: Option<serde_json::Value> =
            row.try_get("", "versions").map_err(Error::Database)?;
        let versions: Vec<IndexedAxisSku> =
            serde_json::from_value(versions.ok_or_else(stale_product_axis_projection)?)
                .map_err(|_| stale_product_axis_projection())?;
        if !seen.insert(id)
            || key != format!("commerce:product:{id}:{}", scope.locale)
            || category != witness.category_id.map(|id| id.to_string())
            || published_at != Some(witness.published_at)
            || updated_at != witness.updated_at
            || status != "active"
            || !public
            || versions.len() != witness.variants.len()
            || versions
                .iter()
                .map(|sku| (sku.variant_id, sku.source_version))
                .collect::<BTreeMap<_, _>>()
                != witness.variants
        {
            return Err(stale_product_axis_projection());
        }
        for sku in versions {
            let mut assigned = BTreeMap::new();
            for axis in sku.axis_values {
                if witness
                    .eligible_axes
                    .binary_search(&axis.attribute_id)
                    .is_ok()
                    && assigned.insert(axis.attribute_id, axis.option_id).is_some()
                {
                    return Err(stale_product_axis_projection());
                }
            }
            if witness
                .assignments
                .get(&sku.variant_id)
                .cloned()
                .unwrap_or_default()
                != assigned
            {
                return Err(stale_product_axis_projection());
            }
        }
    }
    Ok(())
}

/// Bounded SQL representation of already owner-admitted pairs. No dictionary
/// code, label, Product field, or combination identity enters this predicate.
struct ProductAxisFilter {
    axes: BTreeMap<uuid::Uuid, BTreeSet<uuid::Uuid>>,
    admission: ProductAxisReadAdmission,
}

impl ProductAxisFilter {
    fn new(pairs: &[(uuid::Uuid, uuid::Uuid)]) -> Result<Self> {
        // Same read budget as the owner contract, enforced here before JSON
        // serialization/SQL binding even though this is an embedded boundary.
        const MAX_AXES: usize = 8;
        const MAX_OPTIONS: usize = 20;
        let invalid = || Error::Validation("Invalid Product axis search selection".into());
        if pairs.len() > MAX_AXES * MAX_OPTIONS {
            return Err(invalid());
        }
        let mut axes = BTreeMap::<uuid::Uuid, BTreeSet<uuid::Uuid>>::new();
        for &(attribute, option) in pairs {
            if attribute.is_nil() || option.is_nil() {
                return Err(invalid());
            }
            let options = axes.entry(attribute).or_default();
            options.insert(option);
            if options.len() > MAX_OPTIONS {
                return Err(invalid());
            }
        }
        if axes.len() > MAX_AXES {
            return Err(invalid());
        }
        Ok(Self {
            axes,
            admission: ProductAxisReadAdmission::default(),
        })
    }

    fn is_empty(&self) -> bool {
        self.axes.is_empty()
    }

    fn set_admission(
        &mut self,
        requested: BTreeSet<uuid::Uuid>,
        admission: ProductAxisReadAdmission,
    ) -> Result<()> {
        if !admission.facets.keys().copied().eq(requested)
            || admission.categories.iter().any(uuid::Uuid::is_nil)
            || admission.facets.values().any(|facet| {
                facet
                    .categories
                    .iter()
                    .chain(&facet.options)
                    .any(uuid::Uuid::is_nil)
            })
            || admission
                .facets
                .values()
                .map(|facet| facet.options.len())
                .fold(0usize, usize::saturating_add)
                > MAX_PRODUCT_AXIS_FACET_OPTIONS
        {
            return Err(Error::Internal(
                "Invalid Product ranked axis admission".into(),
            ));
        }
        self.admission = admission;
        Ok(())
    }

    fn apply(&self, filters: &mut FilterClause, named: bool) {
        filters.clause.push_str(" AND ");
        filters.clause.push_str(PRODUCT_AXIS_ROOT);
        let sku_gate = if named { NAMED_SKU_SQL } else { "TRUE" };
        if self.is_empty() {
            if named {
                filters.clause.push_str(&format!(
                    " AND (NOT ($4::jsonb ? 'skus') OR EXISTS (
                        SELECT 1 FROM {SKU_ARRAY_SQL} AS sku(value)
                        WHERE {SKU_IDENTITY_SQL} AND {sku_gate}
                    ))"
                ));
            }
            return;
        }
        let param = 4 + filters.values.len();
        filters.values.push(
            serde_json::json!({
                "axes": self.axes,
                "categories": self.admission.categories,
            })
            .into(),
        );
        let matches = sku_matches_axes_sql(&format!("${param}::jsonb -> 'axes'"));
        filters.clause.push_str(&format!(
            " AND (${param}::jsonb -> 'categories') ? (ranked.facets ->> 'category_id')
            AND EXISTS (
                SELECT 1 FROM {SKU_ARRAY_SQL} AS sku(value)
                WHERE {SKU_IDENTITY_SQL} AND {matches} AND {sku_gate}
            )",
        ));
    }
}

const PRODUCT_AXIS_ROOT: &str = "ranked.source_module = 'commerce' AND ranked.entity_type = 'product' AND ranked.status = 'active'";
// The host supplies only currently eligible SKU IDs, grouped by Product.
const NAMED_SKU_SQL: &str = "(NOT ($4::jsonb ? 'skus') OR
    ($4::jsonb -> 'skus' -> ranked.id::text) ? (sku.value ->> 'variant_id'))";
const SKU_ARRAY_SQL: &str = "jsonb_array_elements(
    CASE WHEN jsonb_typeof(ranked.payload -> 'variant_axes') = 'array'
         THEN ranked.payload -> 'variant_axes' ELSE '[]'::jsonb END
)";
const SKU_IDENTITY_SQL: &str =
    "sku.value ->> 'variant_id' ~ '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$'
    AND sku.value ->> 'variant_id' <> '00000000-0000-0000-0000-000000000000'
    AND jsonb_typeof(sku.value -> 'source_version') = 'number'
    AND sku.value ->> 'source_version' ~ '^[1-9][0-9]*$'";
const SKU_AXIS_ARRAY_SQL: &str = "jsonb_array_elements(
    CASE WHEN jsonb_typeof(sku.value -> 'axis_values') = 'array'
         THEN sku.value -> 'axis_values' ELSE '[]'::jsonb END
)";

fn sku_matches_axes_sql(selection: &str) -> String {
    format!(
        "NOT EXISTS (
            SELECT 1 FROM jsonb_each({selection}) AS selected(attribute_id, options)
            WHERE NOT (
                SELECT COUNT(*) = 1
                    AND COALESCE(BOOL_OR(selected.options ? (axis.value ->> 'option_id')), FALSE)
                FROM {SKU_AXIS_ARRAY_SQL} AS axis(value)
                WHERE axis.value ->> 'attribute_id' = selected.attribute_id
            )
        )",
    )
}

async fn query_product_axis_facets(
    db: &DatabaseTransaction,
    request: &RankedSearchRequest<'_>,
    cte: &str,
    filters: &FilterClause,
    selection: &ProductAxisFilter,
) -> Result<Vec<SearchFacetGroup>> {
    let mut groups = Vec::new();
    for (&attribute, facet) in &selection.admission.facets {
        if facet.categories.is_empty() || facet.options.is_empty() {
            continue;
        }
        let remaining = selection
            .axes
            .iter()
            .filter(|(id, _)| **id != attribute)
            .collect::<BTreeMap<_, _>>();
        let mut values = build_base_values(
            request.tenant_id,
            request.locale,
            request.trimmed_query,
            &filters.values,
        );
        let param = 4 + filters.values.len();
        values.push(
            serde_json::json!({
                "axis_id": attribute,
                "axes": remaining,
                "categories": facet.categories,
                "options": facet.options,
            })
            .into(),
        );
        let same_sku = sku_matches_axes_sql(&format!("${param}::jsonb -> 'axes'"));
        let sku_gate = if request.named.is_some() {
            NAMED_SKU_SQL
        } else {
            "TRUE"
        };
        let sql = format!(
            r#"{cte}
             SELECT CONCAT('axis:', ${param}::jsonb ->> 'axis_id') AS facet_name,
                    bucket.value ->> 'option_id' AS facet_value,
                    MIN(NULLIF(bucket.value ->> 'label', '') COLLATE "C") AS facet_label,
                    COUNT(DISTINCT ranked.id)::bigint AS facet_count
             FROM ranked
             CROSS JOIN LATERAL {SKU_ARRAY_SQL} AS sku(value)
             CROSS JOIN LATERAL {SKU_AXIS_ARRAY_SQL} AS bucket(value)
             WHERE {root} AND {PRODUCT_AXIS_ROOT} AND {SKU_IDENTITY_SQL}
               AND (${param}::jsonb -> 'categories') ? (ranked.facets ->> 'category_id')
               AND bucket.value ->> 'attribute_id' = ${param}::jsonb ->> 'axis_id'
               AND (${param}::jsonb -> 'options') ? (bucket.value ->> 'option_id')
               AND (SELECT COUNT(*) FROM {SKU_AXIS_ARRAY_SQL} AS axis(value)
                    WHERE axis.value ->> 'attribute_id' = ${param}::jsonb ->> 'axis_id') = 1
               AND {same_sku} AND {sku_gate}
             GROUP BY bucket.value ->> 'option_id'
             ORDER BY facet_count DESC, (bucket.value ->> 'option_id') COLLATE "C" ASC
             LIMIT {MAX_PRODUCT_AXIS_FACET_BUCKETS}"#,
            root = filters.clause,
        );
        let rows = db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                values,
            ))
            .await
            .map_err(Error::Database)?;
        groups.extend(build_dynamic_facets(rows)?);
    }
    Ok(groups)
}

struct RankedSearchRequest<'a> {
    tenant_id: uuid::Uuid,
    locale: &'a str,
    trimmed_query: &'a str,
    query: &'a SearchQuery,
    storefront_channel: Option<&'a TrustedStorefrontChannel>,
    audience_scope: Option<&'a SearchAudienceDocumentScope>,
    product_axes: Option<&'a ProductAxisFilter>,
    named: Option<&'a serde_json::Value>,
    offset: i64,
    limit: i64,
}

async fn run_fts_search(
    db: &DatabaseTransaction,
    request: &RankedSearchRequest<'_>,
) -> Result<SearchResult> {
    let cte = build_fts_cte(request.query.ranking_profile);
    execute_ranked_search(db, request, &cte).await
}

async fn run_typo_tolerant_search(
    db: &DatabaseTransaction,
    request: &RankedSearchRequest<'_>,
) -> Result<SearchResult> {
    execute_ranked_search(db, request, &build_typo_cte(request.query.ranking_profile)).await
}

async fn execute_ranked_search(
    db: &DatabaseTransaction,
    request: &RankedSearchRequest<'_>,
    cte: &str,
) -> Result<SearchResult> {
    let scoped_cte;
    let cte = if request.named.is_some() {
        scoped_cte = named_product::with_named_source(cte);
        &scoped_cte
    } else {
        cte
    };
    let mut root = build_filter_clause(
        request.query,
        if request.named.is_some() { 5 } else { 4 },
        request.storefront_channel,
        request.audience_scope,
    );
    if let Some(named) = request.named {
        root.values.insert(0, named.clone().into());
    }
    if let Some(axes) = request.product_axes.filter(|_| request.named.is_none()) {
        // Visibility may be revoked before the index sees the event. Apply
        // owner eligibility to the common root, including self-excluded facets.
        if axes.admission.products.is_empty() {
            root.clause.push_str(" AND FALSE");
        } else {
            let mut next = 4 + root.values.len();
            let ids: Vec<_> = axes.admission.products.keys().copied().collect();
            let params = bind_uuid_list(&ids, &mut root.values, &mut next);
            root.clause
                .push_str(&format!(" AND ranked.id IN ({params})"));
        }
    }
    let mut filters = root.clone();
    if let Some(axes) = request.product_axes {
        axes.apply(&mut filters, request.named.is_some());
    }
    let profile_enabled = request.named.is_some()
        && tracing::enabled!(target: "rustok_search::named_product_profile", tracing::Level::DEBUG);
    let mut result = finalize_ranked_search(
        db,
        RankedSearchPlan {
            cte,
            base_values: build_base_values(
                request.tenant_id,
                request.locale,
                request.trimmed_query,
                &filters.values,
            ),
            filters: &filters,
            query: request.query,
            ranking_profile: request.query.ranking_profile,
            offset: request.offset,
            limit: request.limit,
            profile_enabled,
        },
    )
    .await?;
    if let Some(axes) = request.product_axes {
        let facets_started = profile_enabled.then(std::time::Instant::now);
        result
            .facets
            .extend(query_product_axis_facets(db, request, cte, &root, axes).await?);
        if let Some(started) = facets_started {
            tracing::debug!(target: "rustok_search::named_product_profile",
                axis_facets_us = started.elapsed().as_micros() as u64,
                "Named Product Search SKU axis facets");
        }
    }
    Ok(result)
}

struct RankedSearchPlan<'a> {
    cte: &'a str,
    base_values: Vec<Value>,
    filters: &'a FilterClause,
    query: &'a SearchQuery,
    ranking_profile: SearchRankingProfile,
    offset: i64,
    limit: i64,
    profile_enabled: bool,
}

async fn finalize_ranked_search(
    db: &DatabaseTransaction,
    plan: RankedSearchPlan<'_>,
) -> Result<SearchResult> {
    let RankedSearchPlan {
        cte,
        base_values,
        filters,
        query,
        ranking_profile,
        offset,
        limit,
        profile_enabled,
    } = plan;
    let page_started = profile_enabled.then(std::time::Instant::now);

    let total_statement = Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "{cte}
             SELECT COUNT(*) AS total,
                    COALESCE(BOOL_OR(source_module = 'commerce' AND entity_type = 'product'), FALSE)
                        AS has_catalog_matches
             FROM ranked
             WHERE {}",
            filters.clause
        ),
        base_values.clone(),
    );
    let totals = db
        .query_one_raw(total_statement)
        .await
        .map_err(Error::Database)?
        .ok_or_else(|| Error::Internal("Search count did not return an aggregate row".into()))?;
    let total = totals
        .try_get::<i64>("", "total")
        .map_err(Error::Database)?
        .max(0) as u64;
    let has_catalog_matches: bool = totals
        .try_get("", "has_catalog_matches")
        .map_err(Error::Database)?;

    let offset_param = 4 + filters.values.len();
    let limit_param = offset_param + 1;
    let sort_attribute_param = limit_param + 1;
    let sort_channel_param = sort_attribute_param + 1;
    let order_by = build_order_by_clause(query, sort_attribute_param, sort_channel_param);
    let mut paged_values = build_paged_values_from_base(base_values.clone(), offset, limit);
    if let Some(attribute_code) = normalized_sort_attribute_code(query) {
        paged_values.push(attribute_code.into());
        if let Some(channel_id) = query.channel_id {
            paged_values.push(channel_id.to_string().into());
        }
    }
    let items_statement = Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "{cte}
             SELECT id, entity_type, source_module, locale, title, snippet, score, payload
             FROM ranked
             WHERE {}
             {order_by}
             OFFSET ${offset_param}
             LIMIT ${limit_param}",
            filters.clause
        ),
        paged_values,
    );
    let items = db
        .query_all_raw(items_statement)
        .await
        .map_err(Error::Database)?
        .into_iter()
        .map(map_row_to_result_item)
        .collect::<Result<Vec<_>>>()?;

    let count_page_us = page_started.map(|started| started.elapsed().as_micros() as u64);
    let facets_started = profile_enabled.then(std::time::Instant::now);
    let facets_statement = Statement::from_sql_and_values(
        DbBackend::Postgres,
        format!(
            "{cte}
             SELECT 'entity_type'::text AS facet_name, entity_type AS facet_value, COUNT(*)::bigint AS facet_count
             FROM ranked
             WHERE {}
             GROUP BY entity_type

             UNION ALL

             SELECT 'source_module'::text AS facet_name, source_module AS facet_value, COUNT(*)::bigint AS facet_count
             FROM ranked
             WHERE {}
             GROUP BY source_module

             UNION ALL

             SELECT 'status'::text AS facet_name, status AS facet_value, COUNT(*)::bigint AS facet_count
             FROM ranked
             WHERE {}
             GROUP BY status
             ORDER BY facet_name, facet_count DESC, facet_value ASC",
            filters.clause, filters.clause, filters.clause
        ),
        base_values.clone(),
    );
    let mut facets = build_facets(
        db.query_all_raw(facets_statement)
            .await
            .map_err(Error::Database)?,
    )?;

    // Entity names are owner-local. Only actual Commerce matches can
    // contribute catalog facets.
    if has_catalog_matches {
        facets.extend(query_product_attribute_facets(db, cte, base_values, filters, query).await?);
    }

    if let (Some(count_page_us), Some(started)) = (count_page_us, facets_started) {
        tracing::debug!(target: "rustok_search::named_product_profile",
            count_page_us, root_facets_us = started.elapsed().as_micros() as u64,
            "Named Product Search count, page and root facets");
    }

    Ok(SearchResult {
        items,
        total,
        took_ms: 0,
        engine: SearchEngineKind::Postgres,
        ranking_profile,
        facets,
    })
}

async fn query_product_attribute_facets(
    db: &DatabaseTransaction,
    cte: &str,
    base_values: Vec<Value>,
    filters: &FilterClause,
    query: &SearchQuery,
) -> Result<Vec<SearchFacetGroup>> {
    let mut attribute_facet_values = base_values;
    let mut next_param = 4 + filters.values.len();
    let attribute_facet_scope = channel_scope_clause(
        "attribute_value",
        query,
        &mut attribute_facet_values,
        &mut next_param,
    );
    let attribute_facets_statement = Statement::from_sql_and_values(
        DbBackend::Postgres,
        build_product_attribute_facets_sql(cte, &filters.clause, &attribute_facet_scope),
        attribute_facet_values,
    );
    build_dynamic_facets(
        db.query_all_raw(attribute_facets_statement)
            .await
            .map_err(Error::Database)?,
    )
}

fn build_product_attribute_facets_sql(
    cte: &str,
    filters_clause: &str,
    attribute_facet_scope: &str,
) -> String {
    format!(
        "{cte}
         SELECT
            ('attr:' || (attribute_value.value ->> 'attribute_code'))::text AS facet_name,
            COALESCE(
                NULLIF(attribute_value.value ->> 'facet_bucket_key', ''),
                NULLIF(attribute_value.value ->> 'value_key', '')
            )::text AS facet_value,
            NULLIF(attribute_value.value ->> 'value_label', '')::text AS facet_label,
            COUNT(DISTINCT ranked.id)::bigint AS facet_count
         FROM ranked
         CROSS JOIN LATERAL jsonb_array_elements(
            CASE
                WHEN jsonb_typeof(ranked.facets -> 'attribute_values') = 'array'
                THEN ranked.facets -> 'attribute_values'
                ELSE '[]'::jsonb
            END
         ) AS attribute_value(value)
         WHERE {filters_clause}
           AND ranked.source_module = 'commerce'
           AND ranked.entity_type = 'product'
           AND {attribute_facet_scope}
           AND attribute_value.value ->> 'variant_id' IS NULL
           AND COALESCE(attribute_value.value -> 'is_filterable', 'false'::jsonb) = 'true'::jsonb
           AND COALESCE(attribute_value.value -> 'is_detached', 'false'::jsonb) = 'false'::jsonb
           AND COALESCE(
                NULLIF(attribute_value.value ->> 'facet_bucket_key', ''),
                NULLIF(attribute_value.value ->> 'value_key', '')
           ) IS NOT NULL
         GROUP BY
            attribute_value.value ->> 'attribute_code',
            COALESCE(
                NULLIF(attribute_value.value ->> 'facet_bucket_key', ''),
                NULLIF(attribute_value.value ->> 'value_key', '')
            ),
            NULLIF(attribute_value.value ->> 'value_label', '')
         ORDER BY facet_name, facet_count DESC, facet_value ASC"
    )
}

fn build_fts_cte(profile: SearchRankingProfile) -> String {
    let score_sql = profile.fts_score_sql();
    r#"
        WITH q AS (
            SELECT __TEXT_QUERY__ AS ts_query
        ),
        ranked AS (
            SELECT
                sd.document_id AS id,
                sd.document_key AS document_key,
                sd.document_id AS document_id,
                sd.entity_type AS entity_type,
                sd.source_module AS source_module,
                sd.status AS status,
                sd.locale AS locale,
                sd.title AS title,
                ts_headline('simple', sd.body, q.ts_query) AS snippet,
                __SCORE_SQL__ AS score,
                sd.payload AS payload,
                sd.facets AS facets,
                sd.is_public AS is_public,
                sd.updated_at AS updated_at
            FROM search_documents sd
            CROSS JOIN q
            WHERE sd.tenant_id = $1
              AND ($2 = '' OR sd.locale = $2)
              AND sd.search_vector @@ q.ts_query
        )
    "#
    .replace("__TEXT_QUERY__", &postgres_web_query(3))
    .replace("__SCORE_SQL__", score_sql)
}

fn build_typo_cte(profile: SearchRankingProfile) -> String {
    let score_sql = profile.typo_score_sql();
    r#"
        WITH candidate_keys AS (
            SELECT document_key
            FROM search_documents
            WHERE tenant_id = $1
              AND ($2 = '' OR locale = $2)
              AND lower(title) % lower($3)
            UNION
            SELECT document_key
            FROM search_documents
            WHERE tenant_id = $1
              AND ($2 = '' OR locale = $2)
              AND lower(COALESCE(slug, '')) % lower($3)
            UNION
            SELECT document_key
            FROM search_documents
            WHERE tenant_id = $1
              AND ($2 = '' OR locale = $2)
              AND lower(COALESCE(handle, '')) % lower($3)
            UNION
            SELECT document_key
            FROM search_documents
            WHERE tenant_id = $1
              AND ($2 = '' OR locale = $2)
              AND lower(COALESCE(keywords_text, '')) % lower($3)
        ),
        ranked AS (
            SELECT
                sd.document_id AS id,
                sd.document_key AS document_key,
                sd.document_id AS document_id,
                sd.entity_type AS entity_type,
                sd.source_module AS source_module,
                sd.status AS status,
                sd.locale AS locale,
                sd.title AS title,
                NULLIF(
                    COALESCE(sd.subtitle, sd.slug, sd.handle, ''),
                    ''
                ) AS snippet,
                __SCORE_SQL__ AS score,
                sd.payload AS payload,
                sd.facets AS facets,
                sd.is_public AS is_public,
                sd.updated_at AS updated_at
            FROM search_documents sd
            INNER JOIN candidate_keys candidates
                ON candidates.document_key = sd.document_key
            WHERE sd.tenant_id = $1
              AND ($2 = '' OR sd.locale = $2)
        )
    "#
    .replace("__SCORE_SQL__", score_sql)
}

fn bind_list(values: &[String], bound_values: &mut Vec<Value>, next_param: &mut usize) -> String {
    values
        .iter()
        .map(|value| {
            let placeholder = format!("${}", *next_param);
            bound_values.push(value.clone().into());
            *next_param += 1;
            placeholder
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn bind_uuid_list(
    values: &[uuid::Uuid],
    bound_values: &mut Vec<Value>,
    next_param: &mut usize,
) -> String {
    values
        .iter()
        .map(|value| {
            let placeholder = format!("${}", *next_param);
            bound_values.push((*value).into());
            *next_param += 1;
            placeholder
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn channel_scope_clause(
    alias: &str,
    query: &SearchQuery,
    bound_values: &mut Vec<Value>,
    next_param: &mut usize,
) -> String {
    match query.channel_id {
        Some(channel_id) => {
            let placeholder = format!("${}", *next_param);
            bound_values.push(channel_id.to_string().into());
            *next_param += 1;
            // A channel-specific value shadows the global value for this
            // attribute; otherwise global Product attributes remain visible.
            format!(
                "(
                    {alias}.value ->> 'channel_id' = {placeholder}
                    OR (
                        {alias}.value ->> 'channel_id' IS NULL
                        AND NOT EXISTS (
                            SELECT 1
                            FROM jsonb_array_elements(
                                CASE
                                    WHEN jsonb_typeof(ranked.facets -> 'attribute_values') = 'array'
                                    THEN ranked.facets -> 'attribute_values'
                                    ELSE '[]'::jsonb
                                END
                            ) AS channel_override(value)
                            WHERE channel_override.value ->> 'attribute_code' =
                                  {alias}.value ->> 'attribute_code'
                              AND channel_override.value ->> 'variant_id' IS NULL
                              AND channel_override.value ->> 'channel_id' = {placeholder}
                        )
                    )
                )"
            )
        }
        None => format!("{alias}.value ->> 'channel_id' IS NULL"),
    }
}

fn normalized_sort_attribute_code(query: &SearchQuery) -> Option<String> {
    query
        .sort_attribute_code
        .as_ref()
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
}

fn build_order_by_clause(
    query: &SearchQuery,
    sort_attribute_param: usize,
    sort_channel_param: usize,
) -> String {
    if normalized_sort_attribute_code(query).is_none() {
        return "ORDER BY score DESC, updated_at DESC, document_key ASC".to_string();
    }

    let direction = if query.sort_desc { "DESC" } else { "ASC" };
    let attribute_values = "CASE
        WHEN jsonb_typeof(ranked.facets -> 'attribute_values') = 'array'
        THEN ranked.facets -> 'attribute_values'
        ELSE '[]'::jsonb
    END";
    let channel_scope = if query.channel_id.is_some() {
        format!(
            "(
                attribute_value.value ->> 'channel_id' = ${sort_channel_param}
                OR (
                    attribute_value.value ->> 'channel_id' IS NULL
                    AND NOT EXISTS (
                        SELECT 1
                        FROM jsonb_array_elements({attribute_values}) AS channel_override(value)
                        WHERE channel_override.value ->> 'attribute_code' =
                              attribute_value.value ->> 'attribute_code'
                          AND channel_override.value ->> 'variant_id' IS NULL
                          AND channel_override.value ->> 'channel_id' = ${sort_channel_param}
                    )
                )
            )"
        )
    } else {
        "attribute_value.value ->> 'channel_id' IS NULL".to_string()
    };

    format!(
        "ORDER BY (
            SELECT (attribute_value.value ->> 'value_number')::numeric
            FROM jsonb_array_elements({attribute_values}) AS attribute_value(value)
            WHERE ranked.source_module = 'commerce'
              AND ranked.entity_type = 'product'
              AND attribute_value.value ->> 'variant_id' IS NULL
              AND attribute_value.value ->> 'attribute_code' = ${sort_attribute_param}
              AND {channel_scope}
              AND COALESCE(attribute_value.value -> 'is_sortable', 'false'::jsonb) = 'true'::jsonb
              AND COALESCE(attribute_value.value -> 'is_detached', 'false'::jsonb) = 'false'::jsonb
              AND COALESCE(attribute_value.value ->> 'value_number', '') ~ '^-?[0-9]+(\\.[0-9]+)?$'
            ORDER BY (attribute_value.value ->> 'value_number')::numeric {direction}
            LIMIT 1
        ) {direction} NULLS LAST,
        (
            SELECT attribute_value.value ->> 'sort_value'
            FROM jsonb_array_elements({attribute_values}) AS attribute_value(value)
            WHERE ranked.source_module = 'commerce'
              AND ranked.entity_type = 'product'
              AND attribute_value.value ->> 'variant_id' IS NULL
              AND attribute_value.value ->> 'attribute_code' = ${sort_attribute_param}
              AND {channel_scope}
              AND COALESCE(attribute_value.value -> 'is_sortable', 'false'::jsonb) = 'true'::jsonb
              AND COALESCE(attribute_value.value -> 'is_detached', 'false'::jsonb) = 'false'::jsonb
              AND NOT (COALESCE(attribute_value.value ->> 'value_number', '') ~ '^-?[0-9]+(\\.[0-9]+)?$')
            ORDER BY attribute_value.value ->> 'sort_value' {direction}
            LIMIT 1
        ) {direction} NULLS LAST,
        score DESC, updated_at DESC, document_key ASC"
    )
}

fn build_base_values(
    tenant_id: uuid::Uuid,
    locale: &str,
    trimmed_query: &str,
    filter_values: &[Value],
) -> Vec<Value> {
    let mut values = vec![
        tenant_id.into(),
        locale.to_string().into(),
        trimmed_query.to_string().into(),
    ];
    values.extend(filter_values.iter().cloned());
    values
}

fn build_paged_values_from_base(mut values: Vec<Value>, offset: i64, limit: i64) -> Vec<Value> {
    values.push(offset.into());
    values.push(limit.into());
    values
}

fn should_run_typo_fallback(query: &str) -> bool {
    let normalized = query.trim();
    normalized.chars().count() >= 4
        && normalized
            .split_whitespace()
            .all(|token| token.chars().count() >= 3)
}

fn map_row_to_result_item(row: QueryResult) -> Result<SearchResultItem> {
    let id = row.try_get("", "id").map_err(Error::Database)?;
    let entity_type = row
        .try_get::<String>("", "entity_type")
        .map_err(Error::Database)?;
    let source_module = row
        .try_get::<String>("", "source_module")
        .map_err(Error::Database)?;
    let title = row
        .try_get::<String>("", "title")
        .map_err(Error::Database)?;
    let snippet = row
        .try_get::<Option<String>>("", "snippet")
        .map_err(Error::Database)?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let score = row
        .try_get::<f64>("", "score")
        .or_else(|_| row.try_get::<f32>("", "score").map(|value| value as f64))
        .map_err(Error::Database)?;
    let locale = row
        .try_get::<String>("", "locale")
        .map(Some)
        .map_err(Error::Database)?;
    let payload = row
        .try_get::<serde_json::Value>("", "payload")
        .map_err(Error::Database)?;

    Ok(SearchResultItem {
        id,
        entity_type,
        source_module,
        title,
        snippet,
        score,
        locale,
        payload,
    })
}

fn build_facets(rows: Vec<QueryResult>) -> Result<Vec<SearchFacetGroup>> {
    let mut entity_type = Vec::new();
    let mut source_module = Vec::new();
    let mut status = Vec::new();

    for row in rows {
        let facet_name = row
            .try_get::<String>("", "facet_name")
            .map_err(Error::Database)?;
        let bucket = SearchFacetBucket {
            value: row
                .try_get::<String>("", "facet_value")
                .map_err(Error::Database)?,
            label: None,
            count: row
                .try_get::<i64>("", "facet_count")
                .map_err(Error::Database)?
                .max(0) as u64,
        };

        match facet_name.as_str() {
            "entity_type" => entity_type.push(bucket),
            "source_module" => source_module.push(bucket),
            "status" => status.push(bucket),
            _ => {}
        }
    }

    Ok(vec![
        SearchFacetGroup {
            name: "entity_type".to_string(),
            buckets: entity_type,
        },
        SearchFacetGroup {
            name: "source_module".to_string(),
            buckets: source_module,
        },
        SearchFacetGroup {
            name: "status".to_string(),
            buckets: status,
        },
    ])
}

fn build_dynamic_facets(rows: Vec<QueryResult>) -> Result<Vec<SearchFacetGroup>> {
    let mut groups = std::collections::BTreeMap::<String, Vec<SearchFacetBucket>>::new();

    for row in rows {
        let facet_name = row
            .try_get::<String>("", "facet_name")
            .map_err(Error::Database)?;
        let bucket = SearchFacetBucket {
            value: row
                .try_get::<String>("", "facet_value")
                .map_err(Error::Database)?,
            label: row
                .try_get::<Option<String>>("", "facet_label")
                .map_err(Error::Database)?,
            count: row
                .try_get::<i64>("", "facet_count")
                .map_err(Error::Database)?
                .max(0) as u64,
        };
        groups.entry(facet_name).or_default().push(bucket);
    }

    Ok(groups
        .into_iter()
        .map(|(name, buckets)| SearchFacetGroup { name, buckets })
        .collect())
}

fn empty_facets() -> Vec<SearchFacetGroup> {
    vec![
        SearchFacetGroup {
            name: "entity_type".to_string(),
            buckets: Vec::new(),
        },
        SearchFacetGroup {
            name: "source_module".to_string(),
            buckets: Vec::new(),
        },
        SearchFacetGroup {
            name: "status".to_string(),
            buckets: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::{
        SearchAudienceDocumentScope, build_filter_clause, build_fts_cte, build_order_by_clause,
        build_product_attribute_facets_sql, build_typo_cte, should_run_typo_fallback,
    };
    use crate::{
        SearchRankingProfile,
        engine::{SearchAttributeFilter, SearchQuery},
    };
    use rustok_api::search_publication::SearchPublicationCopy;
    use uuid::Uuid;

    fn query_with_categories(category_ids: Vec<Uuid>) -> SearchQuery {
        SearchQuery {
            tenant_id: None,
            locale: None,
            channel_id: None,
            original_query: "phone".to_string(),
            query: "phone".to_string(),
            ranking_profile: SearchRankingProfile::Balanced,
            preset_key: None,
            limit: 10,
            offset: 0,
            published_only: false,
            entity_types: Vec::new(),
            source_modules: Vec::new(),
            statuses: Vec::new(),
            category_ids,
            tag: None,
            attribute_filters: Vec::new(),
            sort_attribute_code: None,
            sort_desc: false,
        }
    }

    #[test]
    fn axis_filter_has_one_bounded_parameter_and_normalizes_choices() {
        let pair = (Uuid::from_u128(1), Uuid::from_u128(2));
        let axes = super::ProductAxisFilter::new(&[pair, pair]).unwrap();
        let query = query_with_categories(Vec::new());
        let mut filters = build_filter_clause(&query, 4, None, None);
        axes.apply(&mut filters, false);
        assert_eq!(filters.values.len(), 1);
        assert!(filters.clause.contains("jsonb_each($4::jsonb -> 'axes')"));
        assert!(filters.clause.contains("($4::jsonb -> 'categories')"));
        assert!(filters.clause.contains("sku.value -> 'axis_values'"));
        assert!(!filters.clause.contains(&pair.1.to_string()));
        assert_eq!(
            axes.axes[&pair.0],
            std::collections::BTreeSet::from([pair.1])
        );
        assert!(super::ProductAxisFilter::new(&[(Uuid::nil(), pair.1)]).is_err());
        assert!(super::ProductAxisFilter::new(&[pair; 161]).is_err());
        let nine_axes: Vec<_> = (1..=9).map(|id| (Uuid::from_u128(id), pair.1)).collect();
        assert!(super::ProductAxisFilter::new(&nine_axes).is_err());
        let too_many_choices: Vec<_> = (2..=22).map(|id| (pair.0, Uuid::from_u128(id))).collect();
        assert!(super::ProductAxisFilter::new(&too_many_choices).is_err());
    }

    #[test]
    fn axis_facet_admission_must_cover_exact_requested_groups() {
        use rustok_search_ports::embedded::{ProductAxisFacetAdmission, ProductAxisReadAdmission};
        use std::collections::{BTreeMap, BTreeSet};

        let axis = Uuid::from_u128(1);
        let wanted = BTreeSet::from([axis]);
        let mut filter = super::ProductAxisFilter::new(&[]).unwrap();
        assert!(
            filter
                .set_admission(wanted.clone(), ProductAxisReadAdmission::default())
                .is_err()
        );
        assert!(
            filter
                .set_admission(
                    wanted.clone(),
                    ProductAxisReadAdmission {
                        products: BTreeMap::new(),
                        categories: Vec::new(),
                        facets: BTreeMap::from([(
                            axis,
                            ProductAxisFacetAdmission {
                                categories: Vec::new(),
                                options: vec![Uuid::nil()],
                            }
                        )]),
                    }
                )
                .is_err()
        );
        assert!(
            filter
                .set_admission(
                    wanted,
                    ProductAxisReadAdmission {
                        products: BTreeMap::new(),
                        categories: Vec::new(),
                        facets: BTreeMap::from([(axis, ProductAxisFacetAdmission::default())]),
                    }
                )
                .is_ok()
        ); // Explicitly admitted with no eligible categories or options.
    }

    #[test]
    fn filter_clause_uses_bound_parameters() {
        let filters = build_filter_clause(
            &SearchQuery {
                tenant_id: None,
                locale: None,
                channel_id: None,
                original_query: "phone".to_string(),
                query: "phone".to_string(),
                ranking_profile: SearchRankingProfile::Balanced,
                preset_key: None,
                limit: 10,
                offset: 0,
                published_only: true,
                entity_types: vec!["product".to_string()],
                source_modules: vec!["commerce".to_string()],
                statuses: vec!["active".to_string()],
                category_ids: Vec::new(),
                tag: None,
                attribute_filters: Vec::new(),
                sort_attribute_code: None,
                sort_desc: false,
            },
            4,
            None,
            None,
        );

        assert_eq!(
            filters.clause,
            "is_public = TRUE AND entity_type IN ($4) AND source_module IN ($5) AND status IN ($6)"
        );
        assert_eq!(filters.values.len(), 3);
    }

    #[test]
    fn exact_blog_tag_filter_is_applied_before_pagination() {
        let mut query = query_with_categories(Vec::new());
        query.tag = Some("новости".to_string());
        let filter = build_filter_clause(&query, 4, None, None);
        assert!(filter.clause.contains(
            "source_module = 'blog' AND entity_type = 'blog_post' AND (facets -> 'tag_keys') ? $4"
        ));
        assert_eq!(filter.values.len(), 1, "tag must be a bound value");
    }

    #[test]
    fn category_filter_is_module_neutral() {
        let filters = build_filter_clause(
            &query_with_categories(vec![Uuid::from_u128(7)]),
            4,
            None,
            None,
        );

        // Product category memberships are projected into the document. Other
        // modules can still match their own document id or neutral category facet.
        for marker in [
            "id IN ($4)",
            "OR ranked.facets ->> 'category_id' IN ($5)",
            "ranked.facets -> 'category_ids'",
            "?| ARRAY[$5]",
        ] {
            assert!(filters.clause.contains(marker), "missing {marker}");
        }
        for forbidden in ["'forum'", "forum_category", "index_"] {
            assert!(!filters.clause.contains(forbidden), "leaked {forbidden}");
        }
        assert_eq!(filters.values.len(), 2);
    }

    #[test]
    fn product_attribute_filters_use_owner_facets_and_keep_channel_scope() {
        let mut query = query_with_categories(Vec::new());
        query.channel_id = Some(Uuid::from_u128(99));
        query.attribute_filters.push(SearchAttributeFilter {
            attribute_code: "color".into(),
            values: vec!["blue".into()],
            min: None,
            max: None,
        });

        let filters = build_filter_clause(&query, 4, None, None);
        for marker in [
            "jsonb_array_elements",
            "iav.value ->> 'variant_id' IS NULL",
            "iav.value ->> 'attribute_code' = $4",
            "iav.value ->> 'channel_id' = $5",
            "channel_override.value ->> 'channel_id' = $5",
            "NOT EXISTS",
            "iav.value ->> 'facet_bucket_key' IN ($6)",
            "is_filterable",
            "is_detached",
        ] {
            assert!(filters.clause.contains(marker), "missing {marker}");
        }
        assert!(!filters.clause.contains("index_"));
        assert_eq!(filters.values.len(), 3);
    }

    #[test]
    fn product_attribute_range_filters_use_numeric_owner_values() {
        let mut query = query_with_categories(Vec::new());
        query.attribute_filters.push(SearchAttributeFilter {
            attribute_code: "weight".into(),
            values: Vec::new(),
            min: Some("1.5".into()),
            max: Some("5".into()),
        });

        let filters = build_filter_clause(&query, 4, None, None);
        assert!(filters.clause.contains("iav.value ->> 'value_number'"));
        assert!(filters.clause.contains("::numeric >= $5::numeric"));
        assert!(filters.clause.contains("::numeric <= $6::numeric"));
        assert!(!filters.clause.contains("index_"));
        assert_eq!(filters.values.len(), 3);
    }

    #[test]
    fn product_attribute_facets_are_aggregated_from_owner_documents() {
        let sql = build_product_attribute_facets_sql("WITH ranked AS (SELECT 1)", "TRUE", "TRUE");
        for marker in [
            "jsonb_array_elements",
            "ranked.facets -> 'attribute_values'",
            "attribute_value.value ->> 'attribute_code'",
            "attribute_value.value ->> 'variant_id' IS NULL",
            "is_filterable",
            "facet_bucket_key",
            "COUNT(DISTINCT ranked.id)",
        ] {
            assert!(sql.contains(marker), "missing {marker}");
        }
        assert!(!sql.contains("index_"));
    }

    #[test]
    fn postgres_product_query_builder_has_no_retired_index_table_dependency() {
        let source = include_str!("pg_engine.rs");
        let retired_category_table = ["index_", "product_categories"].join("");
        let retired_attribute_table = ["index_", "product_attribute_values"].join("");
        assert!(!source.contains(retired_category_table.as_str()));
        assert!(!source.contains(retired_attribute_table.as_str()));
    }

    #[test]
    fn restricted_audience_scope_bounds_gated_modules_and_keeps_public_modules() {
        let scope = SearchAudienceDocumentScope::new(
            vec!["forum".to_string(), "events".to_string()],
            vec![
                ("forum".to_string(), Uuid::from_u128(11)),
                ("events".to_string(), Uuid::from_u128(12)),
            ],
        )
        .expect("valid scope");

        let clause = build_filter_clause(&query_with_categories(vec![]), 4, None, Some(&scope));

        assert_eq!(
            clause.clause,
            "(source_module NOT IN ($4, $5) OR (source_module = $6 AND document_id IN ($7)) OR (source_module = $8 AND document_id IN ($9)))"
        );
        assert_eq!(clause.values.len(), 6);
    }

    #[test]
    fn gated_document_permission_never_crosses_a_module_boundary() {
        let shared_uuid = Uuid::from_u128(42);
        let only_blog = SearchAudienceDocumentScope::new(
            vec!["blog".to_string(), "forum".to_string()],
            vec![("blog".to_string(), shared_uuid)],
        )
        .expect("blog-only approval");
        let clause = build_filter_clause(&query_with_categories(vec![]), 4, None, Some(&only_blog));
        assert!(
            clause
                .clause
                .contains("(source_module = $6 AND document_id IN ($7))")
        );
        assert!(!clause.clause.contains("source_module = $8"));
        assert_eq!(clause.values.len(), 4);
        assert!(
            SearchAudienceDocumentScope::new(
                vec!["blog".to_string()],
                vec![("forum".to_string(), shared_uuid)]
            )
            .is_err(),
            "an unrelated module's authorization cannot enter the scope"
        );
    }

    #[test]
    fn exact_publication_scope_fences_the_row_queried_after_owner_admission() {
        let id = Uuid::from_u128(42);
        let proof = SearchPublicationCopy {
            id,
            locale: "fr".into(),
            revision: std::num::NonZeroU64::new(7).unwrap(),
            title: "Titre".into(),
        };
        let exact = vec![("records".into(), "note".into(), proof)];
        let scope = SearchAudienceDocumentScope::new(vec!["records".into()], vec![])
            .unwrap()
            .with_exact_copies(exact.clone())
            .unwrap();
        let clause = build_filter_clause(&query_with_categories(vec![]), 4, None, Some(&scope));
        assert!(clause.clause.contains(
            "ranked.source_module, ranked.entity_type, ranked.document_id, ranked.locale"
        ));
        assert!(
            clause
                .clause
                .contains("ranked.payload #> '{module_record,revision}', ranked.title")
        );
        assert!(clause.clause.contains("jsonb_to_recordset($5::jsonb)"));
        assert_eq!(clause.values.len(), 2);
        assert!(
            SearchAudienceDocumentScope::new(vec!["records".into()], vec![("records".into(), id)])
                .unwrap()
                .with_exact_copies(exact)
                .is_err()
        );
    }

    #[test]
    fn restricted_audience_scope_without_authorized_ids_hides_gated_modules() {
        let scope = SearchAudienceDocumentScope::new(vec!["forum".to_string()], Vec::new())
            .expect("valid scope");

        let clause = build_filter_clause(&query_with_categories(vec![]), 4, None, Some(&scope));

        assert_eq!(clause.clause, "source_module NOT IN ($4)");
        assert_eq!(clause.values.len(), 1);
    }

    #[test]
    fn unrestricted_audience_scope_adds_no_predicate() {
        let scope = SearchAudienceDocumentScope::unrestricted();

        let clause = build_filter_clause(&query_with_categories(vec![]), 4, None, Some(&scope));

        assert_eq!(clause.clause, "TRUE");
        assert!(clause.values.is_empty());
    }

    #[test]
    fn audience_scope_rejects_invalid_modules_and_nil_document_ids() {
        assert!(
            SearchAudienceDocumentScope::new(vec!["forum'); DROP TABLE".to_string()], Vec::new())
                .is_err()
        );
        assert!(
            SearchAudienceDocumentScope::new(
                vec!["forum".to_string()],
                vec![("forum".to_string(), Uuid::nil())],
            )
            .is_err()
        );
    }

    #[test]
    fn typo_fallback_requires_meaningful_query_length() {
        assert!(!should_run_typo_fallback("tv"));
        assert!(!should_run_typo_fallback("ёж"));
        assert!(!should_run_typo_fallback("красный ёж"));
        assert!(!should_run_typo_fallback("red tv"));
        assert!(should_run_typo_fallback("iphnoe"));
        assert!(should_run_typo_fallback("поикс"));
        assert!(should_run_typo_fallback("samsnug phone"));
    }

    #[test]
    fn both_ranked_queries_break_page_ties_with_the_unique_document_key() {
        let mut query = query_with_categories(Vec::new());
        assert!(build_order_by_clause(&query, 6, 7).ends_with("updated_at DESC, document_key ASC"));
        query.sort_attribute_code = Some("price".into());
        query.sort_desc = true;
        query.channel_id = Some(Uuid::from_u128(99));
        let sort = build_order_by_clause(&query, 6, 7);
        for marker in [
            "jsonb_array_elements",
            "value_number",
            "is_sortable",
            "attribute_value.value ->> 'channel_id' = $7",
            "channel_override.value ->> 'channel_id' = $7",
            "NOT EXISTS",
            "DESC",
        ] {
            assert!(sort.contains(marker), "missing {marker}");
        }
        assert!(!sort.contains("index_"));
        assert!(build_fts_cte(query.ranking_profile).contains("sd.document_key AS document_key"));
        let typo = build_typo_cte(query.ranking_profile);
        assert!(typo.contains("sd.document_key AS document_key"));
        assert!(typo.contains("lower(title) % lower($3)"));
    }

    #[tokio::test]
    #[ignore = "requires an isolated RUSTOK_SEARCH_TEST_DATABASE_URL"]
    async fn postgres_returns_stable_pages_across_equal_ranks() {
        use crate::{PgSearchEngine, SearchEngine};
        use rustok_core::Error;
        use sea_orm::{ConnectOptions, ConnectionTrait, Database, DbBackend};

        let url = std::env::var("RUSTOK_SEARCH_TEST_DATABASE_URL").unwrap();
        let mut options = ConnectOptions::new(url);
        options.min_connections(1).max_connections(1);
        let db = Database::connect(options).await.unwrap();
        assert_eq!(db.get_database_backend(), DbBackend::Postgres);
        db.execute_unprepared(
            r#"
            CREATE TEMP TABLE search_documents AS
            SELECT key::text AS document_key,
                '00000000-0000-0000-0000-000000000001'::uuid AS tenant_id,
                id::uuid AS document_id, 'article'::text AS entity_type,
                'fixture'::text AS source_module, 'published'::text AS status,
                'en'::text AS locale, 'quantum'::text AS title, ''::text AS body,
                NULL::text AS subtitle, NULL::text AS slug, NULL::text AS handle,
                NULL::text AS keywords_text, '{}'::jsonb AS payload, '{}'::jsonb AS facets,
                TRUE AS is_public, '2026-01-01'::timestamptz AS updated_at,
                NULL::timestamptz AS created_at, NULL::timestamptz AS published_at,
                to_tsvector('simple', 'quantum') AS search_vector
            FROM (VALUES
                ('b', '00000000-0000-0000-0000-000000000003'),
                ('a', '00000000-0000-0000-0000-000000000002')
            ) AS docs(key, id)
            "#,
        )
        .await
        .unwrap();
        let engine = PgSearchEngine::new(db);
        let mut query = query_with_categories(Vec::new());
        query.tenant_id = Some(Uuid::from_u128(1));
        query.query = "quantum".into();
        query.original_query = query.query.clone();
        query.limit = 1;
        let first = engine.search(query.clone()).await.unwrap();
        assert_eq!(first.total, 2);
        assert_eq!(first.items[0].id, Uuid::from_u128(2));
        query.offset = 1;
        let second = engine.search(query.clone()).await.unwrap();
        assert_eq!(second.total, 2);
        assert_eq!(second.items[0].id, Uuid::from_u128(3));
        assert_eq!(first.facets, second.facets);

        query.query = "QUANTUMM".into();
        query.original_query = query.query.clone();
        let typo = engine.search(query.clone()).await.unwrap();
        assert_eq!(typo.total, 2);
        if let Ok(offset) = usize::try_from(u64::MAX) {
            query.offset = offset;
            assert!(matches!(
                engine.search(query).await,
                Err(Error::Validation(_))
            ));
        }
    }
}

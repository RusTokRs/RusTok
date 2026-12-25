//! Product-owned source for Search documents.
//!
//! Search owns document storage and retrieval. Product owns the public facts used to build each
//! locale document; this source reads those facts through the selected Product CatalogService.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use async_trait::async_trait;
use chrono::SecondsFormat;
use rust_decimal::Decimal;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, EntityTrait,
    FromQueryResult, QueryFilter, QueryOrder, QuerySelect, Statement, TransactionTrait,
    Value as DbValue, sea_query::Expr,
};
use serde_json::{Value as JsonValue, json};
use uuid::Uuid;

use rustok_api::PortContext;
use rustok_channel_ports::{ChannelActiveIdentityTransactionReadPort, ChannelSelection};
use rustok_core::{Error, ModuleRuntimeExtensions, Result};
use rustok_search_ports::embedded::{
    MAX_PRODUCT_AXIS_READ_PRODUCTS, MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY,
    SearchConsistencyKey, SearchConsistencyReadPort, SearchProjectionDocument,
    SearchProjectionPage, SearchProjectionSource, SearchProjectionSourceFactory,
};

use crate::search_consistency::{
    NEUTRAL_SEARCH_PRODUCT_SQL, SearchConsistencyReader, load_neutral_search_product_locales,
};
use crate::{
    CatalogService, ProductCatalogReadRuntime, ProductSearchAttributeValue,
    ProductSearchDocumentFacts, product_attribute_boolean_term, product_attribute_date_term,
    product_attribute_datetime_term, product_attribute_decimal_term,
    product_attribute_integer_term, product_attribute_option_term, product_attribute_text_term,
};

pub(crate) const COMMERCE_SEARCH_SOURCE_MODULE: &str = "commerce";
const PRODUCT_SEARCH_PROJECTION_PAGE_SIZE: usize = 16;

pub(crate) const SEARCH_PROJECTION_PROFILE_TARGET: &str =
    "rustok_product::search_projection_profile";

/// A no-op when DEBUG is filtered out. Laps are sequential wall time, not
/// PostgreSQL CPU time, and are never attached to the projected document.
pub(crate) struct SearchProjectionTimer(Option<std::time::Instant>);

impl SearchProjectionTimer {
    pub(crate) fn new(enabled: bool) -> Self {
        Self(enabled.then(std::time::Instant::now))
    }

    pub(crate) fn lap_us(&mut self) -> u64 {
        let Some(started) = &mut self.0 else { return 0 };
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(*started).as_micros() as u64;
        *started = now;
        elapsed
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ProductSearchProjectionSourceFactory;

impl SearchProjectionSourceFactory for ProductSearchProjectionSourceFactory {
    fn source_module(&self) -> &'static str {
        COMMERCE_SEARCH_SOURCE_MODULE
    }

    fn build(&self, db: DatabaseConnection) -> Arc<dyn SearchProjectionSource> {
        Arc::new(ProductSearchProjectionSource { db, catalog: None })
    }

    fn build_with_extensions(
        &self,
        db: DatabaseConnection,
        extensions: &ModuleRuntimeExtensions,
    ) -> Arc<dyn SearchProjectionSource> {
        let catalog = extensions
            .get::<ProductCatalogReadRuntime>()
            .and_then(|runtime| runtime.search_projection_catalog_service());
        Arc::new(ProductSearchProjectionSource { db, catalog })
    }
}

struct ProductSearchProjectionSource {
    db: DatabaseConnection,
    catalog: Option<Arc<CatalogService>>,
}

#[derive(Debug, FromQueryResult)]
struct ProductLocaleCountRow {
    product_id: Uuid,
    locale_count: i64,
}

#[async_trait]
impl SearchProjectionSource for ProductSearchProjectionSource {
    fn source_module(&self) -> &'static str {
        COMMERCE_SEARCH_SOURCE_MODULE
    }

    fn reindex_entity_type(&self) -> Option<&'static str> {
        Some("product")
    }

    fn is_available(&self) -> bool {
        self.catalog.is_some()
    }

    fn replaces_legacy_document_keys(&self) -> bool {
        true
    }

    async fn list_public_documents(
        &self,
        tenant_id: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        self.require_catalog()?;
        let transaction = self.db.begin().await.map_err(Error::Database)?;
        let page = self
            .list_public_documents_in_transaction(&transaction, tenant_id, after, limit)
            .await?;
        transaction.commit().await.map_err(Error::Database)?;
        Ok(page)
    }

    async fn load_public_entity(
        &self,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        self.require_catalog()?;
        let transaction = self.db.begin().await.map_err(Error::Database)?;
        let documents = self
            .load_public_entity_in_transaction(&transaction, tenant_id, entity_type, entity_id)
            .await?;
        transaction.commit().await.map_err(Error::Database)?;
        Ok(documents)
    }

    async fn list_public_documents_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        after: Option<String>,
        limit: usize,
    ) -> Result<SearchProjectionPage> {
        let catalog = self.require_catalog()?;
        if tenant_id.is_nil() {
            return Err(Error::Validation(
                "Product Search projection requires a non-nil tenant id".to_string(),
            ));
        }

        // Advance over bounded owner candidates, even when a candidate has
        // become ineligible by the time its facts are read.
        let page_limit = limit.clamp(1, PRODUCT_SEARCH_PROJECTION_PAGE_SIZE);
        let after_key = decode_cursor(after.as_deref())?;
        let candidates = SearchConsistencyReadPort::page(
            &SearchConsistencyReader,
            transaction,
            tenant_id,
            after_key.as_ref(),
            page_limit,
        )
        .await?;

        let product_ids = candidates
            .iter()
            .map(|candidate| candidate.document_id)
            .collect::<BTreeSet<_>>();
        ensure_locale_document_bound(transaction, tenant_id, &product_ids).await?;

        let next_cursor = if candidates.len() == page_limit {
            candidates
                .last()
                .map(|candidate| format!("{}:{}", candidate.document_id, candidate.locale))
        } else {
            None
        };

        let mut documents = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            let facts = catalog
                .project_search_document_facts_in(
                    transaction,
                    tenant_id,
                    candidate.document_id,
                    &candidate.locale,
                    rustok_api::PLATFORM_FALLBACK_LOCALE,
                    None,
                )
                .await
                .map_err(|error| {
                    Error::External(format!("Product owner Search projection failed: {error}"))
                })?;

            if let Some(facts) = facts {
                documents.push(build_search_projection_document(
                    tenant_id,
                    candidate.document_id,
                    &candidate.locale,
                    None,
                    &facts,
                )?);
            }
        }

        Ok(SearchProjectionPage {
            documents,
            next_cursor,
        })
    }

    async fn load_public_entity_in_transaction(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        entity_type: &str,
        entity_id: Uuid,
    ) -> Result<Vec<SearchProjectionDocument>> {
        if entity_type != "product" {
            return Err(Error::Validation(format!(
                "Product Search source cannot load entity type '{entity_type}'"
            )));
        }
        if tenant_id.is_nil() || entity_id.is_nil() {
            return Err(Error::Validation(
                "Product Search entity refresh requires non-nil tenant and product ids".to_string(),
            ));
        }
        let catalog = self.require_catalog()?;

        let locales = load_neutral_search_product_locales(
            transaction,
            tenant_id,
            entity_id,
            (MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY + 1) as i64,
        )
        .await?;

        if locales.len() > MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY {
            return Err(Error::Validation(format!(
                "Product {entity_id} exceeds the Search projection limit of \
                 {MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY} locale documents"
            )));
        }

        let mut documents = Vec::with_capacity(locales.len());
        for locale in locales {
            let normalized = rustok_api::normalize_locale_tag(&locale).ok_or_else(|| {
                Error::Validation(format!(
                    "Product {entity_id} has an invalid Search locale '{}'",
                    locale
                ))
            })?;
            if normalized != locale {
                return Err(Error::Validation(format!(
                    "Product {entity_id} has a non-canonical Search locale '{}'",
                    locale
                )));
            }

            let facts = catalog
                .project_search_document_facts_in(
                    transaction,
                    tenant_id,
                    entity_id,
                    &locale,
                    rustok_api::PLATFORM_FALLBACK_LOCALE,
                    None,
                )
                .await
                .map_err(|error| {
                    Error::External(format!("Product owner Search projection failed: {error}"))
                })?;

            if let Some(facts) = facts {
                documents.push(build_search_projection_document(
                    tenant_id, entity_id, &locale, None, &facts,
                )?);
            }
        }
        Ok(documents)
    }
}

impl ProductSearchProjectionSource {
    fn require_catalog(&self) -> Result<&CatalogService> {
        self.catalog.as_deref().ok_or_else(|| {
            Error::External("Product Search projection catalog runtime is unavailable".to_owned())
        })
    }
}

fn decode_cursor(cursor: Option<&str>) -> Result<Option<SearchConsistencyKey>> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    let (product_id, locale) = cursor.split_once(':').ok_or_else(|| {
        Error::Validation("Product Search cursor must contain product id and locale".to_string())
    })?;
    let document_id = Uuid::parse_str(product_id).map_err(|_| {
        Error::Validation("Product Search cursor contains an invalid product id".to_string())
    })?;
    let normalized_locale = rustok_api::normalize_locale_tag(locale).ok_or_else(|| {
        Error::Validation("Product Search cursor contains an invalid locale".to_string())
    })?;
    if normalized_locale != locale {
        return Err(Error::Validation(
            "Product Search cursor locale is not canonical".to_string(),
        ));
    }
    Ok(Some(SearchConsistencyKey {
        document_id,
        locale: normalized_locale,
    }))
}

async fn ensure_locale_document_bound(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    product_ids: &BTreeSet<Uuid>,
) -> Result<()> {
    if product_ids.is_empty() {
        return Ok(());
    }

    let placeholders = (0..product_ids.len())
        .map(|index| format!(concat!("$", "{}"), index + 2))
        .collect::<Vec<_>>()
        .join(", ");
    let mut values = Vec::<DbValue>::with_capacity(product_ids.len() + 1);
    values.push(tenant_id.into());
    values.extend(product_ids.iter().copied().map(Into::into));

    let sql = format!(
        "SELECT t.product_id, COUNT(*)::bigint AS locale_count
         FROM products p
         INNER JOIN product_translations t
           ON t.product_id = p.id AND t.tenant_id = p.tenant_id
         WHERE p.tenant_id = $1 AND {NEUTRAL_SEARCH_PRODUCT_SQL} AND p.id IN ({placeholders})
         GROUP BY t.product_id"
    );
    let rows = ProductLocaleCountRow::find_by_statement(Statement::from_sql_and_values(
        DbBackend::Postgres,
        sql,
        values,
    ))
    .all(transaction)
    .await
    .map_err(Error::Database)?;

    if let Some(row) = rows
        .iter()
        .find(|row| row.locale_count > MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY as i64)
    {
        return Err(Error::Validation(format!(
            "Product {} has {} locale rows; Search supports at most {} locale documents per entity",
            row.product_id, row.locale_count, MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY
        )));
    }
    Ok(())
}

/// A Channel-owner decision tied to the exact transaction and named scope.
/// The caller must use a repeatable-read snapshot; the proof cannot be reused
/// with a different transaction, tenant, Channel, slug or locale.
pub struct ProductChannelSearchAdmission<'tx> {
    transaction: &'tx DatabaseTransaction,
    tenant_id: Uuid,
    channel_id: Uuid,
    channel_slug: String,
    locale: String,
}

pub use rustok_product_ports::ProductChannelSearchCopy;

impl CatalogService {
    /// Seek published Products in one exact locale. For ranked reads the host
    /// supplies an already authorized Channel slug; filter by the Product-owned
    /// visibility condition before paging. Maintenance may pass None to scan all
    /// candidates, including those not visible on the channel being reconciled.
    /// Neither mode grants publication or audience access on its own.
    pub async fn page_named_search_candidates_in(
        &self,
        transaction: &DatabaseTransaction,
        tenant_id: Uuid,
        locale: &str,
        channel_slug: Option<&str>,
        after: Option<Uuid>,
        page_size: usize,
    ) -> Result<Vec<Uuid>> {
        use crate::entities::product::{Column, Entity, ProductStatus};
        use crate::index_channel_visibility::canonical_channel_slug;
        use crate::services::catalog::helpers::product_channel_visibility_condition;

        if transaction.get_database_backend() != DbBackend::Postgres
            || !(1..=MAX_PRODUCT_AXIS_READ_PRODUCTS).contains(&page_size)
            || tenant_id.is_nil()
            || after.is_some_and(|id| id.is_nil())
            || rustok_api::normalize_locale_tag(locale).as_deref() != Some(locale)
            || channel_slug.is_some_and(|slug| canonical_channel_slug(slug).as_deref() != Ok(slug))
        {
            return Err(Error::Validation(
                "Invalid named Product Search cursor scope".into(),
            ));
        }
        let mut query = Entity::find()
            .select_only()
            .column(Column::Id)
            .filter(Column::TenantId.eq(tenant_id))
            .filter(Column::Status.eq(ProductStatus::Active))
            .filter(Column::PublishedAt.is_not_null())
            .filter(Expr::cust_with_values(
                "EXISTS (SELECT 1 FROM product_translations t
                   WHERE t.tenant_id = products.tenant_id AND t.product_id = products.id
                     AND t.locale = $1)",
                [locale.to_owned()],
            ));
        if channel_slug.is_some() {
            query = query.filter(product_channel_visibility_condition(
                DbBackend::Postgres,
                channel_slug,
            ));
        }
        if let Some(after) = after {
            query = query.filter(Column::Id.gt(after));
        }
        query
            .order_by_asc(Column::Id)
            .limit(page_size as u64)
            .into_tuple::<Uuid>()
            .all(transaction)
            .await
            .map_err(Error::Database)
    }

    /// Build one internal named-channel Search copy using the provided
    /// repeatable-read PostgreSQL snapshot. The host must have already admitted
    /// the request's tenant policy, channel, locale and Product audience. The
    /// Channel owner checks the active identity for the exact trusted ID and slug;
    /// Product then independently checks publication, visibility and translation.
    /// A denied or absent copy is `None`, never an unscoped fallback.
    pub async fn project_channel_search_copy_in(
        &self,
        transaction: &DatabaseTransaction,
        channel_owner: &dyn ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>,
        context: PortContext,
        product_id: Uuid,
        channel_id: Uuid,
    ) -> Result<Option<ProductChannelSearchCopy>> {
        if product_id.is_nil() {
            return Err(invalid_named_copy_scope());
        }
        let Some(admission) =
            Self::admit_channel_search_in(transaction, channel_owner, context, channel_id).await?
        else {
            return Ok(None);
        };
        self.project_admitted_channel_search_copy(&admission, product_id)
            .await
    }

    /// Check the exact named Channel once for this owner witness batch.
    /// This does not prove Product visibility or publication.
    pub async fn admit_channel_search_in<'tx>(
        transaction: &'tx DatabaseTransaction,
        channel_owner: &dyn ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<Option<ProductChannelSearchAdmission<'tx>>> {
        let tenant_id =
            Uuid::parse_str(&context.tenant_id).map_err(|_| invalid_named_copy_scope())?;
        let locale = context.locale.clone();
        let channel_slug = context
            .channel
            .clone()
            .ok_or_else(invalid_named_copy_scope)?;
        let canonical_slug = crate::index_channel_visibility::canonical_channel_slug(&channel_slug)
            .map_err(|_| invalid_named_copy_scope())?;
        if tenant_id.is_nil()
            || channel_id.is_nil()
            || locale.len() > rustok_api::locale::MAX_LOCALE_TAG_LEN
            || rustok_api::normalize_locale_tag(&locale).as_deref() != Some(locale.as_str())
            || canonical_slug != channel_slug
            || transaction.get_database_backend() != DbBackend::Postgres
        {
            return Err(invalid_named_copy_scope());
        }
        if !channel_owner
            .is_active_identity_in(
                transaction,
                context,
                ChannelSelection::IdAndSlug {
                    id: channel_id,
                    slug: channel_slug.clone(),
                },
            )
            .await
            .map_err(|error| {
                Error::External(format!(
                    "Product Search Channel admission failed: {}",
                    error.code
                ))
            })?
        {
            return Ok(None);
        }
        Ok(Some(ProductChannelSearchAdmission {
            transaction,
            tenant_id,
            channel_id,
            channel_slug,
            locale,
        }))
    }

    /// Reuse a Channel decision inside its transaction. Product, exact locale,
    /// price and stock facts are still read live for every requested Product.
    pub async fn project_admitted_channel_search_copy(
        &self,
        admission: &ProductChannelSearchAdmission<'_>,
        product_id: Uuid,
    ) -> Result<Option<ProductChannelSearchCopy>> {
        Ok(self
            .project_admitted_channel_search_copies(admission, &[product_id])
            .await?
            .remove(&product_id))
    }

    /// Bulk counterpart used by ranked Search. Missing Products remain
    /// absent; any inconsistent or unavailable owner fact fails the batch.
    pub async fn project_admitted_channel_search_copies(
        &self,
        admission: &ProductChannelSearchAdmission<'_>,
        product_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, ProductChannelSearchCopy>> {
        let profile =
            tracing::enabled!(target: SEARCH_PROJECTION_PROFILE_TARGET, tracing::Level::DEBUG);
        let mut timer = SearchProjectionTimer::new(profile);
        let entries = self
            .project_search_document_facts_batch_in(
                admission.transaction,
                admission.tenant_id,
                product_ids,
                &admission.locale,
                rustok_api::PLATFORM_FALLBACK_LOCALE,
                Some(&admission.channel_slug),
            )
            .await
            .map_err(|error| {
                Error::External(format!("Product owner Search projection failed: {error}"))
            })?;
        let product_facts_us = timer.lap_us();
        let copies = entries
            .into_iter()
            .map(|(product_id, facts)| {
                let document = build_search_projection_document(
                    admission.tenant_id,
                    product_id,
                    &admission.locale,
                    Some((admission.channel_id, &admission.channel_slug)),
                    &facts,
                )?;
                Ok((
                    product_id,
                    ProductChannelSearchCopy::new(
                        admission.channel_id,
                        admission.channel_slug.clone(),
                        document,
                        facts.variant_commerce,
                    ),
                ))
            })
            .collect::<Result<_>>()?;
        if profile {
            tracing::debug!(target: SEARCH_PROJECTION_PROFILE_TARGET,
                product_facts_us, product_document_json_us = timer.lap_us(),
                "Named Product copy construction");
        }
        Ok(copies)
    }
}

/// Native specialization of the portable Product named-search contract.
pub type NativeProductNamedSearchReadPort = dyn rustok_product_ports::ProductNamedSearchReadPort<
        Transaction = DatabaseTransaction,
        ChannelOwner = dyn ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>,
        StorageError = Error,
    >;

struct BoundProductNamedSearchAdmission<'tx> {
    catalog: &'tx CatalogService,
    admission: ProductChannelSearchAdmission<'tx>,
}

#[async_trait]
impl rustok_product_ports::ProductNamedSearchAdmissionPort
    for BoundProductNamedSearchAdmission<'_>
{
    type StorageError = Error;

    async fn resolve_axis_admission(
        &self,
        scope: &rustok_search_ports::ProductAxisReadScope,
        selection: &rustok_product_ports::ProductVariantAxisSelection,
        facet_axes: &[Uuid],
    ) -> Result<rustok_search_ports::ProductAxisReadAdmission> {
        if scope.tenant_id != self.admission.tenant_id || scope.locale != self.admission.locale {
            return Err(invalid_named_copy_scope());
        }
        self.catalog
            .resolve_scoped_search_axis_admission_in(
                self.admission.transaction,
                scope,
                selection,
                facet_axes,
                Some(&self.admission.channel_slug),
            )
            .await
            .map_err(|err| {
                Error::External(format!("Named Product Search axis admission failed: {err}"))
            })
    }

    async fn project_copies(
        &self,
        product_ids: &[Uuid],
    ) -> Result<BTreeMap<Uuid, ProductChannelSearchCopy>> {
        self.catalog
            .project_admitted_channel_search_copies(&self.admission, product_ids)
            .await
    }
}

#[async_trait]
impl rustok_product_ports::ProductNamedSearchReadPort for CatalogService {
    type Transaction = DatabaseTransaction;
    type ChannelOwner = dyn ChannelActiveIdentityTransactionReadPort<sea_orm::DatabaseTransaction>;
    type StorageError = Error;

    async fn page_named_search_candidates_in(
        &self,
        transaction: &Self::Transaction,
        tenant_id: Uuid,
        locale: &str,
        channel_slug: Option<&str>,
        after: Option<Uuid>,
        page_size: usize,
    ) -> Result<Vec<Uuid>> {
        CatalogService::page_named_search_candidates_in(
            self,
            transaction,
            tenant_id,
            locale,
            channel_slug,
            after,
            page_size,
        )
        .await
    }

    async fn project_channel_search_copy_in(
        &self,
        transaction: &Self::Transaction,
        channel_owner: &Self::ChannelOwner,
        context: PortContext,
        product_id: Uuid,
        channel_id: Uuid,
    ) -> Result<Option<ProductChannelSearchCopy>> {
        CatalogService::project_channel_search_copy_in(
            self,
            transaction,
            channel_owner,
            context,
            product_id,
            channel_id,
        )
        .await
    }

    async fn admit_channel_search_in<'tx>(
        &'tx self,
        transaction: &'tx Self::Transaction,
        channel_owner: &Self::ChannelOwner,
        context: PortContext,
        channel_id: Uuid,
    ) -> Result<
        Option<
            Box<
                dyn rustok_product_ports::ProductNamedSearchAdmissionPort<StorageError = Error>
                    + 'tx,
            >,
        >,
    > {
        let admission = CatalogService::admit_channel_search_in(
            transaction,
            channel_owner,
            context,
            channel_id,
        )
        .await?;
        Ok(admission.map(|admission| {
            Box::new(BoundProductNamedSearchAdmission {
                catalog: self,
                admission,
            })
                as Box<
                    dyn rustok_product_ports::ProductNamedSearchAdmissionPort<StorageError = Error>
                        + 'tx,
                >
        }))
    }
}

fn invalid_named_copy_scope() -> Error {
    Error::Validation("Invalid Product Search copy scope".into())
}

fn build_search_projection_document(
    tenant_id: Uuid,
    product_id: Uuid,
    locale: &str,
    channel: Option<(Uuid, &str)>,
    facts: &ProductSearchDocumentFacts,
) -> Result<SearchProjectionDocument> {
    if facts.axes.tenant_id != tenant_id
        || facts.axes.product_id != product_id
        || facts.axes.locale != locale
        || facts.axes.channel_slug.as_deref() != channel.map(|(_, slug)| slug)
    {
        return Err(Error::External(
            "Product Search facts do not match the document scope".into(),
        ));
    }
    // Named copies are not published by the neutral Search driver. Their keys
    // must stay distinct even if the channel's slug is renamed.
    let document_key = match channel {
        None => format!("commerce:product:{product_id}:{locale}"),
        Some((id, _)) => {
            rustok_search_ports::product_channel_document_key(tenant_id, product_id, id, locale)
        }
    };
    let attribute_values = JsonValue::Array(build_attribute_values(facts)?);
    let in_stock = facts
        .variant_commerce
        .iter()
        .any(|variant| variant.has_channel_stock);
    let available_to_order = facts
        .variant_commerce
        .iter()
        .any(|variant| variant.available_to_order);

    let mut currency_ranges = BTreeMap::<String, (Decimal, Decimal)>::new();
    for variant in &facts.variant_commerce {
        for price in &variant.channel_base_prices {
            let amount = price.amount.normalize();
            currency_ranges
                .entry(price.currency_code.clone())
                .and_modify(|range| {
                    if amount < range.0 {
                        range.0 = amount;
                    }
                    if amount > range.1 {
                        range.1 = amount;
                    }
                })
                .or_insert((amount, amount));
        }
    }
    let has_price = !currency_ranges.is_empty();
    let price_ranges = currency_ranges
        .iter()
        .map(|(currency_code, (minimum, maximum))| {
            json!({
                "currency_code": currency_code,
                "min_amount": minimum.normalize().to_string(),
                "max_amount": maximum.normalize().to_string()
            })
        })
        .collect::<Vec<_>>();
    let (price_min, price_max) = if currency_ranges.len() == 1 {
        currency_ranges
            .values()
            .next()
            .map(|(minimum, maximum)| {
                (
                    Some(minimum.normalize().to_string()),
                    Some(maximum.normalize().to_string()),
                )
            })
            .unwrap_or((None, None))
    } else {
        (None, None)
    };

    let root_attributes = serde_json::to_value(&facts.root_attributes)
        .map_err(|error| Error::External(error.to_string()))?;
    let variant_axes = serde_json::to_value(&facts.axes.variants)
        .map_err(|error| Error::External(error.to_string()))?;
    let variant_commerce = serde_json::to_value(&facts.variant_commerce)
        .map_err(|error| Error::External(error.to_string()))?;
    let category_ids = json!(&facts.category_ids);
    let keywords_text = build_keywords_text(facts);
    let body = facts.description.clone().unwrap_or_default();

    let mut payload = json!({
        "locale": locale,
        "handle": &facts.handle,
        "description": &facts.description,
        "vendor": &facts.vendor,
        "meta_title": &facts.meta_title,
        "meta_description": &facts.meta_description,
        "direct_category_ids": &facts.direct_category_ids,
        "channel_visibility": { "allowed_channel_slugs": &facts.allowed_channel_slugs },
        "in_stock": in_stock,
        "available_to_order": available_to_order,
        "has_price": has_price,
        "variant_count": facts.axes.variants.len(),
        "price_min": &price_min,
        "price_max": &price_max,
        "published_at": &facts.published_at
    });
    let mut facets = json!({
        "in_stock": in_stock,
        "has_price": has_price,
        "category_id": facts.axes.primary_category_id,
    });
    // These subtrees are already JSON. Only the terms and category IDs are
    // represented twice on the wire; do not reserialize any existing nodes.
    facets["category_ids"] = category_ids.clone();
    facets["attribute_values"] = attribute_values.clone();
    payload["category_ids"] = category_ids;
    payload["root_attributes"] = root_attributes;
    payload["attribute_values"] = attribute_values;
    payload["variant_axes"] = variant_axes;
    payload["variant_commerce"] = variant_commerce;
    payload["price_ranges"] = JsonValue::Array(price_ranges);

    Ok(SearchProjectionDocument {
        document_key,
        tenant_id,
        document_id: product_id,
        source_module: COMMERCE_SEARCH_SOURCE_MODULE.to_string(),
        entity_type: "product".to_string(),
        locale: locale.to_string(),
        status: "active".to_string(),
        is_public: channel.is_none(),
        title: facts.title.clone(),
        subtitle: facts.vendor.clone(),
        slug: None,
        handle: Some(facts.handle.clone()),
        body,
        keywords_text,
        facets,
        payload,
        published_at: Some(facts.published_at),
        created_at: facts.created_at,
        updated_at: facts.updated_at,
    })
}

fn build_attribute_values(facts: &ProductSearchDocumentFacts) -> Result<Vec<JsonValue>> {
    let mut values = Vec::new();
    for attribute in &facts.root_attributes {
        for value in &attribute.values {
            let (value_key, value_label, sort_value, value_number) =
                root_attribute_value_terms(attribute.attribute_id, value)?;
            values.push(json!({
                "attribute_id": attribute.attribute_id,
                "attribute_code": &attribute.code,
                "attribute_label": &attribute.facet_label,
                "value_key": &value_key,
                "facet_bucket_key": &value_key,
                "value_label": value_label,
                "sort_value": sort_value,
                "value_number": value_number,
                "is_filterable": attribute.is_filterable,
                "is_searchable": attribute.is_searchable,
                "is_sortable": attribute.is_sortable,
                "is_detached": false,
                "channel_id": null,
                "variant_id": null
            }));
        }
    }
    for variant in &facts.axes.variants {
        for axis in &variant.axis_values {
            let attribute_code = axis
                .code
                .as_deref()
                .map(str::trim)
                .filter(|code| !code.is_empty())
                .ok_or_else(|| {
                    Error::Validation(format!(
                        "Product variant {} has a Search axis without an attribute code",
                        variant.variant_id
                    ))
                })?;
            let value_key = product_attribute_option_term(axis.attribute_id, axis.option_id)
                .map_err(|error| Error::Validation(error.to_string()))?;
            let value_label = axis.label.clone();
            let sort_value = value_label.as_deref().unwrap_or_default().to_lowercase();
            values.push(json!({
                "attribute_id": axis.attribute_id,
                "attribute_code": attribute_code,
                "attribute_label": attribute_code,
                "value_key": &value_key,
                "facet_bucket_key": value_key,
                "value_label": value_label,
                "sort_value": sort_value,
                "value_number": null,
                "is_filterable": true,
                "is_searchable": true,
                "is_sortable": false,
                "is_detached": false,
                "channel_id": null,
                "variant_id": variant.variant_id
            }));
        }
    }
    Ok(values)
}

fn root_attribute_value_terms(
    attribute_id: Uuid,
    value: &ProductSearchAttributeValue,
) -> Result<(String, Option<String>, String, Option<String>)> {
    let terms = match value {
        ProductSearchAttributeValue::Text(value) => {
            let key = product_attribute_text_term(attribute_id, value)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(value.clone()), value.to_lowercase(), None)
        }
        ProductSearchAttributeValue::Integer(value) => {
            let display = value.to_string();
            let key = product_attribute_integer_term(attribute_id, *value)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(display.clone()), display.clone(), Some(display))
        }
        ProductSearchAttributeValue::Decimal(value) => {
            let display = value.normalize().to_string();
            let key = product_attribute_decimal_term(attribute_id, *value)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(display.clone()), display.clone(), Some(display))
        }
        ProductSearchAttributeValue::Boolean(value) => {
            let display = value.to_string();
            let key = product_attribute_boolean_term(attribute_id, *value)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(display.clone()), display, None)
        }
        ProductSearchAttributeValue::Date(value) => {
            let display = value.format("%Y-%m-%d").to_string();
            let key = product_attribute_date_term(attribute_id, *value)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(display.clone()), display, None)
        }
        ProductSearchAttributeValue::Datetime(value) => {
            let display = value.to_rfc3339_opts(SecondsFormat::Nanos, true);
            let number = value.timestamp_micros().to_string();
            let key = product_attribute_datetime_term(attribute_id, *value)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(display.clone()), display, Some(number))
        }
        ProductSearchAttributeValue::Option {
            option_id, label, ..
        } => {
            let key = product_attribute_option_term(attribute_id, *option_id)
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(label.clone()), label.to_lowercase(), None)
        }
    };
    Ok(terms)
}

fn build_keywords_text(facts: &ProductSearchDocumentFacts) -> String {
    let mut keywords = Vec::new();
    push_keyword(&mut keywords, Some(&facts.title));
    push_keyword(&mut keywords, facts.vendor.as_deref());
    push_keyword(&mut keywords, facts.meta_title.as_deref());
    push_keyword(&mut keywords, facts.meta_description.as_deref());
    for attribute in facts
        .root_attributes
        .iter()
        .filter(|attribute| attribute.is_searchable)
    {
        for value in &attribute.values {
            push_keyword(&mut keywords, Some(&display_attribute_value(value)));
        }
    }
    for variant in &facts.axes.variants {
        for axis in &variant.axis_values {
            push_keyword(&mut keywords, axis.label.as_deref());
        }
    }
    keywords.join(" ")
}

fn display_attribute_value(value: &ProductSearchAttributeValue) -> String {
    match value {
        ProductSearchAttributeValue::Text(value) => value.clone(),
        ProductSearchAttributeValue::Integer(value) => value.to_string(),
        ProductSearchAttributeValue::Decimal(value) => value.normalize().to_string(),
        ProductSearchAttributeValue::Boolean(value) => value.to_string(),
        ProductSearchAttributeValue::Date(value) => value.format("%Y-%m-%d").to_string(),
        ProductSearchAttributeValue::Datetime(value) => {
            value.to_rfc3339_opts(SecondsFormat::Nanos, true)
        }
        ProductSearchAttributeValue::Option { label, .. } => label.clone(),
    }
}

fn push_keyword(keywords: &mut Vec<String>, value: Option<&str>) {
    if let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) {
        keywords.push(value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ProductSearchAxisFacts, ProductSearchBasePriceFacts, ProductSearchRootAttributeFacts,
        ProductSearchVariantAxisFacts, ProductSearchVariantCommerceFacts,
    };
    use chrono::Utc;
    use rust_decimal::Decimal;

    #[tokio::test]
    async fn named_search_admission_cannot_be_reused_for_another_tenant_or_locale() {
        use rustok_product_ports::ProductNamedSearchAdmissionPort;
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let tx = db.begin().await.unwrap();
        let catalog = CatalogService::new(
            db.clone(),
            rustok_test_utils::mock_transactional_event_bus(),
        );
        // Model a previously admitted Channel witness; mismatched scope must be
        // rejected before touching any owner tables, even on an empty DB.
        let selected = BoundProductNamedSearchAdmission {
            catalog: &catalog,
            admission: ProductChannelSearchAdmission {
                transaction: &tx,
                tenant_id: Uuid::from_u128(1),
                channel_id: Uuid::from_u128(2),
                channel_slug: "alpha".into(),
                locale: "en".into(),
            },
        };
        for scope in [
            rustok_search_ports::ProductAxisReadScope {
                tenant_id: Uuid::from_u128(3),
                locale: "en".into(),
                products: vec![],
            },
            rustok_search_ports::ProductAxisReadScope {
                tenant_id: Uuid::from_u128(1),
                locale: "fr".into(),
                products: vec![],
            },
        ] {
            let result = selected
                .resolve_axis_admission(
                    &scope,
                    &rustok_product_ports::ProductVariantAxisSelection::default(),
                    &[],
                )
                .await;
            assert!(matches!(result, Err(Error::Validation(_))));
        }
        drop(selected);
        tx.rollback().await.unwrap();
    }

    #[tokio::test]
    async fn unavailable_catalog_is_not_an_empty_projection() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let source = ProductSearchProjectionSource {
            db: db.clone(),
            catalog: None,
        };
        let tenant_id = Uuid::from_u128(1);
        let product_id = Uuid::from_u128(2);

        assert!(!source.is_available());
        assert!(matches!(
            source.list_public_documents(tenant_id, None, 1).await,
            Err(Error::External(_))
        ));
        assert!(matches!(
            source
                .load_public_entity(tenant_id, "product", product_id)
                .await,
            Err(Error::External(_))
        ));

        let tx = db.begin().await.unwrap();
        assert!(matches!(
            source
                .list_public_documents_in_transaction(&tx, tenant_id, None, 1)
                .await,
            Err(Error::External(_))
        ));
        assert!(matches!(
            source
                .load_public_entity_in_transaction(&tx, tenant_id, "product", product_id)
                .await,
            Err(Error::External(_))
        ));
        tx.rollback().await.unwrap();
    }

    #[test]
    fn document_uses_product_owned_categories_attributes_and_variant_commerce() {
        let tenant_id = Uuid::from_u128(1);
        let product_id = Uuid::from_u128(2);
        let category_id = Uuid::from_u128(3);
        let ancestor_id = Uuid::from_u128(4);
        let attribute_id = Uuid::from_u128(5);
        let variant_id = Uuid::from_u128(6);
        let now = Utc::now();
        let facts = ProductSearchDocumentFacts {
            handle: "cotton-shirt".to_string(),
            title: "Cotton shirt".to_string(),
            description: Some("Soft cotton".to_string()),
            vendor: Some("Acme".to_string()),
            meta_title: Some("Cotton shirt".to_string()),
            meta_description: Some("A soft cotton shirt".to_string()),
            created_at: now,
            updated_at: now,
            published_at: now,
            category_ids: vec![category_id, ancestor_id],
            direct_category_ids: vec![category_id],
            allowed_channel_slugs: vec!["web".to_string()],
            root_attributes: vec![ProductSearchRootAttributeFacts {
                attribute_id,
                code: "material".to_string(),
                facet_label: "Material".to_string(),
                is_filterable: true,
                is_searchable: true,
                is_sortable: false,
                values: vec![ProductSearchAttributeValue::Text("Cotton".to_string())],
            }],
            axes: ProductSearchAxisFacts {
                tenant_id,
                product_id,
                primary_category_id: Some(category_id),
                locale: "en-US".to_string(),
                channel_slug: None,
                variants: vec![ProductSearchVariantAxisFacts {
                    variant_id,
                    source_version: 7,
                    axis_values: Vec::new(),
                    allows_backorder: true,
                }],
            },
            variant_commerce: vec![ProductSearchVariantCommerceFacts {
                variant_id,
                channel_base_prices: vec![ProductSearchBasePriceFacts {
                    currency_code: "USD".to_string(),
                    amount: Decimal::new(1999, 2),
                    compare_at_amount: None,
                }],
                channel_stock_proven: true,
                has_channel_stock: true,
                allows_backorder: true,
                available_to_order: true,
            }],
        };
        let mut named_facts = facts.clone();
        named_facts.axes.channel_slug = Some("web".into());
        assert!(
            build_search_projection_document(tenant_id, product_id, "en-US", None, &named_facts,)
                .is_err()
        );
        let channel_id = Uuid::from_u128(7);
        let named = build_search_projection_document(
            tenant_id,
            product_id,
            "en-US",
            Some((channel_id, "web")),
            &named_facts,
        )
        .unwrap();
        named_facts.axes.channel_slug = Some("store".into());
        assert!(
            build_search_projection_document(
                tenant_id,
                product_id,
                "en-US",
                Some((channel_id, "web")),
                &named_facts,
            )
            .is_err()
        );
        let after_rename = build_search_projection_document(
            tenant_id,
            product_id,
            "en-US",
            Some((channel_id, "store")),
            &named_facts,
        )
        .unwrap();
        assert_eq!(named.document_key, after_rename.document_key);
        assert!(!named.is_public);
        let document =
            build_search_projection_document(tenant_id, product_id, "en-US", None, &facts).unwrap();
        assert_ne!(document.document_key, named.document_key);
        let expected_term = product_attribute_text_term(attribute_id, "Cotton").unwrap();
        assert_eq!(document.source_module, "commerce");
        assert_eq!(
            document.document_key,
            format!("commerce:product:{product_id}:en-US")
        );
        assert_eq!(
            document.payload["category_ids"],
            json!([category_id.to_string(), ancestor_id.to_string()])
        );
        assert_eq!(
            document.payload["attribute_values"][0]["facet_bucket_key"],
            expected_term
        );
        assert_eq!(
            document.payload["channel_visibility"]["allowed_channel_slugs"],
            json!(["web"])
        );
        assert_eq!(document.facets["in_stock"], true);
        assert_eq!(document.facets["category_id"], json!(category_id));
        assert_eq!(
            document.facets["category_ids"],
            document.payload["category_ids"]
        );
        assert_eq!(
            document.facets["attribute_values"],
            document.payload["attribute_values"]
        );
        assert_eq!(document.payload["price_ranges"][0]["currency_code"], "USD");
        assert_eq!(document.payload["price_ranges"][0]["min_amount"], "19.99");
        for copy in [&document, &named] {
            assert_eq!(
                copy.payload["root_attributes"],
                json!(&facts.root_attributes)
            );
            assert_eq!(copy.payload["variant_axes"], json!(&facts.axes.variants));
            assert_eq!(
                copy.payload["variant_commerce"],
                json!(&facts.variant_commerce)
            );
            assert_eq!(copy.payload["direct_category_ids"], json!([category_id]));
            assert_eq!(copy.payload["published_at"], json!(facts.published_at));
        }
        assert!(document.payload.get("sku").is_none());
        assert!(document.payload.get("barcode").is_none());
    }
}

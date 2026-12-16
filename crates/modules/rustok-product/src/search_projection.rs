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
    DatabaseConnection, DatabaseTransaction, DbBackend, FromQueryResult, Statement,
    TransactionTrait, Value as DbValue,
};
use serde_json::{json, Value as JsonValue};
use uuid::Uuid;

use rustok_core::{Error, ModuleRuntimeExtensions, Result};
use rustok_search_ports::embedded::{
    SearchConsistencyKey, SearchConsistencyReadPort, SearchProjectionDocument,
    SearchProjectionPage, SearchProjectionSource, SearchProjectionSourceFactory,
    MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY,
};

use crate::{
    product_attribute_boolean_term, product_attribute_date_term, product_attribute_datetime_term,
    product_attribute_decimal_term, product_attribute_integer_term, product_attribute_option_term,
    product_attribute_text_term, CatalogService, ProductCatalogReadRuntime,
    ProductSearchAttributeValue, ProductSearchDocumentFacts,
};
use crate::search_consistency::SearchConsistencyReader;

const COMMERCE_SEARCH_SOURCE_MODULE: &str = "commerce";
const PRODUCT_SEARCH_PROJECTION_PAGE_SIZE: usize = 16;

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
struct ProductLocaleRow {
    locale: String,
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

        // Advance over bounded owner translation candidates, including non-public rows, so
        // skipped rows cannot stall a tenant rebuild.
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
            candidates.last().map(|candidate| {
                format!("{}:{}", candidate.document_id, candidate.locale)
            })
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
                    facts,
                )?);
            }
        }

        Ok(SearchProjectionPage { documents, next_cursor })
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
                "Product Search entity refresh requires non-nil tenant and product ids"
                    .to_string(),
            ));
        }
        let catalog = self.require_catalog()?;

        let rows = ProductLocaleRow::find_by_statement(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"SELECT t.locale
               FROM products p
               INNER JOIN product_translations t ON t.product_id = p.id
               WHERE p.tenant_id = $1 AND p.id = $2
               ORDER BY t.locale COLLATE "C"
               LIMIT $3"#,
            vec![
                tenant_id.into(),
                entity_id.into(),
                ((MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY + 1) as i64).into(),
            ],
        ))
        .all(transaction)
        .await
        .map_err(Error::Database)?;

        if rows.len() > MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY {
            return Err(Error::Validation(format!(
                "Product {entity_id} exceeds the Search projection limit of \
                 {MAX_SEARCH_PROJECTION_DOCUMENTS_PER_ENTITY} locale documents"
            )));
        }

        let mut documents = Vec::with_capacity(rows.len());
        for row in rows {
            let normalized = rustok_api::normalize_locale_tag(&row.locale).ok_or_else(|| {
                Error::Validation(format!(
                    "Product {entity_id} has an invalid Search locale '{}'",
                    row.locale
                ))
            })?;
            if normalized != row.locale {
                return Err(Error::Validation(format!(
                    "Product {entity_id} has a non-canonical Search locale '{}'",
                    row.locale
                )));
            }

            let facts = catalog
                .project_search_document_facts_in(
                    transaction,
                    tenant_id,
                    entity_id,
                    &row.locale,
                    rustok_api::PLATFORM_FALLBACK_LOCALE,
                    None,
                )
                .await
                .map_err(|error| {
                    Error::External(format!("Product owner Search projection failed: {error}"))
                })?;

            if let Some(facts) = facts {
                documents.push(build_search_projection_document(
                    tenant_id, entity_id, &row.locale, facts,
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
         INNER JOIN product_translations t ON t.product_id = p.id
         WHERE p.tenant_id = $1 AND p.id IN ({placeholders})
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

fn build_search_projection_document(
    tenant_id: Uuid,
    product_id: Uuid,
    locale: &str,
    facts: ProductSearchDocumentFacts,
) -> Result<SearchProjectionDocument> {
    let attribute_values = build_attribute_values(&facts)?;
    let in_stock = facts.variant_commerce.iter().any(|variant| variant.has_channel_stock);
    let available_to_order = facts.variant_commerce.iter().any(|variant| variant.available_to_order);

    let mut currency_ranges = BTreeMap::<String, (Decimal, Decimal)>::new();
    for variant in &facts.variant_commerce {
        for price in &variant.channel_base_prices {
            let amount = price.amount.normalize();
            currency_ranges
                .entry(price.currency_code.clone())
                .and_modify(|range| {
                    if amount < range.0 { range.0 = amount; }
                    if amount > range.1 { range.1 = amount; }
                })
                .or_insert((amount, amount));
        }
    }
    let has_price = !currency_ranges.is_empty();
    let price_ranges = currency_ranges
        .iter()
        .map(|(currency_code, (minimum, maximum))| json!({
            "currency_code": currency_code,
            "min_amount": minimum.normalize().to_string(),
            "max_amount": maximum.normalize().to_string()
        }))
        .collect::<Vec<_>>();
    let (price_min, price_max) = if currency_ranges.len() == 1 {
        currency_ranges.values().next().map(|(minimum, maximum)| {
            (Some(minimum.normalize().to_string()), Some(maximum.normalize().to_string()))
        }).unwrap_or((None, None))
    } else {
        (None, None)
    };

    let root_attributes = serde_json::to_value(&facts.root_attributes)
        .map_err(|error| Error::External(error.to_string()))?;
    let variant_axes = serde_json::to_value(&facts.axes.variants)
        .map_err(|error| Error::External(error.to_string()))?;
    let variant_commerce = serde_json::to_value(&facts.variant_commerce)
        .map_err(|error| Error::External(error.to_string()))?;
    let category_ids = facts.category_ids.iter().map(Uuid::to_string).collect::<Vec<_>>();
    let direct_category_ids = facts.direct_category_ids.iter().map(Uuid::to_string).collect::<Vec<_>>();
    let keywords_text = build_keywords_text(&facts);
    let body = facts.description.clone().unwrap_or_default();

    let payload = json!({
        "locale": locale,
        "handle": &facts.handle,
        "description": &facts.description,
        "vendor": &facts.vendor,
        "meta_title": &facts.meta_title,
        "meta_description": &facts.meta_description,
        "category_ids": &category_ids,
        "direct_category_ids": &direct_category_ids,
        "root_attributes": &root_attributes,
        "attribute_values": &attribute_values,
        "variant_axes": &variant_axes,
        "variant_commerce": &variant_commerce,
        "channel_visibility": { "allowed_channel_slugs": &facts.allowed_channel_slugs },
        "in_stock": in_stock,
        "available_to_order": available_to_order,
        "has_price": has_price,
        "variant_count": facts.axes.variants.len(),
        "price_ranges": &price_ranges,
        "price_min": &price_min,
        "price_max": &price_max,
        "published_at": &facts.published_at
    });
    let facets = json!({
        "in_stock": in_stock,
        "has_price": has_price,
        "category_id": facts.axes.primary_category_id,
        "category_ids": &category_ids,
        "attribute_values": &attribute_values,
    });

    Ok(SearchProjectionDocument {
        document_key: format!("commerce:product:{product_id}:{locale}"),
        tenant_id,
        document_id: product_id,
        source_module: COMMERCE_SEARCH_SOURCE_MODULE.to_string(),
        entity_type: "product".to_string(),
        locale: locale.to_string(),
        status: "active".to_string(),
        is_public: true,
        title: facts.title,
        subtitle: facts.vendor,
        slug: None,
        handle: Some(facts.handle),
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
            let attribute_code = axis.code.as_deref().map(str::trim)
                .filter(|code| !code.is_empty())
                .ok_or_else(|| Error::Validation(format!(
                    "Product variant {} has a Search axis without an attribute code",
                    variant.variant_id
                )))?;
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
            let key = product_attribute_datetime_term(attribute_id, value.clone())
                .map_err(|error| Error::Validation(error.to_string()))?;
            (key, Some(display.clone()), display, Some(number))
        }
        ProductSearchAttributeValue::Option { option_id, label, .. } => {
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
    for attribute in facts.root_attributes.iter().filter(|attribute| attribute.is_searchable) {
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
        ProductSearchAttributeValue::Datetime(value) => value.to_rfc3339_opts(SecondsFormat::Nanos, true),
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
    use chrono::Utc;
    use rust_decimal::Decimal;
    use crate::{
        ProductSearchAxisFacts, ProductSearchBasePriceFacts, ProductSearchRootAttributeFacts,
        ProductSearchVariantAxisFacts, ProductSearchVariantCommerceFacts,
    };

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
            source.load_public_entity(tenant_id, "product", product_id).await,
            Err(Error::External(_))
        ));

        let tx = db.begin().await.unwrap();
        assert!(matches!(
            source.list_public_documents_in_transaction(&tx, tenant_id, None, 1).await,
            Err(Error::External(_))
        ));
        assert!(matches!(
            source.load_public_entity_in_transaction(&tx, tenant_id, "product", product_id).await,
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
            created_at: now.clone(),
            updated_at: now.clone(),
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
        let document =
            build_search_projection_document(tenant_id, product_id, "en-US", facts).unwrap();
        let expected_term = product_attribute_text_term(attribute_id, "Cotton").unwrap();
        assert_eq!(document.source_module, "commerce");
        assert_eq!(document.document_key, format!("commerce:product:{product_id}:en-US"));
        assert_eq!(
            document.payload["category_ids"],
            json!([category_id.to_string(), ancestor_id.to_string()])
        );
        assert_eq!(document.payload["attribute_values"][0]["facet_bucket_key"], expected_term);
        assert_eq!(
            document.payload["channel_visibility"]["allowed_channel_slugs"],
            json!(["web"])
        );
        assert_eq!(document.facets["in_stock"], true);
        assert_eq!(document.facets["category_id"], json!(category_id));
        assert_eq!(document.facets["category_ids"], document.payload["category_ids"]);
        assert_eq!(document.facets["attribute_values"], document.payload["attribute_values"]);
        assert_eq!(document.payload["price_ranges"][0]["currency_code"], "USD");
        assert_eq!(document.payload["price_ranges"][0]["min_amount"], "19.99");
        assert!(document.payload.get("sku").is_none());
        assert!(document.payload.get("barcode").is_none());
    }
}

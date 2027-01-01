use super::*;
use crate::ports::pricing::AsPricingConnection;

// Keep visibility and sorting in SQL without decoding full product metadata for every card.
#[derive(sea_orm::DerivePartialModel)]
#[sea_orm(entity = "entities::product::Entity")]
struct StorefrontCardRow {
    id: Uuid,
    status: entities::product::ProductStatus,
    #[sea_orm(from_expr = "sea_orm::sea_query::Expr::cust(PRIMARY_IMAGE_ID)")]
    primary_image_id: Option<Uuid>,
    seller_id: Option<String>,
    vendor: Option<String>,
    product_type: Option<String>,
    created_at: sea_orm::prelude::DateTimeWithTimeZone,
    published_at: Option<sea_orm::prelude::DateTimeWithTimeZone>,
}

const MAX_PUBLISHED_PRODUCT_SCAN_LIMIT: u64 = 500;
const MAX_EMBEDDED_PRICE_PRODUCTS: usize = 256;
const MAX_EMBEDDED_PRICE_VARIANTS: u64 = 2048;

// SeaQuery accepts u64, but SQLite and PostgreSQL bind OFFSET as a signed
// 64-bit integer. Reject unrepresentable offsets before any storage call.
pub(crate) fn catalog_page_offset(page: u64, per_page: u64) -> CommerceResult<u64> {
    page.checked_sub(1)
        .and_then(|page| page.checked_mul(per_page))
        .filter(|offset| i64::try_from(*offset).is_ok())
        .ok_or_else(|| CommerceError::Validation("page and per_page are too large".to_owned()))
}

fn validate_published_product_scan_limit(limit: u64) -> CommerceResult<u64> {
    if !(1..=MAX_PUBLISHED_PRODUCT_SCAN_LIMIT).contains(&limit) {
        return Err(CommerceError::Validation(
            "published product scan limit must be between 1 and 500".to_owned(),
        ));
    }
    Ok(limit)
}

fn validate_storefront_price_snapshot(
    variant_to_product: &HashMap<Uuid, Uuid>,
    currency_code: Option<&str>,
    prices: &HashMap<Uuid, StorefrontProductListPrice>,
) -> CommerceResult<()> {
    let products: HashSet<_> = variant_to_product.values().copied().collect();
    if prices.iter().any(|(product_id, price)| {
        !products.contains(product_id)
            || currency_code
                .is_some_and(|currency| !price.currency_code.eq_ignore_ascii_case(currency.trim()))
    }) {
        return Err(rustok_core::error::Error::Internal(
            "Pricing returned a catalog card price outside the requested scope".into(),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod price_snapshot_tests {
    use super::*;

    #[test]
    fn card_price_snapshot_refuses_foreign_products_and_wrong_currency() {
        let product = Uuid::from_u128(1);
        let foreign = Uuid::from_u128(2);
        let mapping = HashMap::from([(Uuid::from_u128(3), product)]);
        let price = StorefrontProductListPrice {
            currency_code: "USD".into(),
            amount: rust_decimal::Decimal::ONE,
            compare_at_amount: None,
            on_sale: false,
        };
        assert!(validate_storefront_price_snapshot(&mapping, Some("USD"), &HashMap::new()).is_ok());
        let prices = HashMap::from([(product, price.clone())]);
        assert!(validate_storefront_price_snapshot(&mapping, Some("usd"), &prices).is_ok());
        assert!(validate_storefront_price_snapshot(&mapping, Some("EUR"), &prices).is_err());
        assert!(validate_storefront_price_snapshot(&mapping, None, &prices).is_ok());
        assert!(
            validate_storefront_price_snapshot(&mapping, None, &HashMap::from([(foreign, price)]))
                .is_err()
        );
    }
}

impl CatalogService {
    /// Batch scope check for SEO public-route projections. SEO's compact
    /// projection intentionally omits Product metadata, so public consumers
    /// must check the authoritative Product rows before returning them.
    pub(crate) async fn visible_published_product_ids(
        &self,
        tenant_id: Uuid,
        product_ids: &[Uuid],
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<HashSet<Uuid>> {
        self.visible_published_product_ids_on(&self.db, tenant_id, product_ids, public_channel_slug)
            .await
    }

    pub(crate) async fn visible_published_product_ids_on(
        &self,
        conn: &impl ConnectionTrait,
        tenant_id: Uuid,
        product_ids: &[Uuid],
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<HashSet<Uuid>> {
        if product_ids.is_empty() {
            return Ok(HashSet::new());
        }

        let products = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Id.is_in(product_ids.to_vec()))
            .filter(entities::product::Column::Status.eq(entities::product::ProductStatus::Active))
            .filter(entities::product::Column::PublishedAt.is_not_null())
            .all(conn)
            .await?;

        Ok(products
            .into_iter()
            .filter(|product| {
                is_metadata_visible_for_public_channel(&product.metadata, public_channel_slug)
            })
            .map(|product| product.id)
            .collect())
    }

    #[instrument(skip(self))]
    pub async fn list_published_products_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        page: u64,
        per_page: u64,
    ) -> CommerceResult<StorefrontProductList> {
        self.list_published_products_with_query(
            tenant_id,
            locale,
            fallback_locale,
            public_channel_slug,
            StorefrontProductListQuery::default().with_pagination(page, per_page),
        )
        .await
    }

    /// Keyset scan of published product ids for batch readers (SEO bulk): same base
    /// filters as the storefront list, ordered by `id`. Returns the cursor of the last
    /// id when more rows follow.
    pub(crate) async fn scan_published_product_ids(
        &self,
        tenant_id: Uuid,
        public_channel_slug: Option<&str>,
        after: Option<Uuid>,
        limit: u64,
    ) -> CommerceResult<(Vec<Uuid>, Option<Uuid>)> {
        let limit = validate_published_product_scan_limit(limit)?;
        let mut query = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Status.eq(entities::product::ProductStatus::Active))
            .filter(entities::product::Column::PublishedAt.is_not_null())
            .filter(product_channel_visibility_condition(
                self.db.get_database_backend(),
                public_channel_slug,
            ));
        if let Some(after) = after {
            query = query.filter(entities::product::Column::Id.gt(after));
        }
        let mut rows = query
            .order_by_asc(entities::product::Column::Id)
            .limit(limit + 1)
            .all(&self.db)
            .await?;
        let has_next_page = rows.len() as u64 > limit;
        rows.truncate(limit as usize);
        let next_after = if has_next_page {
            rows.last().map(|product| product.id)
        } else {
            None
        };
        Ok((
            rows.into_iter().map(|product| product.id).collect(),
            next_after,
        ))
    }

    #[instrument(skip(self))]
    pub async fn list_published_products_with_query(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: StorefrontProductListQuery,
    ) -> CommerceResult<StorefrontProductList> {
        self.list_published_products_in_brand_scope(
            tenant_id,
            locale,
            fallback_locale,
            public_channel_slug,
            list_query,
            None,
            None,
        )
        .await
    }

    pub(crate) async fn storefront_category_subtree_on(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        category_id: Uuid,
        context: Option<&rustok_api::PortContext>,
        sql_deadline: Option<std::time::Instant>,
    ) -> CommerceResult<Vec<Uuid>> {
        configure_catalog_read_sql(tx, sql_deadline).await?;
        if let Some(port) = &self.category_parents_port {
            let context = context.ok_or_else(|| {
                CommerceError::Validation(
                    "Product remote category filters require the catalog read context".into(),
                )
            })?;
            helpers::load_remote_category_filter_subtree(
                tx,
                port.as_ref(),
                context,
                tenant_id,
                category_id,
                sql_deadline,
            )
            .await
        } else {
            let taxonomy = self.taxonomy();
            load_category_filter_subtree(tx, taxonomy.as_ref(), tenant_id, category_id).await
        }
    }

    #[instrument(skip(self, context))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn list_published_products_in_brand_scope(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: StorefrontProductListQuery,
        brand_id: Option<Uuid>,
        context: Option<&rustok_api::PortContext>,
    ) -> CommerceResult<StorefrontProductList> {
        self.list_published_products_with_axis_selection(
            tenant_id,
            locale,
            fallback_locale,
            public_channel_slug,
            list_query,
            brand_id,
            &rustok_product_ports::ProductVariantAxisSelection::default(),
            context,
        )
        .await
    }

    /// Owner-local reference operation. Transport admission stays on the existing
    /// list contract until the scoped facet, selected-provider and client paths agree.
    /// Current Product storage has root publication/channel visibility, not a separate
    /// Variant visibility field. Stock and price predicates are NOT inferred from it.
    #[instrument(skip(self, context))]
    #[allow(clippy::too_many_arguments)]
    pub async fn list_published_products_with_axis_selection(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        list_query: StorefrontProductListQuery,
        brand_id: Option<Uuid>,
        axis_selection: &rustok_product_ports::ProductVariantAxisSelection,
        context: Option<&rustok_api::PortContext>,
    ) -> CommerceResult<StorefrontProductList> {
        let started = std::time::Instant::now();
        let budget_ms = context.and_then(|context| context.deadline_ms);
        let sql_deadline = catalog_sql_deadline(started, budget_ms);
        let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        let page = list_query.page;
        let per_page = list_query.per_page;
        if page == 0 || per_page == 0 || per_page > 48 {
            return Err(CommerceError::Validation(
                "page must be at least 1 and per_page must be between 1 and 48".to_owned(),
            ));
        }
        types::validate_storefront_product_search(list_query.search.as_deref())?;
        super::tags::validate_storefront_product_tag(list_query.tag_id)?;
        let offset = catalog_page_offset(page, per_page)?;
        helpers::validate_storefront_brand(brand_id)?;
        if !axis_selection.is_empty() {
            if list_query.price_filter.is_some() || list_query.probe_price_filter {
                return Err(CommerceError::Validation(
                    "Scoped variant axis selection does not yet support catalog price filtering"
                        .into(),
                ));
            }
            if self.category_parents_port.is_some() || self.taxonomy_port.is_none() {
                return Err(rustok_core::error::Error::External(
                    "Scoped variant axis selection requires transaction-bound Taxonomy schema admission".into(),
                ).into());
            }
        }
        if let Some(filter) = &list_query.price_filter {
            filter
                .validate_against(list_query.currency_code.as_deref())
                .map_err(|_| CommerceError::Validation("Invalid storefront price filter".into()))?;
        }

        let tx = helpers::begin_catalog_read_snapshot(&self.db).await?;

        let snapshot = async {
            let mut query = entities::product::Entity::find()
                .filter(entities::product::Column::TenantId.eq(tenant_id))
                .filter(
                    entities::product::Column::Status.eq(entities::product::ProductStatus::Active),
                )
                .filter(entities::product::Column::PublishedAt.is_not_null())
                .filter(product_channel_visibility_condition(
                    tx.get_database_backend(),
                    public_channel_slug,
                ));
            if let Some(brand_id) = brand_id {
                query = query.filter(helpers::storefront_brand_condition(tenant_id, brand_id));
            }
            if let Some(tag_id) = list_query.tag_id {
                query = query.filter(super::tags::storefront_product_tag_condition(
                    tenant_id, tag_id,
                ));
            }
            if let Some(category_id) = list_query.category_id {
                // A storefront category filter selects the category and its live
                // descendant subtree, mirroring the storefront navigation tree.
                let subtree = self
                    .storefront_category_subtree_on(
                        &tx,
                        tenant_id,
                        category_id,
                        context,
                        sql_deadline,
                    )
                    .await?;
                query = if subtree.is_empty() {
                    // Unknown or deleted category: the filter matches no products.
                    query.filter(
                        sea_orm::Condition::all().add(sea_orm::sea_query::Expr::cust("1 = 0")),
                    )
                } else {
                    query.filter(entities::product::Column::PrimaryCategoryId.is_in(subtree))
                };
            }
            if let Some(search) =
                types::effective_product_title_search(list_query.search.as_deref())
            {
                query = query.filter(product_title_search_condition(
                    tx.get_database_backend(),
                    tenant_id,
                    search,
                ));
            }
            // Facets leave out one attribute at a time. Probe the common
            // population before any attribute filters, so the UI never offers
            // an operation that only fits the current result page.
            let price_filter_available = if list_query.probe_price_filter {
                Some(
                    self.can_filter_storefront_prices(&tx, tenant_id, query.clone(), sql_deadline)
                        .await?,
                )
            } else {
                None
            };
            if !list_query.attribute_filters.is_empty() {
                configure_catalog_read_sql(&tx, sql_deadline).await?;
                for condition in attribute_filters::load_catalog_attribute_filter_conditions(
                    &tx,
                    tenant_id,
                    locale,
                    fallback_locale,
                    list_query.attribute_filters.as_slice(),
                )
                .await?
                {
                    query = query.filter(condition);
                }
            }
            if !axis_selection.is_empty() {
                configure_catalog_read_sql(&tx, sql_deadline).await?;
                if let Some(condition) = self
                    .load_catalog_axis_conditions(&tx, tenant_id, axis_selection)
                    .await?
                {
                    query = query.filter(condition);
                }
            }
            let price_snapshot = match &list_query.price_filter {
                Some(filter) => Some(
                    self.match_storefront_price_filter(
                        &tx,
                        tenant_id,
                        query.clone(),
                        public_channel_slug,
                        filter,
                        sql_deadline,
                    )
                    .await?,
                ),
                None => None,
            };
            let publication = if brand_id.is_none()
                && axis_selection.is_empty()
                && publication_days::eligible(&list_query)
            {
                configure_catalog_read_sql(&tx, sql_deadline).await?;
                publication_days::locate(
                    &tx,
                    tenant_id,
                    public_channel_slug,
                    list_query.sort_direction,
                    offset,
                    per_page,
                )
                .await?
            } else {
                None
            };
            let total = if let Some(prices) = &price_snapshot {
                query = query.filter(storefront_price_membership(prices));
                prices.len() as u64
            } else if let Some(window) = &publication {
                window.total()?
            } else {
                configure_catalog_read_sql(&tx, sql_deadline).await?;
                query.clone().count(&tx).await?
            };
            // Count and rows share a snapshot. Read from the nearer end, reversing
            // every sort key (including the unique ID) and only the returned page.
            let products = if offset >= total {
                Vec::new()
            } else {
                let remaining = total - offset;
                let per_page = per_page.min(remaining);
                let from_end = remaining - per_page;
                let mut continuation = None;
                let (offset, reverse) = if let Some(window) =
                    publication.and_then(publication_days::PublicationWindow::bucket)
                {
                    let seek = window.seek(
                        tx.get_database_backend(),
                        list_query.sort_direction,
                        offset,
                        per_page,
                    )?;
                    if seek.skip <= from_end {
                        if let Some((first, boundary)) = seek.continuation {
                            continuation = Some((first, query.clone().filter(boundary)));
                        }
                        query = query.filter(seek.boundary);
                        (seek.skip, seek.reverse)
                    } else {
                        (from_end, true)
                    }
                } else {
                    (offset.min(from_end), from_end < offset)
                };
                let ordered = |query: sea_orm::Select<entities::product::Entity>, reverse| {
                    let direction = match (list_query.sort_direction, reverse) {
                        (direction, false) => direction,
                        (StorefrontProductSortDirection::Asc, true) => {
                            StorefrontProductSortDirection::Desc
                        }
                        (StorefrontProductSortDirection::Desc, true) => {
                            StorefrontProductSortDirection::Asc
                        }
                    };
                    match (list_query.sort_by, direction) {
                        (
                            StorefrontProductSortBy::PublishedAt,
                            StorefrontProductSortDirection::Asc,
                        ) => query
                            .order_by_asc(entities::product::Column::PublishedAt)
                            .order_by_asc(entities::product::Column::CreatedAt)
                            .order_by_asc(entities::product::Column::Id),
                        (
                            StorefrontProductSortBy::PublishedAt,
                            StorefrontProductSortDirection::Desc,
                        ) => query
                            .order_by_desc(entities::product::Column::PublishedAt)
                            .order_by_desc(entities::product::Column::CreatedAt)
                            .order_by_desc(entities::product::Column::Id),
                        (
                            StorefrontProductSortBy::CreatedAt,
                            StorefrontProductSortDirection::Asc,
                        ) => query
                            .order_by_asc(entities::product::Column::CreatedAt)
                            .order_by_asc(entities::product::Column::PublishedAt)
                            .order_by_asc(entities::product::Column::Id),
                        (
                            StorefrontProductSortBy::CreatedAt,
                            StorefrontProductSortDirection::Desc,
                        ) => query
                            .order_by_desc(entities::product::Column::CreatedAt)
                            .order_by_desc(entities::product::Column::PublishedAt)
                            .order_by_desc(entities::product::Column::Id),
                    }
                };
                let first = continuation.as_ref().map_or(per_page, |(n, _)| *n);
                configure_catalog_read_sql(&tx, sql_deadline).await?;
                let mut products = ordered(query, reverse)
                    .offset(offset)
                    .limit(first)
                    .into_partial_model::<StorefrontCardRow>()
                    .all(&tx)
                    .await?;
                if reverse {
                    products.reverse();
                }
                if let Some((_, next)) = continuation {
                    configure_catalog_read_sql(&tx, sql_deadline).await?;
                    products.extend(
                        ordered(next, false)
                            .limit(per_page - first)
                            .into_partial_model::<StorefrontCardRow>()
                            .all(&tx)
                            .await?,
                    );
                }
                if products.len() as u64 != per_page {
                    return Err(sea_orm::DbErr::Custom(
                        "Catalog page does not match its snapshot total".into(),
                    )
                    .into());
                }
                products
            };
            let product_ids = products
                .iter()
                .map(|product| product.id)
                .collect::<Vec<_>>();

            let CardContent {
                translations: translations_by_product,
                tags: tag_attachments,
            } = load_card_content(&tx, tenant_id, &product_ids, sql_deadline).await?;
            // Image IDs are selected with the visible rows in this snapshot.
            // Imageless pages need no additional media query.
            let image_ids = products
                .iter()
                .filter_map(|p| p.primary_image_id)
                .collect::<Vec<_>>();
            let images = if image_ids.is_empty() {
                Vec::new()
            } else {
                configure_catalog_read_sql(&tx, sql_deadline).await?;
                entities::product_image::Entity::find()
                    .filter(entities::product_image::Column::Id.is_in(image_ids))
                    .all(&tx)
                    .await?
            };
            let media_summaries =
                Self::project_card_images(&tx, images, locale, fallback_locale, sql_deadline)
                    .await?;
            let price_from_by_product = if let Some(mut prices) = price_snapshot {
                // Card prices are the same observation used to select the page.
                product_ids
                    .iter()
                    .filter_map(|id| prices.remove(id).map(|price| (*id, price)))
                    .collect()
            } else {
                self.load_storefront_product_list_prices(
                    &tx,
                    tenant_id,
                    &product_ids,
                    list_query.currency_code.as_deref(),
                    public_channel_slug,
                    sql_deadline,
                    None,
                )
                .await?
            };
            Ok::<_, CommerceError>((
                products,
                translations_by_product,
                tag_attachments,
                media_summaries,
                price_from_by_product,
                total,
                price_filter_available,
            ))
        }
        .await;
        let (
            products,
            translations_by_product,
            tag_attachments,
            media_summaries,
            price_from_by_product,
            total,
            price_filter_available,
        ) = match snapshot {
            Ok(snapshot) => {
                tx.commit().await?;
                snapshot
            }
            Err(error) => {
                tx.rollback().await?;
                return Err(error);
            }
        };
        let tag_context = context.map(|origin| {
            let mut context = origin.clone();
            if let Some(budget_ms) = budget_ms {
                context = context.with_deadline(
                    std::time::Duration::from_millis(budget_ms).saturating_sub(started.elapsed()),
                );
            }
            context
        });

        // Tag names may come from a separate owner transport. Resolve the already-read
        // attachment identities after commit; never hold the Product connection across it.
        let product_tags = self
            .resolve_product_tag_attachments(
                tenant_id,
                tag_attachments,
                locale,
                Some(fallback_locale),
                tag_context.as_ref(),
            )
            .await?;

        let items = products
            .into_iter()
            .map(|product| {
                let translation = translations_by_product.get(&product.id).and_then(|items| {
                    let (exact, default) =
                        helpers::public_translation_rows(items, locale, fallback_locale, |row| {
                            &row.locale
                        });
                    exact.or(default)
                });
                StorefrontProductListItem {
                    id: product.id,
                    status: product.status.into(),
                    title: translation
                        .map(|value| value.title.clone())
                        .unwrap_or_else(|| "Untitled product".to_string()),
                    handle: translation
                        .map(|value| value.handle.clone())
                        .unwrap_or_default(),
                    seller_id: product.seller_id,
                    vendor: product.vendor,
                    product_type: product.product_type,
                    tags: product_tags.get(&product.id).cloned().unwrap_or_default(),
                    primary_image: media_summaries.get(&product.id).cloned(),
                    price_from: price_from_by_product.get(&product.id).cloned(),
                    created_at: product.created_at.into(),
                    published_at: product.published_at.map(Into::into),
                }
            })
            .collect::<Vec<_>>();

        let has_next = offset
            .checked_add(items.len() as u64)
            .is_some_and(|through| through < total);

        Ok(StorefrontProductList {
            applied_brand_id: brand_id,
            applied_tag_id: list_query.tag_id,
            applied_price_filter: list_query.price_filter,
            price_filter_available,
            items,
            total,
            page,
            per_page,
            has_next,
        })
    }

    #[instrument(skip_all)]
    pub(crate) async fn list_legacy_storefront_products_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        vendor: Option<&str>,
        product_type: Option<&str>,
        search: Option<&str>,
        page: u64,
        per_page: u64,
        context: &rustok_api::PortContext,
    ) -> CommerceResult<crate::LegacyStorefrontProductList> {
        let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        if page == 0 || per_page == 0 || per_page > 48 {
            return Err(CommerceError::Validation(
                "page must be at least 1 and per_page must be between 1 and 48".to_owned(),
            ));
        }
        types::validate_storefront_product_search(search)?;
        let offset = catalog_page_offset(page, per_page)?;

        let mut query = entities::product::Entity::find()
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .filter(entities::product::Column::Status.eq(entities::product::ProductStatus::Active))
            .filter(entities::product::Column::PublishedAt.is_not_null())
            .filter(product_channel_visibility_condition(
                self.db.get_database_backend(),
                public_channel_slug,
            ));
        if let Some(vendor) = vendor {
            query = query.filter(entities::product::Column::Vendor.eq(vendor));
        }
        if let Some(product_type) = product_type {
            query = query.filter(entities::product::Column::ProductType.eq(product_type));
        }
        if let Some(search) = types::effective_product_title_search(search) {
            query = query.filter(product_title_search_condition(
                self.db.get_database_backend(),
                tenant_id,
                search,
            ));
        }

        let total = query.clone().count(&self.db).await?;
        let products = query
            .order_by_desc(entities::product::Column::PublishedAt)
            .order_by_desc(entities::product::Column::CreatedAt)
            .order_by_desc(entities::product::Column::Id)
            .offset(offset)
            .limit(per_page)
            .all(&self.db)
            .await?;
        let product_ids = products
            .iter()
            .map(|product| product.id)
            .collect::<Vec<_>>();
        let translations = if product_ids.is_empty() {
            Vec::new()
        } else {
            entities::product_translation::Entity::find()
                .filter(entities::product_translation::Column::TenantId.eq(tenant_id))
                .filter(entities::product_translation::Column::ProductId.is_in(product_ids.clone()))
                .all(&self.db)
                .await?
        };
        let mut translations_by_product: HashMap<Uuid, Vec<entities::product_translation::Model>> =
            HashMap::new();
        for translation in translations {
            translations_by_product
                .entry(translation.product_id)
                .or_default()
                .push(translation);
        }
        let product_tags = self
            .load_product_tag_map(
                tenant_id,
                &products,
                locale,
                Some(fallback_locale),
                Some(context),
            )
            .await?;

        let items = products
            .into_iter()
            .map(|product| {
                let translation = translations_by_product.get(&product.id).and_then(|items| {
                    pick_public_product_translation(items.as_slice(), locale, fallback_locale)
                });
                let shipping_profile_slug = product
                    .shipping_profile_slug
                    .as_deref()
                    .and_then(normalize_shipping_profile_slug)
                    .or_else(|| extract_shipping_profile_slug(&product.metadata))
                    .unwrap_or_else(|| "default".to_string());
                crate::LegacyStorefrontProductListItem {
                    id: product.id,
                    status: product.status.into(),
                    title: translation
                        .map(|value| value.title.clone())
                        .unwrap_or_else(|| "Untitled product".to_string()),
                    handle: translation
                        .map(|value| value.handle.clone())
                        .unwrap_or_default(),
                    seller_id: product.seller_id,
                    vendor: product.vendor,
                    product_type: product.product_type,
                    shipping_profile_slug,
                    tags: product_tags.get(&product.id).cloned().unwrap_or_default(),
                    created_at: product.created_at.into(),
                    published_at: product.published_at.map(Into::into),
                }
            })
            .collect::<Vec<_>>();

        let has_next = offset
            .checked_add(items.len() as u64)
            .is_some_and(|through| through < total);

        Ok(crate::LegacyStorefrontProductList {
            items,
            total,
            page,
            per_page,
            has_next,
        })
    }

    #[instrument(skip(self))]
    pub async fn get_published_product_by_id_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<Option<ProductResponse>> {
        self.get_published_product_by_id_with_locale_fallback_in_context(
            tenant_id,
            product_id,
            locale,
            fallback_locale,
            public_channel_slug,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn get_published_product_by_id_with_locale_fallback_in_context(
        &self,
        tenant_id: Uuid,
        product_id: Uuid,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        context: Option<&rustok_api::PortContext>,
    ) -> CommerceResult<Option<ProductResponse>> {
        let started = std::time::Instant::now();
        let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        // Refuse hidden products before loading bounded dependent projections.
        let visible = entities::product::Entity::find_by_id(product_id)
            .filter(entities::product::Column::TenantId.eq(tenant_id))
            .one(&self.db)
            .await?;
        if visible.as_ref().is_none_or(|product| {
            product.status != entities::product::ProductStatus::Active
                || product.published_at.is_none()
                || !is_metadata_visible_for_public_channel(&product.metadata, public_channel_slug)
        }) {
            return Ok(None);
        }
        let projection = match context {
            Some(context) => {
                self.get_product_for_catalog_read(
                    tenant_id,
                    product_id,
                    locale,
                    Some(fallback_locale),
                    Some(MAX_STOREFRONT_PRODUCT_VARIANTS),
                    context,
                )
                .await
            }
            None => {
                self.get_product_in(
                    &self.db,
                    tenant_id,
                    product_id,
                    locale,
                    Some(fallback_locale),
                    Some(MAX_STOREFRONT_PRODUCT_VARIANTS),
                )
                .await
            }
        };
        let mut product = match projection {
            Ok(product) => product,
            Err(CommerceError::ProductNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        };

        if product.status != crate::dto::ProductStatus::Active
            || product.published_at.is_none()
            || !is_metadata_visible_for_public_channel(&product.metadata, public_channel_slug)
        {
            return Ok(None);
        }

        // Axis/tuple consistency and combination identity are enforced by the
        // write side (create/update variant validation plus the identity update in
        // `assign_variant_axis_values_in_tx`); public reads stay pure projections
        // and never re-derive or refuse catalog state.
        apply_public_channel_inventory_to_product(
            self.inventory_port.as_ref(),
            &self.db,
            tenant_id,
            &mut product,
            public_channel_slug,
        )
        .await?;

        // Specifications travel with the detail contract: the owner resolves which attributes may
        // reach the storefront and formats every value, so a consumer renders a table and nothing
        // else.
        let taxonomy_port = self.taxonomy();
        use crate::services::catalog_schema_service::effective_forms::ProductFormHierarchy;
        let hierarchy = match self.category_parents_port.as_deref() {
            Some(port) => ProductFormHierarchy::Published {
                port,
                context,
                deadline: catalog_sql_deadline(
                    started,
                    context.and_then(|scope| scope.deadline_ms),
                ),
            },
            None => ProductFormHierarchy::Embedded(taxonomy_port.as_ref()),
        };
        product.storefront_attributes =
            super::storefront_attributes::load_storefront_product_attributes(
                &self.db,
                hierarchy,
                tenant_id,
                product_id,
                locale,
                fallback_locale,
            )
            .await?;

        Ok(Some(localize_product_response(
            product,
            locale,
            fallback_locale,
        )))
    }

    #[instrument(skip(self))]
    pub async fn get_published_product_by_handle_with_locale_fallback(
        &self,
        tenant_id: Uuid,
        handle: &str,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
    ) -> CommerceResult<Option<ProductResponse>> {
        self.get_published_product_by_handle_with_locale_fallback_in_context(
            tenant_id,
            handle,
            locale,
            fallback_locale,
            public_channel_slug,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn get_published_product_by_handle_with_locale_fallback_in_context(
        &self,
        tenant_id: Uuid,
        handle: &str,
        locale: &str,
        fallback_locale: Option<&str>,
        public_channel_slug: Option<&str>,
        context: Option<&rustok_api::PortContext>,
    ) -> CommerceResult<Option<ProductResponse>> {
        let fallback_locale = fallback_locale.unwrap_or(PLATFORM_FALLBACK_LOCALE);
        let Some(product_id) = find_published_product_id_by_handle(
            &self.db,
            tenant_id,
            handle,
            locale,
            fallback_locale,
            public_channel_slug,
        )
        .await?
        else {
            return Ok(None);
        };

        self.get_published_product_by_id_with_locale_fallback_in_context(
            tenant_id,
            product_id,
            locale,
            Some(fallback_locale),
            public_channel_slug,
            context,
        )
        .await
    }
}

pub(crate) fn product_title_search_condition(
    backend: sea_orm::DbBackend,
    tenant_id: Uuid,
    search: &str,
) -> sea_orm::Condition {
    let pattern = product_title_substring_like_pattern(search);
    let exists_sql = match backend {
        sea_orm::DbBackend::Sqlite => {
            "EXISTS (
                SELECT 1
                FROM product_translations pt
                WHERE pt.product_id = products.id
                  AND pt.tenant_id = ?
                  AND LOWER(pt.title) LIKE LOWER(?) ESCAPE '!'
            )"
        }
        _ => {
            "EXISTS (
                SELECT 1
                FROM product_translations pt
                WHERE pt.product_id = products.id
                  AND pt.tenant_id = $1
                  AND LOWER(pt.title) LIKE LOWER($2) ESCAPE '!'
            )"
        }
    };

    sea_orm::Condition::all().add(sea_orm::sea_query::Expr::cust_with_values(
        exists_sql,
        vec![
            sea_orm::Value::from(tenant_id),
            sea_orm::Value::from(pattern),
        ],
    ))
}

pub(super) fn storefront_price_membership(
    prices: &HashMap<Uuid, StorefrontProductListPrice>,
) -> sea_orm::Condition {
    if prices.is_empty() {
        sea_orm::Condition::all().add(sea_orm::sea_query::Expr::cust("1 = 0"))
    } else {
        sea_orm::Condition::all().add(entities::product::Column::Id.is_in(prices.keys().copied()))
    }
}

struct CardCopy {
    locale: String,
    title: String,
    handle: String,
}

#[derive(Default)]
struct CardContent {
    translations: HashMap<Uuid, Vec<CardCopy>>,
    tags: Vec<entities::product_tag::Model>,
}

// Both relations are scoped by the same tenant and bounded page. UNION ALL
// preserves each attachment once, without multiplying tags by locale count.
async fn load_card_content(
    tx: &sea_orm::DatabaseTransaction,
    tenant_id: Uuid,
    ids: &[Uuid],
    deadline: Option<std::time::Instant>,
) -> CommerceResult<CardContent> {
    use sea_orm::{DbBackend, DbErr};
    let mut content = CardContent::default();
    if ids.is_empty() {
        return Ok(content);
    }
    let backend = tx.get_database_backend();
    let prefix = match backend {
        DbBackend::Postgres => "$",
        DbBackend::Sqlite => "?",
        _ => return Err(DbErr::Custom("Unsupported catalog backend".into()).into()),
    };
    let keys = (2..=ids.len() + 1)
        .map(|i| format!("{prefix}{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let scope = format!("tenant_id = {prefix}1 AND product_id IN ({keys})");
    let sql = format!(
        r#"
        SELECT product_id, locale, title, handle, NULL AS term_id, NULL AS created_at
        FROM product_translations WHERE {scope}
        UNION ALL
        SELECT product_id, NULL, NULL, NULL, term_id, created_at
        FROM product_tags WHERE {scope}
        ORDER BY product_id, created_at"#
    );
    let values = std::iter::once(tenant_id)
        .chain(ids.iter().copied())
        .map(sea_orm::Value::from);
    configure_catalog_read_sql(tx, deadline).await?;
    for row in tx
        .query_all_raw(Statement::from_sql_and_values(backend, sql, values))
        .await?
    {
        let product_id = row.try_get("", "product_id")?;
        if let Some(term_id) = row.try_get::<Option<Uuid>>("", "term_id")? {
            content.tags.push(entities::product_tag::Model {
                tenant_id,
                product_id,
                term_id,
                created_at: row.try_get("", "created_at")?,
            });
        } else {
            content
                .translations
                .entry(product_id)
                .or_default()
                .push(CardCopy {
                    locale: row.try_get("", "locale")?,
                    title: row.try_get("", "title")?,
                    handle: row.try_get("", "handle")?,
                });
        }
    }
    Ok(content)
}

const PRIMARY_IMAGE_ID: &str = "(SELECT candidate.id FROM product_images AS candidate
    WHERE candidate.product_id = products.id
    ORDER BY candidate.position ASC, candidate.id ASC LIMIT 1)";

fn storefront_primary_images_query(
    tenant_id: Uuid,
    product_ids: &[Uuid],
) -> sea_orm::Select<entities::product_image::Entity> {
    use sea_orm::sea_query::{Expr, Query};

    // Start from the bounded page of parent products. Each parent contributes
    // at most one image ID, using the existing (product_id, position) index.
    let primary_ids = Query::select()
        .expr(Expr::cust(PRIMARY_IMAGE_ID))
        .from(entities::product::Entity)
        .and_where(entities::product::Column::TenantId.eq(tenant_id))
        .and_where(entities::product::Column::Id.is_in(product_ids.iter().copied()))
        .to_owned();
    entities::product_image::Entity::find()
        .filter(entities::product_image::Column::Id.in_subquery(primary_ids))
}

impl CatalogService {
    fn embedded_price_filter_selected(&self) -> bool {
        self.storefront_card_price_port.is_none() && self.pricing_port.is_some()
    }

    async fn bounded_price_candidate_ids(
        txn: &sea_orm::DatabaseTransaction,
        candidates: sea_orm::Select<entities::product::Entity>,
        sql_deadline: Option<std::time::Instant>,
    ) -> CommerceResult<Option<Vec<Uuid>>> {
        configure_catalog_read_sql(txn, sql_deadline).await?;
        let ids = candidates
            .select_only()
            .column(entities::product::Column::Id)
            .order_by_asc(entities::product::Column::Id)
            .limit((MAX_EMBEDDED_PRICE_PRODUCTS + 1) as u64)
            .into_tuple::<Uuid>()
            .all(txn)
            .await?;
        Ok((ids.len() <= MAX_EMBEDDED_PRICE_PRODUCTS).then_some(ids))
    }

    async fn can_filter_storefront_prices(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        candidates: sea_orm::Select<entities::product::Entity>,
        sql_deadline: Option<std::time::Instant>,
    ) -> CommerceResult<bool> {
        if !self.embedded_price_filter_selected() {
            return Ok(false);
        }
        let Some(ids) = Self::bounded_price_candidate_ids(txn, candidates, sql_deadline).await?
        else {
            return Ok(false);
        };
        if ids.is_empty() {
            return Ok(false);
        }
        configure_catalog_read_sql(txn, sql_deadline).await?;
        let variants = entities::product_variant::Entity::find()
            .select_only()
            .column(entities::product_variant::Column::Id)
            .filter(entities::product_variant::Column::TenantId.eq(tenant_id))
            .filter(entities::product_variant::Column::ProductId.is_in(ids))
            .limit(MAX_EMBEDDED_PRICE_VARIANTS + 1)
            .into_tuple::<Uuid>()
            .all(txn)
            .await?;
        Ok(!variants.is_empty() && variants.len() as u64 <= MAX_EMBEDDED_PRICE_VARIANTS)
    }

    /// Resolve one bounded owner price snapshot for every candidate, before
    /// sorting and pagination. Never classify just the requested Product page.
    pub(super) async fn match_storefront_price_filter(
        &self,
        txn: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
        candidates: sea_orm::Select<entities::product::Entity>,
        public_channel_slug: Option<&str>,
        filter: &crate::StorefrontPriceFilter,
        sql_deadline: Option<std::time::Instant>,
    ) -> CommerceResult<HashMap<Uuid, StorefrontProductListPrice>> {
        // Remote Pricing reads Product's variant links itself. Do not make that
        // round trip while Product holds a read transaction or silently use
        // embedded prices when a remote owner has been selected.
        if !self.embedded_price_filter_selected() {
            return Err(rustok_core::error::Error::External(
                "The selected Pricing profile cannot filter this catalog snapshot".into(),
            )
            .into());
        }
        let ids = Self::bounded_price_candidate_ids(txn, candidates, sql_deadline)
            .await?
            .ok_or_else(|| {
                CommerceError::Validation("Narrow the catalog before filtering by price".into())
            })?;
        if ids.is_empty() {
            return Ok(HashMap::new());
        }

        let mut prices = self
            .load_storefront_product_list_prices(
                txn,
                tenant_id,
                &ids,
                Some(filter.currency_code()),
                public_channel_slug,
                sql_deadline,
                Some(MAX_EMBEDDED_PRICE_VARIANTS),
            )
            .await?;

        if prices.values().any(|price| {
            !price
                .currency_code
                .eq_ignore_ascii_case(filter.currency_code())
                || price.amount < rust_decimal::Decimal::ZERO
        }) {
            return Err(rustok_core::error::Error::Internal(
                "Pricing returned a card price outside the selected currency or amount domain"
                    .into(),
            )
            .into());
        }
        prices.retain(|_, price| filter.contains(price.amount));
        Ok(prices)
    }

    pub(crate) async fn load_storefront_product_list_prices(
        &self,
        conn: &(impl ConnectionTrait + AsPricingConnection),
        tenant_id: Uuid,
        product_ids: &[Uuid],
        currency_code: Option<&str>,
        public_channel_slug: Option<&str>,
        sql_deadline: Option<std::time::Instant>,
        max_variants: Option<u64>,
    ) -> CommerceResult<HashMap<Uuid, StorefrontProductListPrice>> {
        let Some(port) = &self.pricing_port else {
            return Ok(HashMap::new());
        };
        if product_ids.is_empty() {
            return Ok(HashMap::new());
        }
        configure_catalog_read_sql(conn, sql_deadline).await?;
        let mut query = entities::product_variant::Entity::find()
            .filter(entities::product_variant::Column::TenantId.eq(tenant_id))
            .filter(
                entities::product_variant::Column::ProductId.is_in(product_ids.iter().copied()),
            );
        if let Some(limit) = max_variants {
            query = query.limit(limit + 1);
        }
        let variants = query.all(conn).await?;
        if max_variants.is_some_and(|limit| variants.len() as u64 > limit) {
            return Err(CommerceError::Validation(
                "Narrow the catalog before filtering by price".into(),
            ));
        }
        if variants.is_empty() {
            return Ok(HashMap::new());
        }
        let variant_ids = variants
            .iter()
            .map(|variant| variant.id)
            .collect::<Vec<_>>();
        let variant_to_product: HashMap<Uuid, Uuid> = variants
            .into_iter()
            .map(|variant| (variant.id, variant.product_id))
            .collect();
        configure_catalog_read_sql(conn, sql_deadline).await?;
        let prices = port
            .load_storefront_list_prices(
                conn.as_pricing_connection(),
                tenant_id,
                &variant_to_product,
                &variant_ids,
                currency_code,
                public_channel_slug,
            )
            .await?;
        validate_storefront_price_snapshot(&variant_to_product, currency_code, &prices)?;
        Ok(prices)
    }

    /// Loads the lowest-position image of every listed product together with
    /// its locale-resolved alt text.
    ///
    /// The storefront list contract owns this projection so catalog cards can
    /// render real media instead of placeholders. SQL returns at most one
    /// image per displayed Product; a second query loads only their translations.
    pub(crate) async fn load_storefront_product_list_media(
        &self,
        conn: &impl ConnectionTrait,
        tenant_id: Uuid,
        product_ids: &[Uuid],
        locale: &str,
        fallback_locale: &str,
        sql_deadline: Option<std::time::Instant>,
    ) -> CommerceResult<HashMap<Uuid, StorefrontProductListImage>> {
        if product_ids.is_empty() {
            return Ok(HashMap::new());
        }

        configure_catalog_read_sql(conn, sql_deadline).await?;
        let images = storefront_primary_images_query(tenant_id, product_ids)
            .all(conn)
            .await?;
        Self::project_card_images(conn, images, locale, fallback_locale, sql_deadline).await
    }

    async fn project_card_images(
        conn: &impl ConnectionTrait,
        images: Vec<entities::product_image::Model>,
        locale: &str,
        fallback_locale: &str,
        sql_deadline: Option<std::time::Instant>,
    ) -> CommerceResult<HashMap<Uuid, StorefrontProductListImage>> {
        let image_ids = images.iter().map(|image| image.id).collect::<Vec<_>>();
        let translations = if image_ids.is_empty() {
            Vec::new()
        } else {
            configure_catalog_read_sql(conn, sql_deadline).await?;
            entities::product_image_translation::Entity::find()
                .filter(
                    entities::product_image_translation::Column::ImageId.is_in(image_ids.clone()),
                )
                .all(conn)
                .await?
        };
        let mut translations_by_image: HashMap<
            Uuid,
            Vec<entities::product_image_translation::Model>,
        > = HashMap::new();
        for translation in translations {
            translations_by_image
                .entry(translation.image_id)
                .or_default()
                .push(translation);
        }

        Ok(images
            .into_iter()
            .map(|image| {
                let alt_text = translations_by_image
                    .get(&image.id)
                    .and_then(|translations| {
                        projection::resolve_image_alt_text(
                            translations.as_slice(),
                            locale,
                            Some(fallback_locale),
                        )
                    });
                (
                    image.product_id,
                    StorefrontProductListImage {
                        media_id: image.media_id,
                        url: helpers::format_product_media_url(image.media_id),
                        alt_text,
                        position: image.position,
                    },
                )
            })
            .collect())
    }
}

#[cfg(test)]
mod seo_scan_bounds_tests {
    use super::*;

    #[test]
    fn seo_scan_rejects_zero_and_unbounded_batch_sizes() {
        assert!(validate_published_product_scan_limit(0).is_err());
        assert_eq!(validate_published_product_scan_limit(1).unwrap(), 1);
        assert_eq!(validate_published_product_scan_limit(500).unwrap(), 500);
        assert!(validate_published_product_scan_limit(501).is_err());
        assert!(validate_published_product_scan_limit(u64::MAX).is_err());
    }
}

#[cfg(test)]
mod product_title_search_tenant_tests {
    use super::*;
    use sea_orm::{DbBackend, QueryTrait};

    #[test]
    fn title_filter_uses_tenant_scoped_translation_rows_on_both_backends() {
        let tenant_id = Uuid::new_v4();
        for backend in [DbBackend::Sqlite, DbBackend::Postgres] {
            let statement = entities::product::Entity::find()
                .filter(product_title_search_condition(backend, tenant_id, "desk"))
                .build(backend);
            assert!(statement.sql.contains("pt.product_id = products.id"));
            assert!(statement.sql.contains("pt.tenant_id ="));
            assert!(statement.sql.contains("ESCAPE '!'"));
            assert!(statement.sql.contains("LOWER(pt.title) LIKE LOWER("));
            assert_eq!(statement.values.as_ref().map(|v| v.0.len()), Some(2));
        }
    }
}

#[cfg(test)]
mod catalog_page_offset_tests {
    use super::*;

    #[test]
    fn page_offset_must_fit_the_database_signed_integer() {
        let max_offset = i64::MAX as u64;
        assert_eq!(catalog_page_offset(1, 48).unwrap(), 0);
        assert_eq!(catalog_page_offset(210, 48).unwrap(), 10_032);
        assert_eq!(catalog_page_offset(max_offset + 1, 1).unwrap(), max_offset);

        for (page, per_page) in [(0, 1), (max_offset + 2, 1), (u64::MAX, 100)] {
            assert!(matches!(
                catalog_page_offset(page, per_page),
                Err(CommerceError::Validation(_))
            ));
        }
    }
}

#[cfg(test)]
mod storefront_primary_image_tests {
    use super::*;
    use sea_orm::{Database, DbBackend, Statement};

    #[tokio::test]
    async fn selects_only_the_first_image_of_each_requested_tenant_product() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE products (id BLOB PRIMARY KEY, tenant_id BLOB NOT NULL);
             CREATE TABLE product_images (
                 id BLOB PRIMARY KEY, product_id BLOB NOT NULL,
                 media_id BLOB NOT NULL, position INTEGER NOT NULL
             );",
        )
        .await
        .unwrap();

        let tenant_id = Uuid::new_v4();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let imageless = Uuid::new_v4();
        let foreign = Uuid::new_v4();
        let off_page = Uuid::new_v4();
        for (id, owner) in [
            (first, tenant_id),
            (second, tenant_id),
            (imageless, tenant_id),
            (foreign, Uuid::new_v4()),
            (off_page, tenant_id),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO products (id, tenant_id) VALUES (?, ?)",
                [id.into(), owner.into()],
            ))
            .await
            .unwrap();
        }

        let first_image = Uuid::from_u128(1);
        let second_image = Uuid::from_u128(2);
        for (id, product_id, position) in [
            (Uuid::from_u128(3), first, 4),
            (Uuid::from_u128(4), first, 1),
            (first_image, first, 1),
            (second_image, second, 0),
            (Uuid::from_u128(5), foreign, 0),
            (Uuid::from_u128(6), off_page, 0),
        ] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO product_images (id, product_id, media_id, position) VALUES (?, ?, ?, ?)",
                [id.into(), product_id.into(), Uuid::new_v4().into(), position.into()],
            ))
            .await
            .unwrap();
        }

        let images =
            storefront_primary_images_query(tenant_id, &[first, second, imageless, foreign])
                .all(&db)
                .await
                .unwrap();
        assert_eq!(images.len(), 2);
        let actual = images
            .into_iter()
            .map(|image| (image.product_id, image.id))
            .collect::<HashMap<_, _>>();
        assert_eq!(
            actual,
            HashMap::from([(first, first_image), (second, second_image)])
        );
    }
}

use crate::dto::{
    ProductImageResponse, ProductSeoProjection, ProductStatus, ProductTranslationResponse,
};
use async_trait::async_trait;
use rustok_api::{PortActor, PortContext};
use rustok_seo_targets::{
    ProductCategorySeoCopy, ProductCategorySeoCopyReader, ProductCategorySeoImageReader,
    SeoTargetImageRecord,
};
use rustok_seo_targets::{
    SeoBulkSummaryPage, SeoBulkSummaryRecord, SeoLoadedTargetRecord, SeoRouteMatchRecord,
    SeoSitemapCandidateRecord, SeoTargetAlternateRoute, SeoTargetBulkPageRequest,
    SeoTargetCapabilities, SeoTargetError, SeoTargetLoadRequest, SeoTargetLoadScope,
    SeoTargetLoadTargetsRequest, SeoTargetOpenGraphRecord, SeoTargetProvider,
    SeoTargetResult as AnyResult, SeoTargetRouteResolveRequest, SeoTargetRuntimeContext,
    SeoTargetSitemapRequest, SeoTargetSlug, SeoTemplateFieldMap, builtin_slug,
    populate_image_template_fields, schema,
};
use sea_orm::DatabaseBackend;
use url::Url;
use uuid::Uuid;

use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tokio::{
    task::JoinSet,
    time::{Instant, timeout_at},
};

use crate::CatalogService;
use crate::media_presentation::{MediaPublicImageProvider, resolve_product_image_descriptor};

const BULK_FETCH_SIZE: u64 = 48;
const COVER_READ_BUDGET: Duration = Duration::from_secs(2);
const COVER_READ_CONCURRENCY: usize = 16;

/// Embedded Product implementation of the shared Category SEO read capability.
pub(crate) struct ProductCategorySeoReader;

#[async_trait]
impl ProductCategorySeoCopyReader for ProductCategorySeoReader {
    async fn read_copy(
        &self,
        runtime: &SeoTargetRuntimeContext,
        tenant_id: Uuid,
        category_id: Uuid,
        locale: &str,
    ) -> AnyResult<ProductCategorySeoCopy> {
        // The canonical Category SEO migration and all writers are PostgreSQL-only.
        // Portable SQLite fixtures have no such store and cannot author this copy.
        if runtime.db.get_database_backend() == DatabaseBackend::Sqlite {
            return Ok(ProductCategorySeoCopy::default());
        }
        let service = crate::services::ProductCatalogSchemaService::new(
            runtime.db.clone(),
            runtime.event_bus.clone(),
        );
        let snapshot = service
            .category_seo(tenant_id, category_id, locale)
            .await
            .map_err(SeoTargetError::provider)?;
        Ok(snapshot
            .copy
            .map_or_else(ProductCategorySeoCopy::default, |copy| {
                ProductCategorySeoCopy {
                    meta_title: copy.meta_title,
                    meta_description: copy.meta_description,
                }
            }))
    }
}

#[async_trait]
impl ProductCategorySeoImageReader for ProductCategorySeoReader {
    async fn read_public_image(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
        effective_locale: &str,
        cover_media_id: Option<Uuid>,
        image_media_id: Option<Uuid>,
    ) -> Option<SeoTargetImageRecord> {
        let provider = runtime
            .runtime_extensions
            .get::<MediaPublicImageProvider>()?;
        let deadline = Instant::now() + COVER_READ_BUDGET;
        for media_id in category_image_candidates(cover_media_id, image_media_id) {
            let context = cover_port_context(
                request.tenant_id,
                request.channel_slug,
                media_id,
                effective_locale.to_owned(),
            );
            // Always use the public Media port, even for authoring previews.
            // Taxonomy supplies identities, not trusted delivery URLs.
            if let Some(image) =
                resolve_public_cover(Some(provider), context, media_id, "", None, deadline).await
            {
                return Some(image);
            }
        }
        None
    }
}

fn category_image_candidates(
    cover: Option<Uuid>,
    image: Option<Uuid>,
) -> impl Iterator<Item = Uuid> {
    let cover = cover.filter(|id| !id.is_nil());
    let image = image.filter(|id| !id.is_nil() && Some(*id) != cover);
    cover.into_iter().chain(image)
}

#[cfg(test)]
mod category_image_tests {
    use super::*;

    #[test]
    fn cover_precedes_thumbnail_without_duplicate_or_nil_reads() {
        let cover = Uuid::new_v4();
        let image = Uuid::new_v4();
        assert_eq!(
            category_image_candidates(Some(cover), Some(image)).collect::<Vec<_>>(),
            vec![cover, image]
        );
        assert_eq!(
            category_image_candidates(Some(cover), Some(cover)).collect::<Vec<_>>(),
            vec![cover]
        );
        assert_eq!(
            category_image_candidates(Some(Uuid::nil()), Some(image)).collect::<Vec<_>>(),
            vec![image]
        );
        assert!(category_image_candidates(None, None).next().is_none());
    }
}

#[derive(Clone, Default)]
pub struct ProductSeoTargetProvider;

#[async_trait]
impl SeoTargetProvider for ProductSeoTargetProvider {
    fn slug(&self) -> SeoTargetSlug {
        // INVARIANT: builtin_slug::PRODUCT is a valid compile-time SEO target slug.
        SeoTargetSlug::new(builtin_slug::PRODUCT).expect("builtin SEO target slug must stay valid")
    }

    fn display_name(&self) -> &'static str {
        "Product"
    }

    fn owner_module_slug(&self) -> &'static str {
        "product"
    }

    fn capabilities(&self) -> SeoTargetCapabilities {
        SeoTargetCapabilities::new(true, true, true, true)
    }

    async fn load_target(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
    ) -> AnyResult<Option<SeoLoadedTargetRecord>> {
        let publication = match product_publication(
            runtime,
            request.scope,
            request.tenant_id,
            request.channel_slug,
            request.locale,
        ) {
            rustok_seo_targets::SeoRoutePublication::Independent => None,
            rustok_seo_targets::SeoRoutePublication::Selected(policy) => Some(policy),
            rustok_seo_targets::SeoRoutePublication::Unavailable => return Ok(None),
        };
        let service = CatalogService::new(runtime.db.clone(), runtime.event_bus.clone());
        let product = service
            .get_product_seo_projection(
                request.tenant_id,
                request.target_id,
                request.locale,
                request.default_locale,
            )
            .await
            .map_err(SeoTargetError::provider)?;
        let Some(mut product) = product else {
            return Ok(None);
        };

        if matches!(request.scope, SeoTargetLoadScope::PublicRoute) {
            if product.status != ProductStatus::Active || product.published_at.is_none() {
                return Ok(None);
            }
            // Publication alone is insufficient: channel-restricted products
            // must not be returned as public SEO targets for another channel.
            let visible = service
                .visible_published_product_ids(
                    request.tenant_id,
                    &[request.target_id],
                    request.channel_slug,
                )
                .await
                .map_err(SeoTargetError::provider)?;
            if !visible.contains(&request.target_id) {
                return Ok(None);
            }
        }

        let Some(effective_locale) =
            prepare_product_locale(&mut product, publication, request.locale)
        else {
            return Ok(None);
        };
        let image = if matches!(request.scope, SeoTargetLoadScope::PublicRoute) {
            load_public_covers(
                runtime,
                std::iter::once(&product),
                request.tenant_id,
                request.locale,
                request.default_locale,
                request.channel_slug,
                publication,
            )
            .await
            .remove(&product.id)
        } else {
            authoring_cover(&product, request.locale, request.default_locale)
        };
        Ok(Some(map_selected_product_response(
            &product,
            request.locale,
            &effective_locale,
            request.default_locale,
            image,
        )))
    }

    /// Set-based state loads: one four-query page of projections per call instead of
    /// per-id detail reads, so diagnostics/export scans stop paying the product
    /// detail fan-out (variants, prices, inventory, attributes) per target.
    async fn load_targets(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadTargetsRequest<'_>,
    ) -> AnyResult<Vec<(Uuid, Option<SeoLoadedTargetRecord>)>> {
        let publication = match product_publication(
            runtime,
            request.scope,
            request.tenant_id,
            request.channel_slug,
            request.locale,
        ) {
            rustok_seo_targets::SeoRoutePublication::Independent => None,
            rustok_seo_targets::SeoRoutePublication::Selected(policy) => Some(policy),
            rustok_seo_targets::SeoRoutePublication::Unavailable => {
                return Ok(request
                    .target_ids
                    .iter()
                    .copied()
                    .map(|id| (id, None))
                    .collect());
            }
        };
        let service = CatalogService::new(runtime.db.clone(), runtime.event_bus.clone());
        let projections = service
            .get_product_seo_projections(
                request.tenant_id,
                request.target_ids,
                request.locale,
                request.default_locale,
            )
            .await
            .map_err(SeoTargetError::provider)?;
        let visible_public_ids: Option<HashSet<Uuid>> =
            if matches!(request.scope, SeoTargetLoadScope::PublicRoute) {
                Some(
                    service
                        .visible_published_product_ids(
                            request.tenant_id,
                            request.target_ids,
                            request.channel_slug,
                        )
                        .await
                        .map_err(SeoTargetError::provider)?,
                )
            } else {
                None
            };
        let mut effective_locales = HashMap::new();
        let mut by_id = projections
            .into_iter()
            .filter(|projection| {
                visible_public_ids.as_ref().is_none_or(|visible| {
                    projection.status == ProductStatus::Active
                        && projection.published_at.is_some()
                        && visible.contains(&projection.id)
                })
            })
            .filter_map(|mut projection| {
                let effective =
                    prepare_product_locale(&mut projection, publication, request.locale)?;
                effective_locales.insert(projection.id, effective);
                Some((projection.id, projection))
            })
            .collect::<HashMap<_, _>>();
        let mut public_covers = if visible_public_ids.is_some() {
            // Resolve the borrowed map lookups before entering the async loader.
            let selected: Vec<_> = request
                .target_ids
                .iter()
                .filter_map(|id| by_id.get(id))
                .collect();
            load_public_covers(
                runtime,
                selected,
                request.tenant_id,
                request.locale,
                request.default_locale,
                request.channel_slug,
                publication,
            )
            .await
        } else {
            HashMap::new()
        };
        let mut records = Vec::with_capacity(request.target_ids.len());
        for target_id in request.target_ids.iter().copied() {
            let record = by_id.remove(&target_id).and_then(|projection| {
                let effective_locale = effective_locales.remove(&target_id)?;
                let image = if visible_public_ids.is_some() {
                    public_covers.remove(&target_id)
                } else {
                    authoring_cover(&projection, request.locale, request.default_locale)
                };
                Some(map_selected_product_response(
                    &projection,
                    request.locale,
                    &effective_locale,
                    request.default_locale,
                    image,
                ))
            });
            records.push((target_id, record));
        }
        Ok(records)
    }

    async fn resolve_route(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetRouteResolveRequest<'_>,
    ) -> AnyResult<Option<SeoRouteMatchRecord>> {
        let Some(handle) = parse_product_route(request.route)? else {
            return Ok(None);
        };
        let publication = match runtime.route_publication(
            request.tenant_id,
            request.channel_slug,
            request.locale,
        ) {
            rustok_seo_targets::SeoRoutePublication::Unavailable => return Ok(None),
            rustok_seo_targets::SeoRoutePublication::Selected(policy) => Some(policy),
            rustok_seo_targets::SeoRoutePublication::Independent => None,
        };
        if let Some(policy) = publication {
            let Some(scope) = policy.channel_scope() else {
                return Ok(None);
            };
            let id = crate::services::catalog::helpers::find_published_product_id_by_handle_for_publication(
                &runtime.db, request.tenant_id, &handle, request.locale, &scope.slug, policy,
            ).await.map_err(SeoTargetError::provider)?;
            return Ok(id.map(|target_id| SeoRouteMatchRecord {
                target_kind: self.slug(),
                target_id,
            }));
        }
        let service = CatalogService::new(runtime.db.clone(), runtime.event_bus.clone());
        let product = service
            .get_published_product_by_handle_with_locale_fallback(
                request.tenant_id,
                handle.as_str(),
                request.locale,
                Some(request.default_locale),
                request.channel_slug,
            )
            .await
            .map_err(SeoTargetError::provider)?;

        Ok(product.map(|product| SeoRouteMatchRecord {
            target_kind: self.slug(),
            target_id: product.id,
        }))
    }

    async fn list_bulk_summaries_page(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetBulkPageRequest<'_>,
    ) -> AnyResult<SeoBulkSummaryPage> {
        let service = CatalogService::new(runtime.db.clone(), runtime.event_bus.clone());
        let after = request
            .after
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| SeoTargetError::provider("invalid product SEO bulk cursor"))?;
        let (product_ids, next_after) = service
            .scan_published_product_ids(request.tenant_id, None, after, request.limit)
            .await
            .map_err(SeoTargetError::provider)?;

        let projections = service
            .get_product_seo_projections(
                request.tenant_id,
                &product_ids,
                request.locale,
                request.default_locale,
            )
            .await
            .map_err(SeoTargetError::provider)?;
        let mut by_id = projections
            .into_iter()
            .map(|projection| (projection.id, projection))
            .collect::<HashMap<_, _>>();
        let mut items = Vec::with_capacity(product_ids.len());
        for product_id in product_ids {
            if let Some(projection) = by_id.remove(&product_id) {
                items.push(product_summary_from_projection(
                    &projection,
                    request.locale,
                    request.default_locale,
                ));
            }
        }
        Ok(SeoBulkSummaryPage {
            items,
            next_cursor: next_after.map(|id| id.to_string()),
        })
    }

    async fn sitemap_candidates(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetSitemapRequest<'_>,
    ) -> AnyResult<Vec<SeoSitemapCandidateRecord>> {
        request.validate_runtime(runtime)?;
        let service = CatalogService::new(runtime.db.clone(), runtime.event_bus.clone());
        let mut after: Option<Uuid> = None;
        let mut candidates = Vec::new();

        loop {
            // Same storefront base filters, including the exact selected Channel,
            // walked by id instead of offset.
            let (product_ids, next_after) = service
                .scan_published_product_ids(
                    request.tenant_id(),
                    request.channel_slug(),
                    after,
                    BULK_FETCH_SIZE,
                )
                .await
                .map_err(SeoTargetError::provider)?;
            if request.publication().is_some() {
                candidates.extend(
                    request
                        .materialize_selected(self, runtime, &product_ids)
                        .await?,
                );
                match next_after {
                    Some(cursor) => {
                        after = Some(cursor);
                        continue;
                    }
                    None => break,
                }
            }
            let projections = service
                .get_product_seo_projections(
                    request.tenant_id(),
                    &product_ids,
                    request.default_locale(),
                    request.default_locale(),
                )
                .await
                .map_err(SeoTargetError::provider)?;
            let mut covers = load_public_covers(
                runtime,
                &projections,
                request.tenant_id(),
                request.default_locale(),
                request.default_locale(),
                None,
                None,
            )
            .await;
            let mut by_id = projections
                .into_iter()
                .map(|projection| (projection.id, projection))
                .collect::<HashMap<_, _>>();
            for product_id in product_ids {
                if let Some(projection) = by_id.remove(&product_id) {
                    candidates.push(product_sitemap_candidate_from_projection(
                        &projection,
                        request.default_locale(),
                        covers.remove(&product_id),
                    ));
                }
            }
            match next_after {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }

        Ok(candidates)
    }
}

/// Authoring keeps its independent inventory; public scope uses the shared
/// three-way admission result without constructing a second policy.
fn product_publication<'a>(
    runtime: &'a SeoTargetRuntimeContext,
    scope: SeoTargetLoadScope,
    tenant: Uuid,
    channel: Option<&str>,
    locale: &str,
) -> rustok_seo_targets::SeoRoutePublication<'a> {
    if matches!(scope, SeoTargetLoadScope::Authoring) {
        return rustok_seo_targets::SeoRoutePublication::Independent;
    }
    runtime.route_publication(tenant, channel, locale)
}

fn prepare_product_locale(
    projection: &mut ProductSeoProjection,
    policy: Option<&rustok_api::SiteLocaleAdmission>,
    locale: &str,
) -> Option<String> {
    let Some(policy) = policy else {
        return Some(locale.to_owned());
    };
    let (_, effective) = policy.select_exact(locale, &projection.translations, |item| {
        item.locale.as_str()
    })?;
    projection
        .translations
        .retain(|item| policy.admits(&item.locale));
    for image in &mut projection.images {
        image
            .translations
            .retain(|item| policy.admits(&item.locale));
        // The generic projection's alt could have been chosen from a disabled locale.
        image.alt_text = policy
            .select_exact(&effective, &image.translations, |item| item.locale.as_str())
            .and_then(|(item, _)| item.alt_text.clone());
    }
    Some(effective)
}

fn map_selected_product_response(
    projection: &ProductSeoProjection,
    requested: &str,
    effective: &str,
    default_locale: &str,
    image: Option<SeoTargetImageRecord>,
) -> SeoLoadedTargetRecord {
    // Existing owner mapper selects the exact effective translation first.
    let mut record = map_product_response(projection, effective, default_locale, image);
    record.requested_locale = Some(requested.to_owned());
    record
}

fn product_summary_from_projection(
    projection: &ProductSeoProjection,
    locale: &str,
    default_locale: &str,
) -> SeoBulkSummaryRecord {
    let mapped = map_product_response(projection, locale, default_locale, None);
    SeoBulkSummaryRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        effective_locale: mapped.effective_locale,
        label: mapped.title,
        route: mapped.canonical_route,
    }
}

fn product_sitemap_candidate_from_projection(
    projection: &ProductSeoProjection,
    default_locale: &str,
    image: Option<SeoTargetImageRecord>,
) -> SeoSitemapCandidateRecord {
    let mapped = map_product_response(projection, default_locale, default_locale, image);
    SeoSitemapCandidateRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        locale: mapped.effective_locale,
        route: mapped.canonical_route,
        images: mapped.open_graph.images,
        alternates: mapped.alternates,
    }
}

fn map_product_response(
    product: &ProductSeoProjection,
    requested_locale: &str,
    default_locale: &str,
    primary_image: Option<SeoTargetImageRecord>,
) -> SeoLoadedTargetRecord {
    let (translation, effective_locale) = resolve_product_translation(
        product.translations.as_slice(),
        requested_locale,
        Some(default_locale),
    );
    let translation = translation
        .cloned()
        .unwrap_or_else(|| ProductTranslationResponse {
            locale: default_locale.to_string(),
            title: "Untitled product".to_string(),
            handle: String::new(),
            description: None,
            meta_title: None,
            meta_description: None,
        });
    let title = translation
        .meta_title
        .clone()
        .unwrap_or_else(|| translation.title.clone());
    let description = translation
        .meta_description
        .clone()
        .or_else(|| translation.description.clone())
        .or_else(|| summarize_text(translation.title.as_str()));
    let open_graph_images = primary_image.clone().into_iter().collect::<Vec<_>>();
    let canonical_route = product_route(&translation.handle);
    let mut template_fields = SeoTemplateFieldMap::default();
    template_fields.insert("title", title.clone());
    template_fields.insert("description", description.clone().unwrap_or_default());
    template_fields.insert("handle", translation.handle.clone());
    template_fields.insert("locale", effective_locale.clone());
    template_fields.insert("route", canonical_route.clone());
    populate_image_template_fields(&mut template_fields, open_graph_images.as_slice());

    SeoLoadedTargetRecord {
        // INVARIANT: builtin_slug::PRODUCT is a valid compile-time SEO target slug.
        target_kind: SeoTargetSlug::new(builtin_slug::PRODUCT)
            .expect("builtin SEO target slug must stay valid"),
        target_id: product.id,
        requested_locale: Some(requested_locale.to_string()),
        effective_locale: effective_locale.clone(),
        title: title.clone(),
        description: description.clone(),
        canonical_route,
        alternates: product
            .translations
            .iter()
            .map(|item| SeoTargetAlternateRoute {
                locale: item.locale.clone(),
                route: product_route(&item.handle),
            })
            .collect(),
        open_graph: SeoTargetOpenGraphRecord {
            title: Some(title.clone()),
            description: description.clone(),
            kind: Some("product".to_string()),
            site_name: None,
            url: None,
            locale: None,
            images: open_graph_images,
        },
        structured_data: schema::product_with_image(
            translation.title.as_str(),
            translation.description.as_deref(),
            primary_image.as_ref(),
            effective_locale.as_str(),
        ),
        fallback_source: "product".to_string(),
        template_fields,
    }
}

fn authoring_cover(
    projection: &ProductSeoProjection,
    locale: &str,
    default_locale: &str,
) -> Option<SeoTargetImageRecord> {
    let (image, alt, _) = cover_context(projection, locale, default_locale)?;
    SeoTargetImageRecord::from_parts(image.url.clone(), alt, None, None, None)
        .map(|record| record.with_media_asset_id(image.media_id))
}

fn cover_context<'a>(
    projection: &'a ProductSeoProjection,
    locale: &str,
    default_locale: &str,
) -> Option<(&'a ProductImageResponse, Option<String>, String)> {
    let image = projection.images.first()?;
    let (_, effective_locale) =
        resolve_product_translation(&projection.translations, locale, Some(default_locale));
    let alt =
        localized_product_image_alt(image, &effective_locale).or_else(|| image.alt_text.clone());
    Some((image, alt, effective_locale))
}

fn cover_port_context(
    tenant_id: Uuid,
    channel_slug: Option<&str>,
    media_id: Uuid,
    effective_locale: String,
) -> PortContext {
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("rustok-product.seo-cover"),
        effective_locale,
        format!("product-seo-cover:{media_id}"),
    );
    match channel_slug {
        Some(channel) => context.with_channel(channel),
        None => context,
    }
}

async fn resolve_public_cover(
    provider: Option<&MediaPublicImageProvider>,
    context: PortContext,
    media_id: Uuid,
    owner_url: &str,
    alt: Option<String>,
    deadline: Instant,
) -> Option<SeoTargetImageRecord> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.as_millis() == 0 {
        return None;
    }
    let descriptor = resolve_product_image_descriptor(
        provider,
        context.with_deadline(remaining),
        media_id,
        owner_url,
        alt,
    )
    .await?;
    // Do not request a second (generic metadata) read in SEO. This descriptor
    // is already resolved by the Media public-delivery capability.
    SeoTargetImageRecord::from_parts(
        descriptor.url,
        descriptor.alt,
        descriptor.width,
        descriptor.height,
        descriptor.mime_type,
    )
}

async fn load_public_covers<'a, I>(
    runtime: &SeoTargetRuntimeContext,
    projections: I,
    tenant_id: Uuid,
    locale: &str,
    default_locale: &str,
    channel_slug: Option<&str>,
    publication: Option<&rustok_api::SiteLocaleAdmission>,
) -> HashMap<Uuid, SeoTargetImageRecord>
where
    I: IntoIterator<Item = &'a ProductSeoProjection> + Send,
    I::IntoIter: Send,
{
    let provider = runtime.runtime_extensions.get::<MediaPublicImageProvider>();
    let deadline = Instant::now() + COVER_READ_BUDGET;
    let mut pending = projections.into_iter().filter_map(|projection| {
        let (image, alt, locale) = if let Some(policy) = publication {
            let (_, effective) = policy.select_exact(locale, &projection.translations, |item| {
                item.locale.as_str()
            })?;
            let image = projection.images.first()?;
            (image, image.alt_text.clone(), effective)
        } else {
            cover_context(projection, locale, default_locale)?
        };
        Some((projection.id, image, alt, locale))
    });
    let mut jobs = JoinSet::new();
    let mut covers = HashMap::new();
    loop {
        while jobs.len() < COVER_READ_CONCURRENCY && Instant::now() < deadline {
            let Some((id, image, alt, effective_locale)) = pending.next() else {
                break;
            };
            let provider = provider.cloned();
            let media_id = image.media_id;
            let owner_url = image.url.clone();
            let context = cover_port_context(tenant_id, channel_slug, media_id, effective_locale);
            jobs.spawn(async move {
                let image = resolve_public_cover(
                    provider.as_ref(),
                    context,
                    media_id,
                    &owner_url,
                    alt,
                    deadline,
                )
                .await;
                (id, image)
            });
        }
        match timeout_at(deadline, jobs.join_next()).await {
            Ok(Some(Ok((id, Some(image))))) => {
                covers.insert(id, image);
            }
            Ok(Some(Ok((_, None)))) => {}
            Ok(Some(Err(error))) => {
                tracing::debug!(
                    cancelled = error.is_cancelled(),
                    "Product SEO cover lookup did not complete"
                );
            }
            _ => break,
        }
    }
    covers
}

fn localized_product_image_alt(image: &ProductImageResponse, locale: &str) -> Option<String> {
    let requested = rustok_api::normalize_locale_tag(locale).unwrap_or_else(|| locale.to_string());
    image
        .translations
        .iter()
        .find(|translation| {
            rustok_api::normalize_locale_tag(translation.locale.as_str())
                .is_some_and(|normalized| normalized == requested)
        })
        .and_then(|translation| translation.alt_text.clone())
}

fn resolve_product_translation<'a>(
    items: &'a [ProductTranslationResponse],
    requested: &str,
    fallback: Option<&str>,
) -> (Option<&'a ProductTranslationResponse>, String) {
    let candidates =
        rustok_api::build_locale_candidates([Some(requested), fallback, Some("en")], true);
    for candidate in candidates {
        if let Some(item) = items.iter().find(|item| {
            rustok_api::normalize_locale_tag(item.locale.as_str())
                .is_some_and(|locale| locale == candidate)
        }) {
            return (Some(item), candidate);
        }
    }

    let stable_fallback = items
        .iter()
        .min_by(|left, right| left.locale.cmp(&right.locale));
    (
        stable_fallback,
        stable_fallback
            .and_then(|item| rustok_api::normalize_locale_tag(item.locale.as_str()))
            .unwrap_or_else(|| requested.to_string()),
    )
}

/// Encode a saved handle as one query value, including legacy authored punctuation.
fn product_route(handle: &str) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("handle", handle);
    let query = serializer.finish();
    format!("/modules/product?{query}")
}

fn parse_product_route(route: &str) -> AnyResult<Option<String>> {
    let parsed = Url::parse(format!("https://rustok.local{route}").as_str())
        .map_err(SeoTargetError::provider)?;
    let mut segments = parsed
        .path_segments()
        .map(|items| items.filter(|item| !item.is_empty()).collect::<Vec<_>>())
        .unwrap_or_default();

    // Only the three-segment route shape can have a locale prefix. A route
    // word such as "modules" may itself parse as a language tag.
    if segments.len() == 3
        && segments
            .first()
            .and_then(|item| rustok_api::normalize_locale_tag(item))
            .is_some()
    {
        segments.remove(0);
    }

    if segments.as_slice() == ["modules", "product"] {
        return Ok(parsed
            .query_pairs()
            .find(|(key, _)| key == "handle" || key == "slug")
            .map(|(_, value)| value.to_string())
            .filter(|value| !value.trim().is_empty()));
    }

    if segments.len() == 2 && segments[0] == "products" {
        // URL path segments remain percent-encoded; decode exactly once.
        // Unlike query values, a literal plus in a path is not a space.
        if let Ok(handle) = percent_encoding::percent_decode_str(segments[1]).decode_utf8()
            && !handle.trim().is_empty()
        {
            return Ok(Some(handle.into_owned()));
        }
    }

    Ok(None)
}

fn summarize_text(value: &str) -> Option<String> {
    let normalized = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        None
    } else {
        Some(rustok_core::truncate(normalized.as_str(), 180))
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[tokio::test]
    async fn scoped_product_handle_and_batch_read_select_only_configured_owner_candidates() {
        use crate::entities::{product, product_image, product_translation};
        use sea_orm::{ActiveModelTrait, ConnectionTrait, Database, DbBackend, Schema, Set};
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let schema = Schema::new(DbBackend::Sqlite);
        for table in [
            schema.create_table_from_entity(product::Entity),
            schema.create_table_from_entity(product_translation::Entity),
            schema.create_table_from_entity(product_image::Entity),
        ] {
            db.execute(&table).await.unwrap();
        }
        let tenant_id = Uuid::new_v4();
        let (disabled, base, selected) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let now = chrono::Utc::now();
        for (id, locale, handle) in [
            (disabled, "en", "chair"),
            (base, "sr-Latn", "chair"),
            (selected, "fr-CA", "chair"),
        ] {
            product::ActiveModel {
                id: Set(id),
                tenant_id: Set(tenant_id),
                status: Set(product::ProductStatus::Active),
                metadata: Set(serde_json::json!({})),
                revision: Set(1),
                created_at: Set(now.into()),
                updated_at: Set(now.into()),
                published_at: Set(Some(now.into())),
                ..Default::default()
            }
            .insert(&db)
            .await
            .unwrap();
            product_translation::ActiveModel {
                id: Set(Uuid::new_v4()),
                product_id: Set(id),
                tenant_id: Set(tenant_id),
                locale: Set(locale.into()),
                title: Set(locale.into()),
                handle: Set(handle.into()),
                ..Default::default()
            }
            .insert(&db)
            .await
            .unwrap();
        }
        product_translation::ActiveModel {
            id: Set(Uuid::new_v4()),
            product_id: Set(selected),
            tenant_id: Set(tenant_id),
            locale: Set("en".into()),
            title: Set("Disabled alternate".into()),
            handle: Set("only-disabled".into()),
            ..Default::default()
        }
        .insert(&db)
        .await
        .unwrap();
        let tag = |s| rustok_api::RuntimeLocale::new(s).unwrap();
        let scope = rustok_api::ChannelPublicationScope {
            tenant_id,
            channel_id: Uuid::new_v4(),
            slug: "web".into(),
            revision: 1,
        };
        let policy = rustok_api::SiteLocaleAdmission::new(
            ["sr-Latn-RS", "sr-Latn", "fr-CA", "ru"],
            "ru".into(),
        )
        .with_channel_policy(
            scope,
            [(tag("sr-Latn-RS"), tag("fr-CA"))].into_iter().collect(),
        )
        .unwrap();
        let mut runtime = SeoTargetRuntimeContext {
            runtime_extensions: Default::default(),
            publication: None,
            db,
            event_bus: rustok_test_utils::mock_non_durable_event_bus(),
            static_settings_reader: None,
        };
        let provider = ProductSeoTargetProvider;
        let request = SeoTargetRouteResolveRequest {
            tenant_id,
            default_locale: "en",
            locale: "sr-Latn-RS",
            route: "/products/chair",
            channel_slug: Some("web"),
        };
        assert!(
            provider
                .resolve_route(&runtime, request)
                .await
                .unwrap()
                .is_none()
        );
        runtime.publication = Some(policy);
        assert_eq!(
            provider
                .resolve_route(&runtime, request)
                .await
                .unwrap()
                .unwrap()
                .target_id,
            selected
        );
        assert!(
            provider
                .resolve_route(
                    &runtime,
                    SeoTargetRouteResolveRequest {
                        route: "/products/only-disabled",
                        ..request
                    }
                )
                .await
                .unwrap()
                .is_none()
        );
        let ids = [disabled, base, selected];
        let batch = provider
            .load_targets(
                &runtime,
                SeoTargetLoadTargetsRequest {
                    tenant_id,
                    default_locale: "en",
                    locale: "sr-Latn-RS",
                    target_ids: &ids,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: Some("web"),
                },
            )
            .await
            .unwrap();
        assert!(batch[0].1.is_none());
        assert!(batch[1].1.is_none());
        let result = batch[2].1.as_ref().unwrap();
        assert_eq!(result.effective_locale, "fr-CA");
        assert_eq!(result.alternates.len(), 1);
        let one = provider
            .load_target(
                &runtime,
                SeoTargetLoadRequest {
                    tenant_id,
                    default_locale: "en",
                    locale: "sr-Latn-RS",
                    target_id: selected,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: Some("web"),
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(one.canonical_route, result.canonical_route);
        assert_eq!(one.effective_locale, result.effective_locale);
    }

    #[test]
    fn scoped_product_translation_and_image_alt_never_use_unrelated_languages() {
        let scope = rustok_api::ChannelPublicationScope {
            tenant_id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            slug: "web".into(),
            revision: 2,
        };
        let tag = |s| rustok_api::RuntimeLocale::new(s).unwrap();
        let policy = rustok_api::SiteLocaleAdmission::new(
            ["sr-Latn-RS", "sr-Latn", "fr-CA", "ru"],
            "ru".into(),
        )
        .with_channel_policy(
            scope,
            [(tag("sr-Latn-RS"), tag("fr-CA"))].into_iter().collect(),
        )
        .unwrap();
        let translation = |locale: &str, handle: &str| ProductTranslationResponse {
            locale: locale.into(),
            title: handle.into(),
            handle: handle.into(),
            description: None,
            meta_title: None,
            meta_description: None,
        };
        let mut product = ProductSeoProjection {
            id: Uuid::new_v4(),
            status: ProductStatus::Active,
            published_at: Some(chrono::Utc::now()),
            translations: vec![
                translation("en", "disabled"),
                translation("sr-Latn", "base"),
                translation("fr-CA", "configured"),
            ],
            images: vec![ProductImageResponse {
                id: Uuid::new_v4(),
                media_id: Uuid::new_v4(),
                url: "https://example.com/image".into(),
                position: 0,
                alt_text: Some("disabled".into()),
                translations: vec![crate::dto::ProductImageTranslationResponse {
                    locale: "en".into(),
                    alt_text: Some("disabled".into()),
                }],
            }],
        };
        let effective = prepare_product_locale(&mut product, Some(&policy), "sr-Latn-RS").unwrap();
        assert_eq!(effective, "fr-CA");
        assert!(product.images[0].alt_text.is_none());
        let record = map_selected_product_response(&product, "sr-Latn-RS", &effective, "en", None);
        assert_eq!(record.effective_locale, "fr-CA");
        assert_eq!(record.requested_locale.as_deref(), Some("sr-Latn-RS"));
        assert_eq!(record.canonical_route, product_route("configured"));
        assert!(record.alternates.iter().all(|entry| entry.locale != "en"));
        product.translations.retain(|item| item.locale == "sr-Latn");
        assert!(prepare_product_locale(&mut product, Some(&policy), "sr-Latn-RS").is_none());
    }

    #[tokio::test]
    async fn public_cover_omits_legacy_urls_without_media_but_keeps_real_owner_images() {
        let media_id = Uuid::new_v4();
        let context = || cover_port_context(Uuid::new_v4(), Some("retail"), media_id, "fr".into());
        let deadline = || Instant::now() + COVER_READ_BUDGET;
        let legacy_url = format!("/api/v1/media/{media_id}");
        assert!(
            resolve_public_cover(None, context(), media_id, &legacy_url, None, deadline())
                .await
                .is_none()
        );

        let image = resolve_public_cover(
            None,
            context(),
            media_id,
            "https://cdn.example.com/cover.webp",
            Some("Chaise rouge".into()),
            deadline(),
        )
        .await
        .unwrap();
        assert_eq!(image.url, "https://cdn.example.com/cover.webp");
        assert_eq!(image.alt.as_deref(), Some("Chaise rouge"));
        assert_eq!(image.mime_type.as_deref(), Some("image/webp"));
        assert!(image.media_asset_id.is_none());
    }

    #[test]
    fn canonical_and_alternate_product_routes_round_trip_authored_handles() {
        for handle in [
            "chair",
            "Красный чай",
            "café+tea",
            "a&slug=other#tag",
            "100%",
        ] {
            let route = product_route(handle);
            assert_eq!(
                parse_product_route(&route).unwrap().as_deref(),
                Some(handle)
            );
            let localized = format!("/ru{route}");
            assert_eq!(
                parse_product_route(&localized).unwrap().as_deref(),
                Some(handle)
            );
        }
        assert_eq!(product_route("chair"), "/modules/product?handle=chair");
    }

    #[test]
    fn product_path_routes_decode_unicode_and_preserve_literal_plus() {
        for route in ["/products/caf%C3%A9+tea", "/fr/products/caf%C3%A9%2Btea"] {
            assert_eq!(
                parse_product_route(route).unwrap().as_deref(),
                Some("café+tea")
            );
        }
        assert_eq!(
            parse_product_route("/products/100%2520")
                .unwrap()
                .as_deref(),
            Some("100%20")
        );
        assert!(parse_product_route("/products/%FF").unwrap().is_none());
        assert!(parse_product_route("/products").unwrap().is_none());
    }
}

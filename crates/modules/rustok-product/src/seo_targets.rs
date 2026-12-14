use crate::dto::{
    ProductImageResponse, ProductSeoProjection, ProductStatus, ProductTranslationResponse,
};
use async_trait::async_trait;
use rustok_seo_targets::SeoTargetImageRecord;
use rustok_seo_targets::{
    SeoBulkSummaryPage, SeoBulkSummaryRecord, SeoLoadedTargetRecord, SeoRouteMatchRecord,
    SeoSitemapCandidateRecord, SeoTargetAlternateRoute, SeoTargetBulkPageRequest,
    SeoTargetCapabilities, SeoTargetError, SeoTargetLoadRequest, SeoTargetLoadScope,
    SeoTargetLoadTargetsRequest, SeoTargetOpenGraphRecord, SeoTargetProvider,
    SeoTargetResult as AnyResult, SeoTargetRouteResolveRequest, SeoTargetRuntimeContext,
    SeoTargetSitemapRequest, SeoTargetSlug, SeoTemplateFieldMap, builtin_slug,
    populate_image_template_fields, schema,
};
use url::Url;
use uuid::Uuid;

use std::collections::{HashMap, HashSet};

use crate::CatalogService;

const BULK_FETCH_SIZE: u64 = 48;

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
        let Some(product) = product else {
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

        Ok(Some(map_product_response(
            &product,
            request.locale,
            request.default_locale,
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
        let mut by_id = projections
            .into_iter()
            .map(|projection| (projection.id, projection))
            .collect::<HashMap<_, _>>();
        let mut records = Vec::with_capacity(request.target_ids.len());
        for target_id in request.target_ids.iter().copied() {
            let Some(projection) = by_id.remove(&target_id) else {
                records.push((target_id, None));
                continue;
            };
            if matches!(request.scope, SeoTargetLoadScope::PublicRoute)
                && (projection.status != ProductStatus::Active
                    || projection.published_at.is_none()
                    || visible_public_ids
                        .as_ref()
                        .is_none_or(|visible| !visible.contains(&target_id)))
            {
                records.push((target_id, None));
                continue;
            }
            records.push((
                target_id,
                Some(map_product_response(
                    &projection,
                    request.locale,
                    request.default_locale,
                )),
            ));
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
        let service = CatalogService::new(runtime.db.clone(), runtime.event_bus.clone());
        let mut after: Option<Uuid> = None;
        let mut candidates = Vec::new();

        loop {
            // Sitemap scope is the channel-less public scope, the same base filters
            // as the storefront list, walked by id instead of offset.
            let (product_ids, next_after) = service
                .scan_published_product_ids(request.tenant_id, None, after, BULK_FETCH_SIZE)
                .await
                .map_err(SeoTargetError::provider)?;
            let projections = service
                .get_product_seo_projections(
                    request.tenant_id,
                    &product_ids,
                    request.default_locale,
                    request.default_locale,
                )
                .await
                .map_err(SeoTargetError::provider)?;
            let mut by_id = projections
                .into_iter()
                .map(|projection| (projection.id, projection))
                .collect::<HashMap<_, _>>();
            for product_id in product_ids {
                if let Some(projection) = by_id.remove(&product_id) {
                    candidates.push(product_sitemap_candidate_from_projection(
                        &projection,
                        request.default_locale,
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

fn product_summary_from_projection(
    projection: &ProductSeoProjection,
    locale: &str,
    default_locale: &str,
) -> SeoBulkSummaryRecord {
    let mapped = map_product_response(projection, locale, default_locale);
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
) -> SeoSitemapCandidateRecord {
    let mapped = map_product_response(projection, default_locale, default_locale);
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
    let primary_image =
        resolve_primary_product_image(product.images.as_slice(), effective_locale.as_str());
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

fn resolve_primary_product_image(
    images: &[ProductImageResponse],
    locale: &str,
) -> Option<SeoTargetImageRecord> {
    let image = images.first()?;
    let alt = localized_product_image_alt(image, locale).or_else(|| image.alt_text.clone());
    SeoTargetImageRecord::from_parts(image.url.clone(), alt, None, None, None)
        .map(|record| record.with_media_asset_id(image.media_id))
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

    #[test]
    fn canonical_and_alternate_product_routes_round_trip_authored_handles() {
        for handle in ["chair", "Красный чай", "café+tea", "a&slug=other#tag", "100%"] {
            let route = product_route(handle);
            assert_eq!(parse_product_route(&route).unwrap().as_deref(), Some(handle));
            let localized = format!("/ru{route}");
            assert_eq!(parse_product_route(&localized).unwrap().as_deref(), Some(handle));
        }
        assert_eq!(product_route("chair"), "/modules/product?handle=chair");
    }

    #[test]
    fn product_path_routes_decode_unicode_and_preserve_literal_plus() {
        for route in [
            "/products/caf%C3%A9+tea",
            "/fr/products/caf%C3%A9%2Btea",
        ] {
            assert_eq!(parse_product_route(route).unwrap().as_deref(), Some("café+tea"));
        }
        assert_eq!(parse_product_route("/products/100%2520").unwrap().as_deref(), Some("100%20"));
        assert!(parse_product_route("/products/%FF").unwrap().is_none());
        assert!(parse_product_route("/products").unwrap().is_none());
    }
}

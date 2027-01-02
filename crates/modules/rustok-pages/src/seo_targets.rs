use crate::PageStatus;
use async_trait::async_trait;
use rustok_core::SecurityContext;
use rustok_seo_targets::SeoTargetImageRecord;
use rustok_seo_targets::{
    SeoBulkSummaryPage, SeoBulkSummaryRecord, SeoLoadedTargetRecord, SeoRouteMatchRecord,
    SeoSitemapCandidateRecord, SeoTargetAlternateRoute, SeoTargetBulkPageRequest,
    SeoTargetCapabilities, SeoTargetError, SeoTargetLoadRequest, SeoTargetLoadScope,
    SeoTargetOpenGraphRecord, SeoTargetProvider, SeoTargetResult as AnyResult,
    SeoTargetRouteResolveRequest, SeoTargetRuntimeContext, SeoTargetSitemapRequest, SeoTargetSlug,
    SeoTemplateFieldMap, builtin_slug, populate_image_template_fields, schema,
};

use crate::search_projection::strip_html_tags;
use crate::services::page::{PageSeoMetadata, page_route_path};
use crate::{PageBuilderArtifactService, PageService, PageTranslationResponse};

const BULK_FETCH_SIZE: u64 = 48;

#[derive(Clone, Default)]
pub struct PagesSeoTargetProvider;

#[async_trait]
impl SeoTargetProvider for PagesSeoTargetProvider {
    fn slug(&self) -> SeoTargetSlug {
        // INVARIANT: `builtin_slug::PAGE` is a compile-time constant satisfying SeoTargetSlug requirements.
        SeoTargetSlug::new(builtin_slug::PAGE).expect("builtin SEO target slug must stay valid")
    }

    fn display_name(&self) -> &'static str {
        "Page"
    }

    fn owner_module_slug(&self) -> &'static str {
        "pages"
    }

    fn capabilities(&self) -> SeoTargetCapabilities {
        SeoTargetCapabilities::new(true, true, true, true)
    }

    async fn load_target(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
    ) -> AnyResult<Option<SeoLoadedTargetRecord>> {
        let publication = if matches!(request.scope, SeoTargetLoadScope::PublicRoute) {
            match publication_for_route(
                runtime,
                request.tenant_id,
                request.channel_slug,
                request.locale,
            )? {
                RoutePublication::Independent => None,
                RoutePublication::Selected(policy) => Some(policy),
                RoutePublication::Unavailable => return Ok(None),
            }
        } else {
            None
        };
        let mut service = PageService::new(runtime.db.clone(), runtime.event_bus.clone());
        if let Some(policy) = &publication {
            service = service.with_publication_locales(policy);
        }
        let page = service
            .seo_metadata_by_id(
                request.tenant_id,
                request.target_id,
                request.locale,
                publication
                    .as_ref()
                    .map_or(request.default_locale, |policy| policy.default_locale()),
            )
            .await
            .map_err(SeoTargetError::provider)?;
        let Some(page) = page else {
            return Ok(None);
        };

        if matches!(request.scope, SeoTargetLoadScope::PublicRoute)
            && (page.status != PageStatus::Published
                || !channel_visible(page.channel_slugs.as_slice(), request.channel_slug))
        {
            return Ok(None);
        }

        let (effective_locale, translation) = match request.scope {
            SeoTargetLoadScope::PublicRoute => {
                // Inbound route resolution considers only requested, tenant and
                // platform candidates. Do not invent a URL from an unrelated locale.
                let Some(translation) = page.translation.as_ref() else {
                    return Ok(None);
                };
                (page.effective_locale.as_str(), Some(translation))
            }
            SeoTargetLoadScope::Authoring => authoring_seo_translation(&page),
        };

        let mut artifacts = PageBuilderArtifactService::new(runtime.db.clone());
        if let Some(policy) = &publication {
            artifacts = artifacts.with_publication_locales(Some(policy));
        }
        let channel = landing_channel(request.scope, &page.channel_slugs, request.channel_slug);
        let (landing, bound_locales) = match request.scope {
            SeoTargetLoadScope::PublicRoute => {
                let Some(projection) = artifacts
                    .load_seo_route_landing(
                        request.tenant_id,
                        page.id,
                        effective_locale,
                        publication
                            .as_ref()
                            .map_or(request.default_locale, |policy| policy.default_locale()),
                        channel,
                        &translated_locales(&page),
                    )
                    .await
                    .map_err(SeoTargetError::provider)?
                else {
                    return Ok(None);
                };
                (projection.primary, Some(projection.bound_locales))
            }
            SeoTargetLoadScope::Authoring => {
                let landing = artifacts
                    .load_public_bound_artifact_with_fallback(
                        request.tenant_id,
                        page.id,
                        effective_locale,
                        Some(request.default_locale),
                        channel,
                    )
                    .await
                    .map_err(SeoTargetError::provider)?;
                (landing, None)
            }
        };
        let mut record = map_page_metadata(
            &page,
            effective_locale,
            translation,
            landing.as_ref().map(|landing| landing.body_html.as_str()),
        );
        if let Some(bound_locales) = bound_locales {
            record
                .alternates
                .retain(|alternate| bound_locales.contains(&alternate.locale));
        }
        Ok(Some(record))
    }

    async fn resolve_route(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetRouteResolveRequest<'_>,
    ) -> AnyResult<Option<SeoRouteMatchRecord>> {
        let Some(slug) = parse_page_route(request.route) else {
            return Ok(None);
        };
        let publication = match publication_for_route(
            runtime,
            request.tenant_id,
            request.channel_slug,
            request.locale,
        )? {
            RoutePublication::Independent => None,
            RoutePublication::Selected(policy) => Some(policy),
            RoutePublication::Unavailable => return Ok(None),
        };
        let mut service = PageService::new(runtime.db.clone(), runtime.event_bus.clone());
        if let Some(policy) = &publication {
            service = service.with_publication_locales(policy);
        }
        let page = service
            .get_public_by_slug_with_locale_fallback(
                request.tenant_id,
                SecurityContext::public_read(),
                request.locale,
                slug.as_str(),
                Some(
                    publication
                        .as_ref()
                        .map_or(request.default_locale, |policy| policy.default_locale()),
                ),
                request.channel_slug,
            )
            .await
            .map_err(SeoTargetError::provider)?;

        Ok(page.map(|page| SeoRouteMatchRecord {
            target_kind: self.slug(),
            target_id: page.id,
        }))
    }

    async fn list_bulk_summaries_page(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetBulkPageRequest<'_>,
    ) -> AnyResult<SeoBulkSummaryPage> {
        let service = PageService::new(runtime.db.clone(), runtime.event_bus.clone());
        let (items, next_cursor) = service
            .scan_published_pages(
                request.tenant_id,
                request.locale,
                request.default_locale,
                request.after,
                request.limit,
            )
            .await
            .map_err(SeoTargetError::provider)?;

        let summaries = items
            .iter()
            .map(|page| {
                let (effective_locale, translation) = authoring_seo_translation(page);
                SeoBulkSummaryRecord {
                    target_kind: self.slug(),
                    target_id: page.id,
                    label: seo_title(translation),
                    route: page_route_for_slug(
                        effective_locale,
                        translation.and_then(|item| item.slug.as_deref()),
                    ),
                    effective_locale: effective_locale.to_owned(),
                }
            })
            .collect();
        Ok(SeoBulkSummaryPage {
            items: summaries,
            next_cursor,
        })
    }

    async fn sitemap_candidates(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetSitemapRequest<'_>,
    ) -> AnyResult<Vec<SeoSitemapCandidateRecord>> {
        request.validate_runtime(runtime)?;
        let service = PageService::new(runtime.db.clone(), runtime.event_bus.clone());
        let mut after: Option<String> = None;
        let mut candidates = Vec::new();

        loop {
            let (items, next_cursor) = if request.publication().is_some() {
                service
                    .scan_published_pages(
                        request.tenant_id(),
                        request.default_locale(),
                        request.default_locale(),
                        after.as_deref(),
                        BULK_FETCH_SIZE,
                    )
                    .await
            } else {
                service
                    .scan_public_published_pages(
                        request.tenant_id(),
                        request.default_locale(),
                        after.as_deref(),
                        BULK_FETCH_SIZE,
                    )
                    .await
            }
            .map_err(SeoTargetError::provider)?;
            if request.publication().is_some() {
                let ids = items.iter().map(|item| item.id).collect::<Vec<_>>();
                candidates.extend(request.materialize_selected(self, runtime, &ids).await?);
                match next_cursor {
                    Some(cursor) => {
                        after = Some(cursor);
                        continue;
                    }
                    None => break,
                }
            }

            for item in items {
                if let Some(candidate) = load_page_sitemap_candidate(
                    runtime,
                    request.tenant_id(),
                    request.default_locale(),
                    &item,
                )
                .await?
                {
                    candidates.push(candidate);
                }
            }

            match next_cursor {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }

        Ok(candidates)
    }
}

enum RoutePublication {
    Independent,
    Selected(crate::PagePublicationLocales),
    Unavailable,
}

fn publication_for_route(
    runtime: &SeoTargetRuntimeContext,
    tenant_id: uuid::Uuid,
    channel_slug: Option<&str>,
    locale: &str,
) -> AnyResult<RoutePublication> {
    match runtime.route_publication(tenant_id, channel_slug, locale) {
        rustok_seo_targets::SeoRoutePublication::Independent => Ok(RoutePublication::Independent),
        rustok_seo_targets::SeoRoutePublication::Selected(admission) => {
            let slug = admission
                .channel_scope()
                .map(|scope| scope.slug.as_str())
                .ok_or_else(|| SeoTargetError::provider("missing selected publication scope"))?;
            crate::PagePublicationLocales::from_delivery_admission(
                tenant_id, slug, admission, locale,
            )
            .map(RoutePublication::Selected)
            .map_err(SeoTargetError::provider)
        }
        rustok_seo_targets::SeoRoutePublication::Unavailable => Ok(RoutePublication::Unavailable),
    }
}

async fn load_page_sitemap_candidate(
    runtime: &SeoTargetRuntimeContext,
    tenant_id: uuid::Uuid,
    default_locale: &str,
    page: &PageSeoMetadata,
) -> AnyResult<Option<SeoSitemapCandidateRecord>> {
    // A sitemap is not a request in the tenant default locale. Try the default
    // and platform locales first, then other translations of this page.
    let landing = PageBuilderArtifactService::new(runtime.db.clone())
        .load_sitemap_bound_artifact(
            tenant_id,
            page.id,
            default_locale,
            &translated_locales(page),
        )
        .await
        .map_err(SeoTargetError::provider)?;
    let Some((landing, bound_locales)) = landing else {
        return Ok(None);
    };
    let Some(translation) = page
        .translations
        .iter()
        .find(|item| item.locale == landing.locale)
    else {
        return Ok(None);
    };
    let mapped = map_page_metadata(
        page,
        &landing.locale,
        Some(translation),
        Some(&landing.body_html),
    );
    Ok(Some(SeoSitemapCandidateRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        locale: mapped.effective_locale,
        route: mapped.canonical_route,
        images: mapped.open_graph.images,
        alternates: mapped
            .alternates
            .into_iter()
            .filter(|alternate| bound_locales.contains(&alternate.locale))
            .collect(),
    }))
}

/// Channel on which the landing of a page is read for an SEO record.
///
/// A public route reads on the request channel: the record describes what that visitor gets.
/// An authoring view is not a storefront and carries no channel, while the artifact owner
/// admits a channel-restricted page only on one of its channels. The landing is the same on
/// every channel that admits the page, so an authoring view reads it on the request channel
/// when that channel admits the page and on the first channel of the page otherwise.
fn landing_channel<'a>(
    scope: SeoTargetLoadScope,
    page_channel_slugs: &'a [String],
    request_channel: Option<&'a str>,
) -> Option<&'a str> {
    match scope {
        SeoTargetLoadScope::PublicRoute => request_channel,
        SeoTargetLoadScope::Authoring => {
            if channel_visible(page_channel_slugs, request_channel) {
                request_channel
            } else {
                page_channel_slugs.first().map(String::as_str)
            }
        }
    }
}

fn translated_locales(page: &PageSeoMetadata) -> Vec<String> {
    let mut locales: Vec<_> = page
        .translations
        .iter()
        .map(|item| item.locale.clone())
        .collect();
    locales.sort_unstable();
    locales.dedup();
    locales
}

/// Keep a page discoverable in the SEO editor even when the editor's locale
/// has no translation. The last fallback is deterministic and retains its
/// own locale, so the operator opens a real address.
fn authoring_seo_translation(page: &PageSeoMetadata) -> (&str, Option<&PageTranslationResponse>) {
    if let Some(translation) = page.translation.as_ref() {
        (page.effective_locale.as_str(), Some(translation))
    } else if let Some(translation) = page
        .translations
        .iter()
        .min_by_key(|item| item.locale.as_str())
    {
        (translation.locale.as_str(), Some(translation))
    } else {
        (page.effective_locale.as_str(), None)
    }
}

fn seo_title(translation: Option<&PageTranslationResponse>) -> String {
    translation
        .and_then(|item| item.meta_title.as_ref().or(item.title.as_ref()))
        .cloned()
        .unwrap_or_else(|| "Untitled page".to_string())
}

/// Build the SEO record using metadata and, for content-derived values, the published landing.
fn map_page_metadata(
    page: &PageSeoMetadata,
    effective_locale: &str,
    translation: Option<&PageTranslationResponse>,
    landing_markup: Option<&str>,
) -> SeoLoadedTargetRecord {
    let title = seo_title(translation);
    let description = translation
        .and_then(|item| item.meta_description.clone())
        .or_else(|| {
            landing_markup.and_then(|markup| summarize_text(strip_html_tags(markup).as_str()))
        })
        .or_else(|| {
            translation
                .and_then(|item| item.title.as_deref())
                .and_then(summarize_text)
        })
        .or_else(|| translation.is_none().then(|| title.clone()));
    let primary_image =
        landing_markup.and_then(|markup| landing_primary_image(markup, title.as_str()));
    let open_graph_images = primary_image.clone().into_iter().collect::<Vec<_>>();
    let slug = translation.and_then(|item| item.slug.as_deref());
    let canonical_route = page_route_for_slug(effective_locale, slug);
    let structured_name = translation
        .and_then(|item| item.title.as_deref())
        .unwrap_or(&title);
    let mut template_fields = SeoTemplateFieldMap::default();
    template_fields.insert("title", title.clone());
    template_fields.insert("description", description.clone().unwrap_or_default());
    template_fields.insert("locale", effective_locale.to_string());
    template_fields.insert("route", canonical_route.clone());
    if let Some(slug) = slug {
        template_fields.insert("slug", slug);
    }
    populate_image_template_fields(&mut template_fields, open_graph_images.as_slice());

    // INVARIANT: `builtin_slug::PAGE` is a compile-time constant satisfying SeoTargetSlug requirements.
    let target_kind =
        SeoTargetSlug::new(builtin_slug::PAGE).expect("builtin SEO target slug must stay valid");

    SeoLoadedTargetRecord {
        target_kind,
        target_id: page.id,
        requested_locale: Some(page.requested_locale.clone()),
        effective_locale: effective_locale.to_string(),
        title: title.clone(),
        description: description.clone(),
        canonical_route: canonical_route.clone(),
        alternates: page
            .translations
            .iter()
            .filter_map(|item| {
                item.slug.as_ref().map(|slug| SeoTargetAlternateRoute {
                    locale: item.locale.clone(),
                    route: page_route_for_slug(&item.locale, Some(slug.as_str())),
                })
            })
            .collect(),
        open_graph: SeoTargetOpenGraphRecord {
            title: Some(title.clone()),
            description: description.clone(),
            kind: Some("website".to_string()),
            site_name: None,
            url: None,
            locale: Some(effective_locale.to_string()),
            images: open_graph_images,
        },
        structured_data: schema::web_page_with_image(
            structured_name,
            description.as_deref(),
            primary_image.as_ref(),
            effective_locale,
        ),
        fallback_source: "pages".to_string(),
        template_fields,
    }
}

fn landing_primary_image(markup: &str, fallback_alt: &str) -> Option<SeoTargetImageRecord> {
    let (url, alt) = first_image_in_markup(markup)?;
    let alt =
        normalize_image_text(alt).or_else(|| normalize_image_text(Some(fallback_alt.to_string())));
    SeoTargetImageRecord::from_parts(url, alt, None, None, None)
}

/// First `<img>` of published landing markup: its `src` and, when present, its `alt`.
///
/// The markup is the stored landing body, which the artifact owner wrote with escaped text and
/// quoted attribute values. The scan is quote-aware and reads tags only; anything it cannot
/// read as a complete tag ends the scan without a result, so malformed markup yields no image
/// rather than a guessed one. `data:` sources are skipped: they are not shareable image URLs.
fn first_image_in_markup(markup: &str) -> Option<(String, Option<String>)> {
    let bytes = markup.as_bytes();
    let mut cursor = 0;
    while let Some(offset) = markup[cursor..].find('<') {
        let start = cursor + offset + 1;
        if markup[start..].starts_with("!--") {
            cursor = start + markup[start..].find("-->")? + 3;
            continue;
        }
        if !bytes.get(start).is_some_and(u8::is_ascii_alphabetic) {
            cursor = start;
            continue;
        }
        let name_end = start
            + markup[start..]
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-'))
                .unwrap_or(markup.len() - start);
        let is_image = markup[start..name_end].eq_ignore_ascii_case("img");
        let (attributes, tag_end) = read_tag_attributes(markup, name_end)?;
        cursor = tag_end;
        if !is_image {
            continue;
        }
        let value_of = |wanted: &str| {
            attributes
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| decode_attribute_value(value).trim().to_string())
                .filter(|value| !value.is_empty())
        };
        if let Some(src) = value_of("src")
            && !src
                .get(..5)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
        {
            return Some((src, value_of("alt")));
        }
    }
    None
}

/// Reads the attributes of one start tag, beginning right after the tag name. Returns the
/// attributes and the offset just past the closing `>`, or `None` for an unterminated tag.
fn read_tag_attributes(markup: &str, mut cursor: usize) -> Option<(Vec<(&str, &str)>, usize)> {
    let bytes = markup.as_bytes();
    let mut attributes = Vec::new();
    loop {
        while bytes
            .get(cursor)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'/')
        {
            cursor += 1;
        }
        if *bytes.get(cursor)? == b'>' {
            return Some((attributes, cursor + 1));
        }
        let name_start = cursor;
        while bytes
            .get(cursor)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'=' | b'>' | b'/'))
        {
            cursor += 1;
        }
        let name = &markup[name_start..cursor];
        if name.is_empty() {
            // A stray `=`: not an attribute this scan understands.
            return None;
        }
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            attributes.push((name, ""));
            continue;
        }
        cursor += 1;
        while bytes.get(cursor).is_some_and(u8::is_ascii_whitespace) {
            cursor += 1;
        }
        let value = match *bytes.get(cursor)? {
            quote @ (b'"' | b'\'') => {
                let value_start = cursor + 1;
                let length = markup[value_start..].find(quote as char)?;
                cursor = value_start + length + 1;
                &markup[value_start..value_start + length]
            }
            _ => {
                let value_start = cursor;
                while bytes
                    .get(cursor)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    cursor += 1;
                }
                &markup[value_start..cursor]
            }
        };
        attributes.push((name, value));
    }
}

fn decode_attribute_value(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&amp;", "&")
}

fn normalize_image_text(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn page_route_for_slug(locale: &str, slug: Option<&str>) -> String {
    match slug.filter(|value| !value.trim().is_empty()) {
        Some(slug) => page_route_path(locale, slug),
        None => format!("/{locale}/modules/pages"),
    }
}

fn parse_page_route(route: &str) -> Option<String> {
    // Match the supplied path, not a URL parser's normalized interpretation of
    // it. Empty interior segments and dot segments are not storefront routes.
    let route = route.split('#').next()?;
    let (path, query) = route.split_once('?').unwrap_or((route, ""));
    let path = path.strip_prefix('/')?;
    if path.contains('\\') || path.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    let path = path.strip_suffix('/').unwrap_or(path);
    let segments: Vec<_> = path.splitn(4, '/').collect();
    let locale_prefix = |locale: &str| rustok_api::normalize_locale_tag(locale).is_some();
    match segments.as_slice() {
        ["modules", "pages"] => parse_page_query_slug(query),
        [locale, "modules", "pages"] if locale_prefix(locale) => parse_page_query_slug(query),
        ["pages", slug] => decode_page_path_slug(slug),
        [locale, "pages", slug] if locale_prefix(locale) => decode_page_path_slug(slug),
        _ => None,
    }
}

fn parse_page_query_slug(query: &str) -> Option<String> {
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == "slug")
        .map(|(_, slug)| slug.into_owned())
        .filter(|slug| !slug.trim().is_empty())
}

fn decode_page_path_slug(slug: &str) -> Option<String> {
    // A Next.js slug is a path segment: '+' is literal, unlike in a form query.
    let Ok(slug) = percent_encoding::percent_decode_str(slug).decode_utf8() else {
        return None;
    };
    let slug = slug.trim();
    (!matches!(slug, "" | "." | "..")).then(|| slug.to_owned())
}

fn channel_visible(channel_slugs: &[String], requested_channel: Option<&str>) -> bool {
    if channel_slugs.is_empty() {
        return true;
    }
    let Some(requested_channel) = normalize_channel_slug(requested_channel) else {
        return false;
    };
    channel_slugs
        .iter()
        .any(|slug| normalize_channel_slug(Some(slug.as_str())) == Some(requested_channel.clone()))
}

fn normalize_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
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
    use super::{page_route_for_slug, parse_page_route};

    #[test]
    fn seo_routes_encode_unicode_slugs_and_parse_them_back_once() {
        let path = page_route_for_slug("ru", Some("о-нас"));
        assert_eq!(path, "/ru/modules/pages?slug=%D0%BE-%D0%BD%D0%B0%D1%81");
        assert_eq!(parse_page_route(&path).as_deref(), Some("о-нас"));
    }

    #[test]
    fn next_path_decodes_the_slug_as_a_path_segment_once() {
        for (path, expected) in [
            ("/ru/pages/%D0%BE-%D0%BD%D0%B0%D1%81", Some("о-нас")),
            ("/pages/a+b%2520", Some("a+b%20")),
            ("/pages/%FF", None),
        ] {
            assert_eq!(parse_page_route(path).as_deref(), expected);
        }
    }

    #[test]
    fn only_real_storefront_path_shapes_select_a_page() {
        for route in [
            "/fr/modules/pages/?view=list&slug=bonjour#intro",
            "/modules/pages?slug=bonjour",
            "/fr/pages/bonjour/",
            "/pages/bonjour?ref=menu",
        ] {
            assert_eq!(
                parse_page_route(route).as_deref(),
                Some("bonjour"),
                "{route}"
            );
        }
        for route in [
            "/fr//modules/pages?slug=bonjour",
            "/fr/elsewhere/../pages/bonjour",
            "/fr/pages/bonjour/extra",
            "/fr/pages/bonjour//",
            "/fr/pages/",
            "/fr/pages/%2e",
            "fr.example/pages/bonjour",
            "//fr/pages/bonjour",
        ] {
            assert_eq!(parse_page_route(route), None, "{route}");
        }
    }

    #[test]
    fn canonical_path_encodes_query_separators_instead_of_adding_parameters() {
        let path = page_route_for_slug("pt-br", Some("sobre nós/ç?x=y"));
        assert_eq!(
            path,
            "/pt-br/modules/pages?slug=sobre+n%C3%B3s%2F%C3%A7%3Fx%3Dy"
        );
        assert_eq!(parse_page_route(&path).as_deref(), Some("sobre nós/ç?x=y"));
    }
}

#[cfg(test)]
mod landing_markup_tests {
    use rustok_seo_targets::SeoTargetLoadScope;

    use super::{
        first_image_in_markup, landing_channel, landing_primary_image, strip_html_tags,
        summarize_text,
    };

    fn image(src: &str, alt: Option<&str>) -> Option<(String, Option<String>)> {
        Some((src.to_string(), alt.map(str::to_string)))
    }

    #[test]
    fn finds_the_first_image_with_its_alt_text() {
        let markup = r#"<section class="hero"><h1>Hi</h1><img class="a" src="/img/hero.webp" alt="Hero &amp; more"><img src="/img/second.png"></section>"#;
        assert_eq!(
            first_image_in_markup(markup),
            image("/img/hero.webp", Some("Hero & more"))
        );
    }

    #[test]
    fn reads_single_quoted_unquoted_and_self_closing_tags() {
        assert_eq!(
            first_image_in_markup("<IMG SRC='/a.png' ALT='A'/>"),
            image("/a.png", Some("A"))
        );
        assert_eq!(
            first_image_in_markup("<img src=/b.png>"),
            image("/b.png", None)
        );
        assert_eq!(
            first_image_in_markup("<img alt = \"B\" src = \"/c.png\" />"),
            image("/c.png", Some("B"))
        );
    }

    #[test]
    fn a_tag_closing_character_inside_a_quoted_value_does_not_end_the_tag() {
        let markup = r#"<a title="a > b" href="/x">x</a><img alt="1 > 0" src="/d.png">"#;
        assert_eq!(
            first_image_in_markup(markup),
            image("/d.png", Some("1 > 0"))
        );
    }

    #[test]
    fn markup_shown_as_text_or_inside_an_attribute_is_not_an_image() {
        assert_eq!(
            first_image_in_markup("<p>&lt;img src=&quot;/text.png&quot;&gt;</p>"),
            None
        );
        assert_eq!(
            first_image_in_markup(r#"<p title="<img src='/attr.png'>">x</p>"#),
            None
        );
        assert_eq!(
            first_image_in_markup("<!-- <img src=\"/comment.png\"> --><p>x</p>"),
            None
        );
        assert_eq!(first_image_in_markup("<imgx src=\"/other.png\">"), None);
        assert_eq!(first_image_in_markup("<picture-img src=\"/o.png\">"), None);
    }

    #[test]
    fn images_without_a_shareable_source_are_skipped() {
        let markup = r#"<img alt="none"><img src="  "><img src="data:image/png;base64,AAAA"><img src="https://cdn.example.com/e.png">"#;
        assert_eq!(
            first_image_in_markup(markup),
            image("https://cdn.example.com/e.png", None)
        );
        assert_eq!(
            first_image_in_markup("<img src=\"DATA:image/png,x\">"),
            None
        );
    }

    #[test]
    fn incomplete_markup_yields_no_image() {
        assert_eq!(first_image_in_markup("<img src=\"/f.png"), None);
        assert_eq!(first_image_in_markup("<img src=\"/f.png\""), None);
        assert_eq!(first_image_in_markup("<p class=\"a\"><img"), None);
        assert_eq!(
            first_image_in_markup("<!-- open <img src=\"/g.png\">"),
            None
        );
        assert_eq!(first_image_in_markup("<p =x><img src=\"/h.png\">"), None);
        assert_eq!(first_image_in_markup(""), None);
        assert_eq!(first_image_in_markup("a < b and 2 > 1"), None);
        assert_eq!(first_image_in_markup("trailing <"), None);
    }

    #[test]
    fn non_ascii_text_around_tags_is_handled() {
        assert_eq!(
            first_image_in_markup("<p>Привет — мир</p><img src=\"/й.png\" alt=\"Фото\">"),
            image("/й.png", Some("Фото"))
        );
    }

    #[test]
    fn an_authoring_view_reads_the_landing_on_a_channel_that_admits_the_page() {
        let restricted = vec!["web".to_string(), "mobile".to_string()];
        let unrestricted: Vec<String> = Vec::new();

        // The SEO editor passes no channel: a restricted page is read on its first channel.
        assert_eq!(
            landing_channel(SeoTargetLoadScope::Authoring, &restricted, None),
            Some("web")
        );
        assert_eq!(
            landing_channel(SeoTargetLoadScope::Authoring, &restricted, Some("pos")),
            Some("web")
        );
        // A request channel that admits the page is kept.
        assert_eq!(
            landing_channel(SeoTargetLoadScope::Authoring, &restricted, Some("mobile")),
            Some("mobile")
        );
        assert_eq!(
            landing_channel(SeoTargetLoadScope::Authoring, &unrestricted, None),
            None
        );
        assert_eq!(
            landing_channel(SeoTargetLoadScope::Authoring, &unrestricted, Some("pos")),
            Some("pos")
        );
    }

    #[test]
    fn a_public_route_reads_the_landing_on_the_request_channel_only() {
        let restricted = vec!["web".to_string()];

        for request_channel in [None, Some("web"), Some("pos")] {
            assert_eq!(
                landing_channel(
                    SeoTargetLoadScope::PublicRoute,
                    &restricted,
                    request_channel
                ),
                request_channel
            );
        }
    }

    #[test]
    fn primary_image_falls_back_to_the_page_title_for_alt_text() {
        let with_alt =
            landing_primary_image("<img src=\"/a.png\" alt=\"Team\">", "About").expect("image");
        assert_eq!(with_alt.url, "/a.png");
        assert_eq!(with_alt.alt.as_deref(), Some("Team"));

        let without_alt = landing_primary_image("<img src=\"/a.png\">", "About").expect("image");
        assert_eq!(without_alt.alt.as_deref(), Some("About"));

        assert!(landing_primary_image("<p>No image</p>", "About").is_none());
    }

    /// The fallback description is the visible text of the landing, never its markup.
    #[test]
    fn description_text_is_the_visible_text_of_the_landing() {
        let markup = "<section><h1>About us</h1><p>We build &amp; ship.</p></section>";
        assert_eq!(
            summarize_text(strip_html_tags(markup).as_str()).as_deref(),
            Some("About us We build & ship.")
        );
        assert_eq!(
            summarize_text(strip_html_tags("<div></div>").as_str()),
            None
        );
    }
}

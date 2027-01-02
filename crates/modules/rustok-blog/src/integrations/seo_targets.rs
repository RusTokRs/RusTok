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
use url::Url;
use uuid::Uuid;

use crate::dto::PublishedSeoPost;
use crate::{BlogError, PostResponse, PostService, canonical_post_route};

const BULK_FETCH_SIZE: u32 = 48;

/// Hard ceiling of one `sitemap_candidates` call.
///
/// The SEO port returns the whole candidate list as a `Vec`, so a tenant with a
/// very large published corpus would otherwise pin an unbounded amount of
/// memory in this process. The scan is keyset-paged, so stopping at the ceiling
/// is cheap; it is deliberately below the 50k-URL sitemap-file limit, and a
/// truncation is logged as a warning because only a streaming port (or a
/// sitemap splitter in `rustok-seo`) can carry a larger corpus.
const MAX_SITEMAP_CANDIDATES: usize = 20_000;

/// The one Blog SEO target slug, built from the canonical constant.
///
/// The SEO slug grammar is the owner's, so a drifted constant is reported as an error
/// on the request path that needed it — never as a panic.
fn blog_target_slug() -> AnyResult<SeoTargetSlug> {
    SeoTargetSlug::new(builtin_slug::BLOG_POST).map_err(SeoTargetError::Slug)
}

#[derive(Clone, Default)]
pub struct BlogSeoTargetProvider;

#[async_trait]
impl SeoTargetProvider for BlogSeoTargetProvider {
    fn slug(&self) -> SeoTargetSlug {
        // `SeoTargetProvider::slug` is infallible, so this method cannot report a
        // drifted constant; every fallible Blog path builds the slug through
        // `blog_target_slug` and returns the error instead.
        // INVARIANT: `builtin_slug::BLOG_POST` is validated by
        // `builtin_seo_slug_constants_satisfy_the_owner_grammar`.
        SeoTargetSlug::new(builtin_slug::BLOG_POST)
            .expect("builtin SEO target slug must stay valid")
    }

    fn display_name(&self) -> &'static str {
        "Blog post"
    }

    fn owner_module_slug(&self) -> &'static str {
        "blog"
    }

    fn capabilities(&self) -> SeoTargetCapabilities {
        SeoTargetCapabilities::new(true, true, true, true)
    }

    async fn load_target(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
    ) -> AnyResult<Option<SeoLoadedTargetRecord>> {
        let mut service = seo_post_service(runtime);
        let public = matches!(request.scope, SeoTargetLoadScope::PublicRoute);
        if public {
            match runtime.route_publication(request.tenant_id, request.channel_slug, request.locale)
            {
                rustok_seo_targets::SeoRoutePublication::Independent => {}
                rustok_seo_targets::SeoRoutePublication::Selected(policy) => {
                    service = service.with_publication_locales(policy)
                }
                rustok_seo_targets::SeoRoutePublication::Unavailable => return Ok(None),
            }
        }
        let security = if public {
            SecurityContext::public_read()
        } else {
            SecurityContext::system()
        };
        let result = service
            .get_post_with_locale_fallback_on_channel(
                rustok_api::StorageScope::try_from(request.tenant_id)
                    .map_err(SeoTargetError::provider)?,
                security,
                request.target_id,
                request.locale,
                Some(request.default_locale),
                request.channel_slug,
            )
            .await;
        // A public miss and a hidden post have the same external meaning.
        if public && matches!(&result, Err(BlogError::Forbidden(_))) {
            return Ok(None);
        }
        optional_post(result)?.map(map_post_response).transpose()
    }

    async fn resolve_route(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetRouteResolveRequest<'_>,
    ) -> AnyResult<Option<SeoRouteMatchRecord>> {
        let Some(slug) = parse_blog_route(request.route)? else {
            return Ok(None);
        };
        let target_kind = blog_target_slug()?;
        let mut service = seo_post_service(runtime);
        match runtime.route_publication(request.tenant_id, request.channel_slug, request.locale) {
            rustok_seo_targets::SeoRoutePublication::Independent => {}
            rustok_seo_targets::SeoRoutePublication::Selected(policy) => {
                service = service.with_publication_locales(policy)
            }
            rustok_seo_targets::SeoRoutePublication::Unavailable => return Ok(None),
        }
        let post = service
            .get_post_by_slug_on_channel(
                rustok_api::StorageScope::try_from(request.tenant_id)
                    .map_err(SeoTargetError::provider)?,
                SecurityContext::public_read(),
                request.locale,
                slug.as_str(),
                Some(request.default_locale),
                request.channel_slug,
            )
            .await
            .map_err(SeoTargetError::provider)?;

        Ok(post.map(|post| SeoRouteMatchRecord {
            target_kind,
            target_id: post.id,
        }))
    }

    async fn list_bulk_summaries_page(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetBulkPageRequest<'_>,
    ) -> AnyResult<SeoBulkSummaryPage> {
        let service = seo_post_service(runtime);
        let after = request
            .after
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| SeoTargetError::provider("invalid blog SEO bulk cursor"))?;
        let scan = service
            .scan_published_posts(
                rustok_api::StorageScope::try_from(request.tenant_id)
                    .map_err(SeoTargetError::provider)?,
                request.locale,
                Some(request.default_locale),
                after,
                u32::try_from(request.limit).map_err(SeoTargetError::provider)?,
            )
            .await
            .map_err(SeoTargetError::provider)?;

        Ok(SeoBulkSummaryPage {
            items: scan
                .items
                .into_iter()
                .map(map_post_bulk_summary)
                .collect::<AnyResult<Vec<_>>>()?,
            next_cursor: scan.next_after.map(|id| id.to_string()),
        })
    }

    async fn sitemap_candidates(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetSitemapRequest<'_>,
    ) -> AnyResult<Vec<SeoSitemapCandidateRecord>> {
        request.validate_runtime(runtime)?;
        let service = seo_post_service(runtime);
        let mut after = None;
        let mut candidates = Vec::new();
        let mut truncated = false;

        loop {
            let page = service
                .scan_published_posts(
                    rustok_api::StorageScope::try_from(request.tenant_id())
                        .map_err(SeoTargetError::provider)?,
                    request.default_locale(),
                    Some(request.default_locale()),
                    after,
                    BULK_FETCH_SIZE,
                )
                .await
                .map_err(SeoTargetError::provider)?;

            if request.publication().is_some() {
                let ids = page.items.iter().map(|item| item.id).collect::<Vec<_>>();
                let selected = request.materialize_selected(self, runtime, &ids).await?;
                if candidates.len().saturating_add(selected.len()) > MAX_SITEMAP_CANDIDATES {
                    return Err(SeoTargetError::provider(
                        "Blog selected sitemap exceeds the candidate bound",
                    ));
                }
                candidates.extend(selected);
                match page.next_after {
                    Some(next) => {
                        after = Some(next);
                        continue;
                    }
                    None => break,
                }
            }

            for item in page.items {
                if candidates.len() >= MAX_SITEMAP_CANDIDATES {
                    truncated = true;
                    break;
                }
                candidates.push(map_post_sitemap_candidate(item)?);
            }

            if truncated {
                break;
            }

            match page.next_after {
                Some(next) => after = Some(next),
                None => break,
            }
        }

        if truncated {
            tracing::warn!(
                tenant_id = %request.tenant_id(),
                limit = MAX_SITEMAP_CANDIDATES,
                "Blog sitemap candidate scan reached its bound; the sitemap is incomplete and needs the paged SEO port"
            );
        }

        Ok(candidates)
    }
}

fn seo_post_service(runtime: &SeoTargetRuntimeContext) -> PostService {
    let mut service = PostService::new(runtime.db.clone(), runtime.event_bus.clone());
    if let Some(port) = runtime
        .runtime_extensions
        .get::<std::sync::Arc<dyn crate::ports::taxonomy::BlogTaxonomyPort>>()
        .cloned()
    {
        service = service.with_taxonomy_port(port);
    }
    type Active = std::sync::Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort>;
    if let Some(port) = runtime
        .runtime_extensions
        .get::<Option<Active>>()
        .cloned()
        .unwrap_or_else(|| runtime.runtime_extensions.get::<Active>().cloned())
    {
        service = service.with_active_channel_selection_port(port);
    }
    service
}

fn map_post_bulk_summary(item: PublishedSeoPost) -> AnyResult<SeoBulkSummaryRecord> {
    Ok(SeoBulkSummaryRecord {
        target_kind: blog_target_slug()?,
        target_id: item.id,
        effective_locale: item.effective_locale,
        label: item.title,
        route: canonical_post_route(item.slug.as_str()),
    })
}

fn map_post_sitemap_candidate(item: PublishedSeoPost) -> AnyResult<SeoSitemapCandidateRecord> {
    let image_alt = item.title.clone();
    let image = item
        .featured_image_url
        .and_then(|url| SeoTargetImageRecord::from_parts(url, Some(image_alt), None, None, None));
    let route = canonical_post_route(item.slug.as_str());
    Ok(SeoSitemapCandidateRecord {
        target_kind: blog_target_slug()?,
        target_id: item.id,
        locale: item.effective_locale,
        route: route.clone(),
        images: image.into_iter().collect(),
        alternates: item
            .available_locales
            .into_iter()
            .map(|locale| SeoTargetAlternateRoute {
                locale,
                route: route.clone(),
            })
            .collect(),
    })
}

fn map_post_response(post: PostResponse) -> AnyResult<SeoLoadedTargetRecord> {
    let title = post.seo_title.clone().unwrap_or_else(|| post.title.clone());
    let description = post
        .seo_description
        .clone()
        .or_else(|| post.excerpt.clone())
        .or_else(|| summarize_text(post.content_plain_text.as_str()))
        .or_else(|| summarize_text(post.title.as_str()));
    let primary_image = primary_post_image_descriptor(&post, title.as_str());
    let open_graph_images = primary_image.clone().into_iter().collect::<Vec<_>>();
    let canonical_route = crate::services::canonical_post_route(&post.slug);
    let mut template_fields = SeoTemplateFieldMap::default();
    template_fields.insert("title", title.clone());
    template_fields.insert("description", description.clone().unwrap_or_default());
    template_fields.insert("slug", post.slug.clone());
    template_fields.insert("locale", post.effective_locale.clone());
    template_fields.insert("route", canonical_route.clone());
    populate_image_template_fields(&mut template_fields, open_graph_images.as_slice());

    Ok(SeoLoadedTargetRecord {
        target_kind: blog_target_slug()?,
        target_id: post.id,
        requested_locale: Some(post.requested_locale.clone()),
        effective_locale: post.effective_locale.clone(),
        title: title.clone(),
        description: description.clone(),
        canonical_route: canonical_route.clone(),
        alternates: post
            .available_locales
            .iter()
            .map(|locale| SeoTargetAlternateRoute {
                locale: locale.clone(),
                route: canonical_route.clone(),
            })
            .collect(),
        open_graph: SeoTargetOpenGraphRecord {
            title: Some(title.clone()),
            description: description.clone(),
            kind: Some("article".to_string()),
            site_name: None,
            url: None,
            locale: Some(post.effective_locale.clone()),
            images: open_graph_images,
        },
        structured_data: schema::blog_posting_with_image(
            post.title.as_str(),
            description.as_deref(),
            primary_image.as_ref(),
            post.effective_locale.as_str(),
            serde_json::to_value(post.published_at).ok(),
            serde_json::to_value(post.updated_at).ok(),
        ),
        fallback_source: "blog".to_string(),
        template_fields,
    })
}

fn primary_post_image_descriptor(
    post: &PostResponse,
    fallback_alt: &str,
) -> Option<SeoTargetImageRecord> {
    let alt = post
        .metadata
        .get("featured_image_alt")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| Some(fallback_alt.to_string()));

    SeoTargetImageRecord::from_parts(post.featured_image_url.clone()?, alt, None, None, None)
}

fn parse_blog_route(route: &str) -> AnyResult<Option<String>> {
    let parsed = Url::parse(format!("https://rustok.local{route}").as_str())
        .map_err(SeoTargetError::provider)?;
    let mut segments = parsed
        .path_segments()
        .map(|items| items.filter(|item| !item.is_empty()).collect::<Vec<_>>())
        .unwrap_or_default();

    if segments.len() >= 2
        && segments
            .first()
            .and_then(|item| rustok_api::normalize_locale_tag(item))
            .is_some()
    {
        segments.remove(0);
    }

    if segments.as_slice() == ["modules", "blog"] {
        return Ok(parsed
            .query_pairs()
            .find(|(key, _)| key == "slug")
            .map(|(_, value)| value.to_string())
            .filter(|value| !value.trim().is_empty()));
    }

    if segments.len() == 2 && segments[0] == "blog" {
        let slug = segments[1].trim();
        if !slug.is_empty() {
            return Ok(Some(slug.to_string()));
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

fn optional_post(result: crate::BlogResult<PostResponse>) -> AnyResult<Option<PostResponse>> {
    match result {
        Ok(post) => Ok(Some(post)),
        Err(BlogError::PostNotFound(_)) => Ok(None),
        Err(error) => Err(SeoTargetError::provider(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::hardening::{admin, create_draft_post, post_service, setup_hardening_schema};

    struct SelectedChannel {
        tenant_id: Uuid,
        id: Uuid,
    }

    #[async_trait]
    impl rustok_channel_ports::ActiveChannelSelectionPort for SelectedChannel {
        async fn resolve_active_selection(
            &self,
            _: rustok_api::PortContext,
            selector: rustok_channel_ports::ChannelSelection,
        ) -> Result<rustok_channel_ports::ActiveChannelSelection, rustok_api::PortError> {
            assert_eq!(
                selector,
                rustok_channel_ports::ChannelSelection::IdAndSlug {
                    id: self.id,
                    slug: "web".into()
                }
            );
            Ok(rustok_channel_ports::ActiveChannelSelection {
                tenant_id: self.tenant_id,
                id: self.id,
                slug: "web".into(),
            })
        }
    }

    #[tokio::test]
    async fn scoped_blog_seo_resolves_configured_translation_and_refuses_disabled_content() {
        use crate::entities::blog_post_translation as translation;
        use sea_orm::{ActiveModelTrait, ColumnTrait, EntityTrait, QueryFilter, Set};
        use std::sync::Arc;
        let (db, event_bus) = setup_hardening_schema().await;
        let tenant_id = Uuid::new_v4();
        let channel_id = Uuid::new_v4();
        let post_id = create_draft_post(&db, &event_bus, tenant_id, "scope-seo").await;
        let english = translation::Entity::find()
            .filter(translation::Column::PostId.eq(post_id))
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        let mut french: translation::ActiveModel = english.into();
        french.id = Set(Uuid::new_v4());
        french.locale = Set("fr".into());
        french.title = Set("French admitted".into());
        french.insert(&db).await.unwrap();
        post_service(&db, &event_bus)
            .publish_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                post_id,
                admin(),
            )
            .await
            .unwrap();
        let mut runtime = SeoTargetRuntimeContext {
            runtime_extensions: Default::default(),
            publication: None,
            db,
            event_bus,
            static_settings_reader: None,
        };
        let port: Arc<dyn rustok_channel_ports::ActiveChannelSelectionPort> =
            Arc::new(SelectedChannel {
                tenant_id,
                id: channel_id,
            });
        runtime.runtime_extensions.insert(port);
        let scope = rustok_api::ChannelPublicationScope {
            tenant_id,
            channel_id,
            slug: "web".into(),
            revision: 2,
        };
        let tag = |s| rustok_api::RuntimeLocale::new(s).unwrap();
        let policy = rustok_api::SiteLocaleAdmission::new(["fr-CA", "fr", "ru"], "ru".into())
            .with_channel_policy(
                scope.clone(),
                [(tag("fr-CA"), tag("fr"))].into_iter().collect(),
            )
            .unwrap();
        let request = SeoTargetLoadRequest {
            tenant_id,
            target_id: post_id,
            default_locale: "en",
            locale: "fr-CA",
            scope: SeoTargetLoadScope::PublicRoute,
            channel_slug: Some("web"),
        };
        let provider = BlogSeoTargetProvider;
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_none()
        );
        runtime.publication = Some(policy);
        let record = provider
            .load_target(&runtime, request)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.effective_locale, "fr");
        assert_eq!(record.title, "French admitted");
        assert_eq!(
            record
                .alternates
                .iter()
                .map(|item| item.locale.as_str())
                .collect::<Vec<_>>(),
            ["fr"]
        );
        let route = canonical_post_route("scope-seo");
        let route_request = SeoTargetRouteResolveRequest {
            tenant_id,
            default_locale: "en",
            locale: "fr-CA",
            route: &route,
            channel_slug: Some("web"),
        };
        assert_eq!(
            provider
                .resolve_route(&runtime, route_request)
                .await
                .unwrap()
                .unwrap()
                .target_id,
            post_id
        );
        runtime.publication = Some(
            rustok_api::SiteLocaleAdmission::new(["fr-CA"], "fr-CA".into())
                .with_channel_policy(scope, Default::default())
                .unwrap(),
        );
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            provider
                .resolve_route(&runtime, route_request)
                .await
                .unwrap()
                .is_none()
        );
        let author = provider
            .load_target(
                &runtime,
                SeoTargetLoadRequest {
                    scope: SeoTargetLoadScope::Authoring,
                    locale: "en",
                    channel_slug: None,
                    ..request
                },
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(author.effective_locale, "en");
        assert!(author.alternates.iter().any(|item| item.locale == "en"));
    }

    #[tokio::test]
    async fn public_seo_target_does_not_use_authoring_authority() {
        let (db, event_bus) = setup_hardening_schema().await;
        let tenant_id = Uuid::new_v4();
        let post_id = create_draft_post(&db, &event_bus, tenant_id, "seo-draft").await;
        let runtime = SeoTargetRuntimeContext {
            runtime_extensions: Default::default(),
            publication: None,
            db: db.clone(),
            event_bus: event_bus.clone(),
            static_settings_reader: None,
        };
        let provider = BlogSeoTargetProvider;
        let mut request = SeoTargetLoadRequest {
            tenant_id,
            default_locale: "en",
            locale: "en",
            target_id: post_id,
            scope: SeoTargetLoadScope::PublicRoute,
            channel_slug: None,
        };
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_none()
        );
        request.scope = SeoTargetLoadScope::Authoring;
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_some()
        );
        post_service(&db, &event_bus)
            .publish_post(
                rustok_api::StorageScope::try_from(tenant_id).unwrap(),
                post_id,
                admin(),
            )
            .await
            .unwrap();
        request.scope = SeoTargetLoadScope::PublicRoute;
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_some()
        );
        crate::tests::hardening::allow_legacy_invalid_post_fixture(&db).await;
        crate::tests::hardening::clear_post_published_at(&db, post_id).await;
        assert!(
            provider
                .load_target(&runtime, request)
                .await
                .unwrap()
                .is_none()
        );
    }
}

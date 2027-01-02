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

use crate::constants::topic_status;
use crate::state_machine::TopicStatus;
use crate::{
    CategoryListItem, CategoryResponse, CategoryService, ForumCategoryAudienceViewer,
    ForumCategoryAudienceVisibilityService, ForumError, ForumResult, ForumSettingsProviders,
    ForumTopicAudienceListService, ForumTopicAudienceReadService, ListTopicsFilter, TopicListItem,
    TopicResponse, TopicService,
};

const BULK_FETCH_SIZE: u64 = 48;

/// Keep the mapper's public topic reads on the same tenant settings port as the
/// audience-aware SEO wrapper. Without it a permitted anonymous SEO request
/// passes the outer discovery gate but fails closed while loading the topic.
pub(crate) fn seo_settings_providers(runtime: &SeoTargetRuntimeContext) -> ForumSettingsProviders {
    match runtime.static_settings_reader.clone() {
        Some(reader) => ForumSettingsProviders::default().with_static_reader(reader),
        None => ForumSettingsProviders::default(),
    }
}

pub(crate) fn seo_flex_runtime(
    runtime: &SeoTargetRuntimeContext,
) -> Option<crate::ForumTopicFlexRuntime> {
    runtime
        .runtime_extensions
        .get::<crate::ForumTopicFlexRuntime>()
        .cloned()
}

pub(crate) fn seo_taxonomy_port(
    runtime: &SeoTargetRuntimeContext,
) -> std::sync::Arc<dyn crate::ForumTaxonomyPort> {
    runtime
        .runtime_extensions
        .get::<std::sync::Arc<dyn crate::ForumTaxonomyPort>>()
        .cloned()
        .unwrap_or_else(|| std::sync::Arc::new(crate::NoopForumTaxonomyPort))
}

pub(crate) fn seo_category_route_service(
    runtime: &SeoTargetRuntimeContext,
) -> crate::ForumCategoryRouteService {
    crate::ForumCategoryRouteService::new(runtime.db.clone()).with_port(seo_taxonomy_port(runtime))
}

/// Mirrors the topic SEO gate: a category is eligible for public SEO surfaces
/// (summaries, sitemap, public route resolution) only when an anonymous viewer
/// may see it. Hidden and audience-restricted categories must not be indexed.
/// Owner authoring surfaces resolve categories through `SecurityContext::system()`
/// and intentionally bypass this gate.
async fn seo_category_is_publicly_visible(
    runtime: &SeoTargetRuntimeContext,
    tenant_id: Uuid,
    category_id: Uuid,
) -> AnyResult<bool> {
    // The anonymous visibility gate honours the tenant's anonymous-reading
    // setting, so it needs the same settings port as the topic SEO reads.
    let settings = seo_settings_providers(runtime);
    ForumCategoryAudienceVisibilityService::new(runtime.db.clone(), None)
        .with_taxonomy_port(seo_taxonomy_port(runtime))
        .with_settings_providers(settings)
        .is_category_visible(
            crate::services::storage_scope(tenant_id).map_err(SeoTargetError::provider)?,
            category_id,
            &ForumCategoryAudienceViewer::public(),
        )
        .await
        .map_err(SeoTargetError::provider)
}

#[derive(Clone, Default)]
pub struct ForumCategorySeoTargetProvider;

#[derive(Clone, Default)]
pub struct ForumTopicSeoTargetProvider;

#[async_trait]
impl SeoTargetProvider for ForumCategorySeoTargetProvider {
    fn slug(&self) -> SeoTargetSlug {
        // INVARIANT: builtin_slug::FORUM_CATEGORY is a valid compile-time slug constant.
        SeoTargetSlug::new(builtin_slug::FORUM_CATEGORY)
            .expect("builtin SEO target slug must stay valid")
    }

    fn display_name(&self) -> &'static str {
        "Forum category"
    }

    fn owner_module_slug(&self) -> &'static str {
        "forum"
    }

    fn capabilities(&self) -> SeoTargetCapabilities {
        SeoTargetCapabilities::new(true, true, true, true)
    }

    async fn load_target(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
    ) -> AnyResult<Option<SeoLoadedTargetRecord>> {
        // Public SEO surfaces must not index hidden or audience-restricted
        // categories; owner authoring surfaces may still resolve them.
        if matches!(request.scope, SeoTargetLoadScope::PublicRoute)
            && !seo_category_is_publicly_visible(runtime, request.tenant_id, request.target_id)
                .await?
        {
            return Ok(None);
        }
        let service =
            CategoryService::new(runtime.db.clone()).with_taxonomy_port(seo_taxonomy_port(runtime));
        let category = optional_category(
            service
                .get_with_locale_fallback(
                    crate::services::storage_scope(request.tenant_id)
                        .map_err(SeoTargetError::provider)?,
                    SecurityContext::system(),
                    request.target_id,
                    request.locale,
                    Some(request.default_locale),
                )
                .await,
        )?;
        Ok(category.map(map_category_response))
    }

    async fn resolve_route(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetRouteResolveRequest<'_>,
    ) -> AnyResult<Option<SeoRouteMatchRecord>> {
        let Some(route) = parse_forum_route(request.route)? else {
            return Ok(None);
        };
        let ForumRoute::Category(category_id) = route else {
            return Ok(None);
        };
        let loaded = self
            .load_target(
                runtime,
                SeoTargetLoadRequest {
                    tenant_id: request.tenant_id,
                    default_locale: request.default_locale,
                    locale: request.locale,
                    target_id: category_id,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: request.channel_slug,
                },
            )
            .await
            .map_err(SeoTargetError::provider)?;
        Ok(loaded.map(|record| SeoRouteMatchRecord {
            target_kind: record.target_kind,
            target_id: record.target_id,
        }))
    }

    async fn list_bulk_summaries_page(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetBulkPageRequest<'_>,
    ) -> AnyResult<SeoBulkSummaryPage> {
        let service =
            CategoryService::new(runtime.db.clone()).with_taxonomy_port(seo_taxonomy_port(runtime));
        let mut after = request
            .after
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| SeoTargetError::provider("invalid forum category SEO bulk cursor"))?;
        let limit = request.limit.max(1);
        let mut items = Vec::with_capacity(limit as usize);

        // The raw keyset scans with the system context, so hidden and
        // audience-restricted categories come back in the page. Drop them here
        // and keep refilling from the keyset until `limit` visible summaries
        // are collected or the scan is exhausted: an early empty page with no
        // cursor would stall outer scanners that rely on cursor progress.
        loop {
            let remaining = limit.saturating_sub(items.len() as u64).max(1);
            let (categories, page_next) = service
                .list_keyset_with_locale_fallback(
                    crate::services::storage_scope(request.tenant_id)
                        .map_err(SeoTargetError::provider)?,
                    SecurityContext::system(),
                    request.locale,
                    after,
                    remaining,
                    Some(request.default_locale),
                )
                .await
                .map_err(SeoTargetError::provider)?;
            if categories.is_empty() {
                return Ok(SeoBulkSummaryPage {
                    items,
                    next_cursor: None,
                });
            }
            let batch_len = categories.len();
            for (index, item) in categories.into_iter().enumerate() {
                let item_id = item.id;
                after = Some(item_id);
                if !seo_category_is_publicly_visible(runtime, request.tenant_id, item_id).await? {
                    continue;
                }
                let Some(summary) = load_category_summary(
                    &service,
                    request.tenant_id,
                    request.locale,
                    request.default_locale,
                    item,
                )
                .await?
                else {
                    continue;
                };
                items.push(summary);
                if items.len() as u64 == limit {
                    // Resume strictly after the last returned summary; rows
                    // past it are rescanned on the next call, so no visible
                    // target is skipped or duplicated. The cursor only advances
                    // when another raw row is known to exist.
                    let more_rows_remain = page_next.is_some() || index + 1 < batch_len;
                    return Ok(SeoBulkSummaryPage {
                        items,
                        next_cursor: more_rows_remain.then(|| item_id.to_string()),
                    });
                }
            }
            if page_next.is_none() {
                return Ok(SeoBulkSummaryPage {
                    items,
                    next_cursor: None,
                });
            }
        }
    }

    async fn sitemap_candidates(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetSitemapRequest<'_>,
    ) -> AnyResult<Vec<SeoSitemapCandidateRecord>> {
        request.validate_runtime(runtime)?;
        if request.publication().is_some() {
            return Err(SeoTargetError::provider(
                "Selected Forum sitemap requires its audience-qualified owner",
            ));
        }
        let service =
            CategoryService::new(runtime.db.clone()).with_taxonomy_port(seo_taxonomy_port(runtime));
        let mut page_number = 1_u64;
        let mut candidates = Vec::new();

        loop {
            let (items, total) = service
                .list_paginated_with_locale_fallback(
                    crate::services::storage_scope(request.tenant_id())
                        .map_err(SeoTargetError::provider)?,
                    SecurityContext::system(),
                    request.default_locale(),
                    page_number,
                    BULK_FETCH_SIZE,
                    Some(request.default_locale()),
                )
                .await
                .map_err(SeoTargetError::provider)?;
            if items.is_empty() {
                break;
            }

            for item in items {
                // Same public gate as the bulk keyset: the offset scan runs
                // with the system context, so categories the anonymous
                // storefront audience cannot see must never reach the sitemap.
                if !seo_category_is_publicly_visible(runtime, request.tenant_id(), item.id).await? {
                    continue;
                }
                if let Some(candidate) = load_category_sitemap_candidate(
                    &service,
                    request.tenant_id(),
                    request.default_locale(),
                    item,
                )
                .await?
                {
                    candidates.push(candidate);
                }
            }

            if page_number.saturating_mul(BULK_FETCH_SIZE) >= total {
                break;
            }
            page_number += 1;
        }

        Ok(candidates)
    }
}

#[async_trait]
impl SeoTargetProvider for ForumTopicSeoTargetProvider {
    fn slug(&self) -> SeoTargetSlug {
        // INVARIANT: builtin_slug::FORUM_TOPIC is a valid compile-time slug constant.
        SeoTargetSlug::new(builtin_slug::FORUM_TOPIC)
            .expect("builtin SEO target slug must stay valid")
    }

    fn display_name(&self) -> &'static str {
        "Forum topic"
    }

    fn owner_module_slug(&self) -> &'static str {
        "forum"
    }

    fn capabilities(&self) -> SeoTargetCapabilities {
        SeoTargetCapabilities::new(true, true, true, true)
    }

    async fn load_target(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetLoadRequest<'_>,
    ) -> AnyResult<Option<SeoLoadedTargetRecord>> {
        let storage =
            crate::services::storage_scope(request.tenant_id).map_err(SeoTargetError::provider)?;
        let topic = match request.scope {
            // Public SEO metadata follows the storefront audience contract: base visibility
            // plus every inherited category layer and the topic-local layer.
            SeoTargetLoadScope::PublicRoute => {
                ForumTopicAudienceReadService::new(runtime.db.clone(), runtime.event_bus.clone())
                    .with_flex_runtime(crate::seo_targets::seo_flex_runtime(runtime))
                    .with_taxonomy_port(seo_taxonomy_port(runtime))
                    .with_settings_providers(seo_settings_providers(runtime))
                    .get_public_storefront_visible_with_locale_fallback(
                        storage,
                        request.target_id,
                        request.locale,
                        Some(request.default_locale),
                        request.channel_slug,
                    )
                    .await
                    .map_err(SeoTargetError::provider)?
            }
            SeoTargetLoadScope::Authoring => {
                let service = TopicService::new(runtime.db.clone(), runtime.event_bus.clone())
                    .with_flex_runtime(crate::seo_targets::seo_flex_runtime(runtime))
                    .with_taxonomy_port(seo_taxonomy_port(runtime));
                optional_topic(
                    service
                        .get_with_locale_fallback(
                            storage,
                            SecurityContext::system(),
                            request.target_id,
                            request.locale,
                            Some(request.default_locale),
                        )
                        .await,
                )?
            }
        };
        let Some(topic) = topic else {
            return Ok(None);
        };

        if matches!(request.scope, SeoTargetLoadScope::PublicRoute)
            && (topic.status != topic_status::OPEN
                || !channel_visible(topic.channel_slugs.as_slice(), request.channel_slug))
        {
            return Ok(None);
        }

        Ok(Some(map_topic_response(topic)?))
    }

    async fn resolve_route(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetRouteResolveRequest<'_>,
    ) -> AnyResult<Option<SeoRouteMatchRecord>> {
        let Some(route) = parse_forum_route(request.route)? else {
            return Ok(None);
        };
        let ForumRoute::Topic(topic_id) = route else {
            return Ok(None);
        };
        let loaded = self
            .load_target(
                runtime,
                SeoTargetLoadRequest {
                    tenant_id: request.tenant_id,
                    default_locale: request.default_locale,
                    locale: request.locale,
                    target_id: topic_id,
                    scope: SeoTargetLoadScope::PublicRoute,
                    channel_slug: request.channel_slug,
                },
            )
            .await
            .map_err(SeoTargetError::provider)?;
        Ok(loaded.map(|record| SeoRouteMatchRecord {
            target_kind: record.target_kind,
            target_id: record.target_id,
        }))
    }

    async fn list_bulk_summaries_page(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetBulkPageRequest<'_>,
    ) -> AnyResult<SeoBulkSummaryPage> {
        let storage =
            crate::services::storage_scope(request.tenant_id).map_err(SeoTargetError::provider)?;
        let service = TopicService::new(runtime.db.clone(), runtime.event_bus.clone())
            .with_flex_runtime(crate::seo_targets::seo_flex_runtime(runtime))
            .with_taxonomy_port(seo_taxonomy_port(runtime));
        // SEO summaries are public: the public read context hides pending topics and restricted
        // categories, as the storefront does. The system context would list held topics.
        let page = service
            .list_with_locale_fallback(
                storage,
                SecurityContext::public_read(),
                ListTopicsFilter {
                    search: None,
                    order: Default::default(),
                    solved_only: false,
                    tag_id: None,
                    category_id: None,
                    status: None,
                    locale: Some(request.locale.to_string()),
                    after: request.after.map(str::to_string),
                    per_page: request.limit,
                },
                Some(request.default_locale),
            )
            .await
            .map_err(SeoTargetError::provider)?;

        let mut items = Vec::with_capacity(page.items.len());
        for item in page.items {
            if let Some(summary) = load_topic_summary(
                &service,
                storage,
                request.locale,
                request.default_locale,
                item,
            )
            .await?
            {
                items.push(summary);
            }
        }
        Ok(SeoBulkSummaryPage {
            items,
            next_cursor: page.next_cursor,
        })
    }

    async fn sitemap_candidates(
        &self,
        runtime: &SeoTargetRuntimeContext,
        request: SeoTargetSitemapRequest<'_>,
    ) -> AnyResult<Vec<SeoSitemapCandidateRecord>> {
        request.validate_runtime(runtime)?;
        if request.publication().is_some() {
            return Err(SeoTargetError::provider(
                "Selected Forum sitemap requires its audience-qualified owner",
            ));
        }
        let storage = crate::services::storage_scope(request.tenant_id())
            .map_err(SeoTargetError::provider)?;
        let service = TopicService::new(runtime.db.clone(), runtime.event_bus.clone())
            .with_flex_runtime(crate::seo_targets::seo_flex_runtime(runtime))
            .with_taxonomy_port(seo_taxonomy_port(runtime));
        // Sitemap candidates are public: the owner list applies the storefront audience
        // contract before pagination, so restricted topics never reach the sitemap.
        let audience_list =
            ForumTopicAudienceListService::new(runtime.db.clone(), runtime.event_bus.clone())
                .with_flex_runtime(crate::seo_targets::seo_flex_runtime(runtime))
                .with_taxonomy_port(seo_taxonomy_port(runtime))
                .with_settings_providers(seo_settings_providers(runtime));
        let mut after: Option<String> = None;
        let mut candidates = Vec::new();

        loop {
            let page = audience_list
                .list_public_storefront_visible_with_locale_fallback(
                    storage,
                    ListTopicsFilter {
                        search: None,
                        order: Default::default(),
                        solved_only: false,
                        tag_id: None,
                        category_id: None,
                        status: Some(TopicStatus::Open),
                        locale: Some(request.default_locale().to_string()),
                        after: after.clone(),
                        per_page: BULK_FETCH_SIZE,
                    },
                    Some(request.default_locale()),
                    None,
                )
                .await
                .map_err(SeoTargetError::provider)?;

            for item in page.items {
                if let Some(candidate) =
                    load_topic_sitemap_candidate(&service, storage, request.default_locale(), item)
                        .await?
                {
                    candidates.push(candidate);
                }
            }

            match page.next_cursor {
                Some(cursor) => after = Some(cursor),
                None => break,
            }
        }

        Ok(candidates)
    }
}

fn optional_category(result: ForumResult<CategoryResponse>) -> AnyResult<Option<CategoryResponse>> {
    match result {
        Ok(category) => Ok(Some(category)),
        Err(ForumError::CategoryNotFound(_)) => Ok(None),
        Err(error) => Err(SeoTargetError::provider(error)),
    }
}

fn optional_topic(result: ForumResult<TopicResponse>) -> AnyResult<Option<TopicResponse>> {
    match result {
        Ok(topic) => Ok(Some(topic)),
        Err(ForumError::TopicNotFound(_)) => Ok(None),
        Err(error) => Err(SeoTargetError::provider(error)),
    }
}

async fn load_category_summary(
    service: &CategoryService,
    tenant_id: Uuid,
    locale: &str,
    default_locale: &str,
    item: CategoryListItem,
) -> AnyResult<Option<SeoBulkSummaryRecord>> {
    let category = optional_category(
        service
            .get_with_locale_fallback(
                crate::services::storage_scope(tenant_id).map_err(SeoTargetError::provider)?,
                SecurityContext::system(),
                item.id,
                locale,
                Some(default_locale),
            )
            .await,
    )?;
    let Some(category) = category else {
        return Ok(None);
    };
    let mapped = map_category_response(category);
    Ok(Some(SeoBulkSummaryRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        effective_locale: mapped.effective_locale,
        label: mapped.title,
        route: mapped.canonical_route,
    }))
}

async fn load_category_sitemap_candidate(
    service: &CategoryService,
    tenant_id: Uuid,
    default_locale: &str,
    item: CategoryListItem,
) -> AnyResult<Option<SeoSitemapCandidateRecord>> {
    let category = optional_category(
        service
            .get_with_locale_fallback(
                crate::services::storage_scope(tenant_id).map_err(SeoTargetError::provider)?,
                SecurityContext::system(),
                item.id,
                default_locale,
                Some(default_locale),
            )
            .await,
    )?;
    let Some(category) = category else {
        return Ok(None);
    };
    let mapped = map_category_response(category);
    Ok(Some(SeoSitemapCandidateRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        locale: mapped.effective_locale,
        route: mapped.canonical_route,
        images: mapped.open_graph.images,
        alternates: mapped.alternates,
    }))
}

async fn load_topic_summary(
    service: &TopicService,
    storage: rustok_api::StorageScope,
    locale: &str,
    default_locale: &str,
    item: TopicListItem,
) -> AnyResult<Option<SeoBulkSummaryRecord>> {
    let topic = optional_topic(
        service
            .get_with_locale_fallback(
                storage,
                SecurityContext::system(),
                item.id,
                locale,
                Some(default_locale),
            )
            .await,
    )?;
    let Some(topic) = topic else {
        return Ok(None);
    };
    let mapped = map_topic_response(topic)?;
    Ok(Some(SeoBulkSummaryRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        effective_locale: mapped.effective_locale,
        label: mapped.title,
        route: mapped.canonical_route,
    }))
}

async fn load_topic_sitemap_candidate(
    service: &TopicService,
    storage: rustok_api::StorageScope,
    default_locale: &str,
    item: TopicListItem,
) -> AnyResult<Option<SeoSitemapCandidateRecord>> {
    let topic = optional_topic(
        service
            .get_with_locale_fallback(
                storage,
                SecurityContext::system(),
                item.id,
                default_locale,
                Some(default_locale),
            )
            .await,
    )?;
    let Some(topic) = topic else {
        return Ok(None);
    };
    if topic.status != topic_status::OPEN || !channel_visible(topic.channel_slugs.as_slice(), None)
    {
        return Ok(None);
    }
    let mapped = map_topic_response(topic)?;
    Ok(Some(SeoSitemapCandidateRecord {
        target_kind: mapped.target_kind,
        target_id: mapped.target_id,
        locale: mapped.effective_locale,
        route: mapped.canonical_route,
        images: mapped.open_graph.images,
        alternates: mapped.alternates,
    }))
}

pub(crate) fn map_category_response(category: CategoryResponse) -> SeoLoadedTargetRecord {
    let title = category.name.clone();
    let description = category
        .description
        .clone()
        .or_else(|| summarize_text(category.name.as_str()));
    let primary_image = category_image_descriptor(&category, title.as_str());
    let open_graph_images = primary_image.clone().into_iter().collect::<Vec<_>>();
    let canonical_route = format!("/modules/forum?category={}", category.id);
    let mut template_fields = SeoTemplateFieldMap::default();
    template_fields.insert("title", title.clone());
    template_fields.insert("description", description.clone().unwrap_or_default());
    template_fields.insert("locale", category.effective_locale.clone());
    template_fields.insert("route", canonical_route.clone());
    template_fields.insert("category_id", category.id.to_string());
    populate_image_template_fields(&mut template_fields, open_graph_images.as_slice());

    SeoLoadedTargetRecord {
        // INVARIANT: builtin_slug::FORUM_CATEGORY is a valid compile-time slug constant.
        target_kind: SeoTargetSlug::new(builtin_slug::FORUM_CATEGORY)
            .expect("builtin SEO target slug must stay valid"),
        target_id: category.id,
        requested_locale: Some(category.requested_locale.clone()),
        effective_locale: category.effective_locale.clone(),
        title: title.clone(),
        description: description.clone(),
        canonical_route: canonical_route.clone(),
        alternates: category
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
            kind: Some("website".to_string()),
            site_name: None,
            url: None,
            locale: Some(category.effective_locale.clone()),
            images: open_graph_images,
        },
        structured_data: schema::collection_page_with_image(
            category.name.as_str(),
            description.as_deref(),
            primary_image.as_ref(),
            category.effective_locale.as_str(),
        ),
        fallback_source: "forum_category".to_string(),
        template_fields,
    }
}

pub(crate) fn map_topic_response(topic: TopicResponse) -> AnyResult<SeoLoadedTargetRecord> {
    let title = topic.title.clone();
    let plain_text = topic.body_plain_text.clone();
    let description = summarize_text(&plain_text).or_else(|| summarize_text(title.as_str()));
    let primary_image = topic_image_descriptor(&topic, title.as_str());
    let open_graph_images = primary_image.clone().into_iter().collect::<Vec<_>>();
    let canonical_route = format!(
        "/modules/forum?category={}&topic={}",
        topic.category_id, topic.id
    );
    let mut template_fields = SeoTemplateFieldMap::default();
    template_fields.insert("title", title.clone());
    template_fields.insert("description", description.clone().unwrap_or_default());
    template_fields.insert("locale", topic.effective_locale.clone());
    template_fields.insert("route", canonical_route.clone());
    template_fields.insert("topic_id", topic.id.to_string());
    template_fields.insert("category_id", topic.category_id.to_string());
    populate_image_template_fields(&mut template_fields, open_graph_images.as_slice());

    Ok(SeoLoadedTargetRecord {
        // INVARIANT: builtin_slug::FORUM_TOPIC is a valid compile-time slug constant.
        target_kind: SeoTargetSlug::new(builtin_slug::FORUM_TOPIC)
            .expect("builtin SEO target slug must stay valid"),
        target_id: topic.id,
        requested_locale: Some(topic.requested_locale.clone()),
        effective_locale: topic.effective_locale.clone(),
        title: title.clone(),
        description: description.clone(),
        canonical_route: canonical_route.clone(),
        alternates: topic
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
            locale: Some(topic.effective_locale.clone()),
            images: open_graph_images,
        },
        structured_data: schema::discussion_forum_posting_with_image(
            topic.title.as_str(),
            plain_text.as_str(),
            description.as_deref(),
            primary_image.as_ref(),
            topic.effective_locale.as_str(),
            serde_json::to_value(topic.created_at).ok(),
            serde_json::to_value(topic.updated_at).ok(),
        ),
        fallback_source: "forum_topic".to_string(),
        template_fields,
    })
}

fn category_image_descriptor(
    category: &CategoryResponse,
    fallback_alt: &str,
) -> Option<SeoTargetImageRecord> {
    let icon = category.icon.as_deref()?.trim();
    if icon.is_empty() || (!icon.starts_with('/') && !icon.contains("://")) {
        return None;
    }
    SeoTargetImageRecord::from_parts(
        icon.to_string(),
        Some(fallback_alt.to_string()),
        None,
        None,
        None,
    )
}

fn topic_image_descriptor(
    topic: &TopicResponse,
    fallback_alt: &str,
) -> Option<SeoTargetImageRecord> {
    image_descriptor_from_metadata(topic.metadata.get("featured_image"), fallback_alt)
        .or_else(|| {
            image_descriptor_from_metadata(topic.metadata.get("featured_image_url"), fallback_alt)
        })
        .or_else(|| image_descriptor_from_metadata(topic.metadata.get("og_image"), fallback_alt))
}

fn image_descriptor_from_metadata(
    value: Option<&serde_json::Value>,
    fallback_alt: &str,
) -> Option<SeoTargetImageRecord> {
    let value = value?;
    if let Some(url) = value.as_str() {
        return SeoTargetImageRecord::from_parts(
            url.to_string(),
            Some(fallback_alt.to_string()),
            None,
            None,
            None,
        );
    }

    let object = value.as_object()?;
    let url = object
        .get("url")
        .and_then(serde_json::Value::as_str)
        .or_else(|| object.get("src").and_then(serde_json::Value::as_str))?;
    let alt = object
        .get("alt")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| Some(fallback_alt.to_string()));
    let width = object
        .get("width")
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| i32::try_from(value).ok());
    let height = object
        .get("height")
        .and_then(serde_json::Value::as_i64)
        .and_then(|value| i32::try_from(value).ok());
    let mime_type = object
        .get("mime_type")
        .and_then(serde_json::Value::as_str)
        .map(ToOwned::to_owned)
        .or_else(|| {
            object
                .get("mime")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
        });

    SeoTargetImageRecord::from_parts(url.to_string(), alt, width, height, mime_type)
}

pub(crate) enum ForumRoute {
    Category(Uuid),
    Topic(Uuid),
}

pub(crate) fn parse_forum_route(route: &str) -> AnyResult<Option<ForumRoute>> {
    let parsed = Url::parse(format!("https://rustok.local{route}").as_str())
        .map_err(SeoTargetError::provider)?;
    if !matches_module_path(&parsed, "forum") {
        return Ok(None);
    }

    let mut category_id = None;
    let mut topic_id = None;
    for (key, value) in parsed.query_pairs() {
        match key.as_ref() {
            "category" => category_id = Uuid::parse_str(value.as_ref()).ok(),
            "topic" => topic_id = Uuid::parse_str(value.as_ref()).ok(),
            _ => {}
        }
    }

    if let Some(topic_id) = topic_id {
        return Ok(Some(ForumRoute::Topic(topic_id)));
    }
    Ok(category_id.map(ForumRoute::Category))
}

fn channel_visible(channel_slugs: &[String], requested_channel: Option<&str>) -> bool {
    if channel_slugs.is_empty() {
        return true;
    }
    let Some(requested_channel) = normalize_channel_slug(requested_channel) else {
        return false;
    };
    channel_slugs.iter().any(|slug| {
        normalize_channel_slug(Some(slug.as_str())).as_deref() == Some(requested_channel.as_str())
    })
}

fn normalize_channel_slug(channel_slug: Option<&str>) -> Option<String> {
    channel_slug
        .map(str::trim)
        .filter(|slug| !slug.is_empty())
        .map(|slug| slug.to_ascii_lowercase())
}

fn matches_module_path(parsed: &Url, module: &str) -> bool {
    let mut segments = parsed
        .path_segments()
        .map(|items| items.filter(|item| !item.is_empty()).collect::<Vec<_>>())
        .unwrap_or_default();
    if segments.len() > 2
        && segments
            .first()
            .and_then(|item| rustok_api::normalize_locale_tag(item))
            .is_some()
        && segments.get(1) == Some(&"modules")
    {
        segments.remove(0);
    }

    segments.as_slice() == ["modules", module]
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
mod tests {
    use sea_orm::DbErr;

    use super::*;

    #[test]
    fn forum_route_contract_remains_id_based() {
        let topic_id = Uuid::new_v4();
        let category_id = Uuid::new_v4();
        assert!(
            parse_forum_route("/modules/forum?topic=welcome")
                .unwrap()
                .is_none()
        );
        assert!(parse_forum_route("/forum/welcome").unwrap().is_none());
        assert!(matches!(
            parse_forum_route(format!("/modules/forum?topic={topic_id}").as_str()).unwrap(),
            Some(ForumRoute::Topic(id)) if id == topic_id
        ));
        assert!(matches!(
            parse_forum_route(
                format!("/en/modules/forum?category={category_id}").as_str()
            )
            .unwrap(),
            Some(ForumRoute::Category(id)) if id == category_id
        ));
    }

    #[test]
    fn only_not_found_errors_become_empty_targets() {
        assert!(
            optional_topic(Err(ForumError::TopicNotFound(Uuid::new_v4())))
                .unwrap()
                .is_none()
        );
        assert!(
            optional_category(Err(ForumError::CategoryNotFound(Uuid::new_v4())))
                .unwrap()
                .is_none()
        );
        assert!(
            optional_topic(Err(ForumError::Database(DbErr::Custom(
                "database unavailable".to_string()
            ))))
            .is_err()
        );
    }
}

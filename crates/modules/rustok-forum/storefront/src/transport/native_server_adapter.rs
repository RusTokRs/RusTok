use leptos::prelude::*;

use super::ForumAudience;
use super::graphql_adapter::ApiError;
use crate::model::{
    StorefrontForumData, StorefrontForumQuoteContent, StorefrontForumQuoteTargetKind,
};

#[cfg(feature = "ssr")]
const _: () = {
    assert!(
        crate::model::MAX_STOREFRONT_FORUM_CATEGORY_TREE_NODES
            == rustok_forum::MAX_FORUM_CATEGORY_TREE_NODES as usize
    );
    assert!(
        crate::model::MAX_STOREFRONT_FORUM_CATEGORY_TREE_DEPTH
            == rustok_forum::MAX_FORUM_CATEGORY_TREE_DEPTH
    );
};

#[cfg(feature = "ssr")]
use crate::model::{
    ForumCategoryConnection, ForumCategoryListItem, ForumMemberCard, ForumMemberProfileSummary,
    ForumMemberStats, ForumReplyDetail, ForumReplyPage, ForumTopicDetail, ForumTopicListItem,
    ForumTopicPage, bounded_forum_read_limit,
};

/// Storefront channel policy applies to guests and authenticated readers alike.
/// The tenant-bound check prevents a channel ID belonging to another tenant from
/// granting access to the current tenant's Forum storefront.
#[cfg(feature = "ssr")]
pub(super) async fn forum_channel_enabled(
    runtime: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
    request: &rustok_api::RequestContext,
) -> Result<bool, ServerFnError> {
    if tenant_id.is_nil() || tenant_id != request.tenant_id {
        return Ok(false);
    }
    if !forum_module_available(runtime, tenant_id).await? {
        return Ok(false);
    }
    rustok_forum::ForumChannelAvailability::from_host(runtime)
        .for_request(tenant_id, request)
        .await
        .map_err(|_| ServerFnError::new("Forum channel availability is temporarily unavailable"))
}

#[cfg(feature = "ssr")]
async fn forum_module_available(
    runtime: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
) -> Result<bool, ServerFnError> {
    if tenant_id.is_nil() {
        return Ok(false);
    }
    let unavailable = || ServerFnError::new("Forum module availability is temporarily unavailable");
    let reader = runtime
        .shared_get::<rustok_api::module_policy::SharedModuleEffectivePolicyReader>()
        .ok_or_else(unavailable)?;
    let policy = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        reader.0.resolve(tenant_id),
    )
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    Ok(policy
        .decisions
        .iter()
        .any(|decision| decision.module_slug == "forum" && decision.enabled))
}

/// Read the host's static-module-settings owner port for public audience reads.
/// Missing ports remain absent so the public owner fails closed, not to defaults.
#[cfg(feature = "ssr")]
pub(super) fn forum_settings_providers(
    runtime: &rustok_api::HostRuntimeContext,
) -> rustok_forum::ForumSettingsProviders {
    match runtime.shared_get::<rustok_api::SharedStaticModuleSettingsReader>() {
        Some(reader) => rustok_forum::ForumSettingsProviders::default().with_static_reader(reader),
        None => rustok_forum::ForumSettingsProviders::default(),
    }
}

/// Host composition hint from the same Forum owner policy used by engagement commands.
/// Missing settings authority is not evidence that reactions are disabled.
#[cfg(feature = "ssr")]
pub async fn forum_reactions_enabled_for_tenant(
    runtime: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
) -> Result<bool, ServerFnError> {
    let reader = runtime
        .shared_get::<rustok_api::SharedStaticModuleSettingsReader>()
        .ok_or_else(|| ServerFnError::new("Forum settings authority is unavailable"))?;
    let providers = rustok_forum::ForumSettingsProviders::default().with_static_reader(reader);
    rustok_forum::services::ForumEngagementMode::resolve(&providers, tenant_id)
        .await
        .map(|mode| mode.uses_reactions())
        .map_err(|_| ServerFnError::new("Forum engagement policy is unavailable"))
}

#[cfg(feature = "ssr")]
pub(super) fn forum_taxonomy_port(
    runtime: &rustok_api::HostRuntimeContext,
) -> std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort> {
    runtime
        .shared_get::<std::sync::Arc<dyn rustok_forum::ForumTaxonomyPort>>()
        .unwrap_or_else(|| std::sync::Arc::new(rustok_forum::NoopForumTaxonomyPort))
}

#[cfg(feature = "ssr")]
pub(super) fn selected_topic_filter(
    mut filter: rustok_forum::ListTopicsFilter,
    selection: crate::model::ForumTopicSelection,
) -> rustok_forum::ListTopicsFilter {
    filter.search = selection.search;
    filter.tag_id = selection.tag_id;
    filter.order = match selection.order {
        crate::model::ForumTopicFeedOrder::Latest => rustok_forum::ForumTopicListOrder::Latest,
        crate::model::ForumTopicFeedOrder::Top => rustok_forum::ForumTopicListOrder::Top,
    };
    filter.solved_only = selection.solved_only;
    filter
}

pub async fn fetch_storefront_forum_server(
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
) -> Result<StorefrontForumData, ApiError> {
    storefront_forum_native(
        selected_category_id,
        selected_topic_id,
        locale,
        selection,
        None,
    )
    .await
    .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn mark_storefront_topic_read_server(
    topic_id: String,
    locale: Option<String>,
) -> Result<(), ApiError> {
    storefront_topic_mark_read_native(topic_id, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(prefix = "/api/fn", endpoint = "forum/storefront-data")]
async fn storefront_forum_native(
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
    audience: Option<ForumAudience>,
) -> Result<StorefrontForumData, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{
            HostRuntimeContext, OptionalAuthContext, Permission, RequestContext,
            SharedStaticModuleSettingsReader, SharedStaticModuleSettingsTransactionReader,
            TenantContext, has_any_effective_permission,
        };
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::services::user_stats::ForumMemberCardService;
        use rustok_forum::{
            CategoryTreeQuery, ForumCategoryAudienceReadService, ForumCategoryReadOperation,
            ForumCategoryReadTransport, ForumReplyAudienceReadService, ForumReplyReadOperation,
            ForumReplyReadTransport, ForumSettingsProviders, ForumStorefrontReadStateService,
            ForumTopicAudienceListService, ForumTopicAudienceReadService, ForumTopicReadOperation,
            ForumTopicReadTransport, ListRepliesFilter, ListTopicsFilter, ReplyStatus,
            SharedForumAudienceFactsPort, category_read_audience_port_context,
            reply_read_audience_port_context, topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        let storage = rustok_api::StorageScope::admitted(&tenant, auth.as_ref(), None)
            .map_err(ServerFnError::new)?;
        if audience
            .as_ref()
            .is_some_and(|audience| !audience.admits(auth.as_ref(), &tenant))
        {
            return Err(ServerFnError::new("Forum session unavailable"));
        }
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, tenant.id, &request).await? {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-data requires TransactionalEventBus in host runtime context",
                )
            })?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let publication = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            locale.as_deref(),
        )
        .ok_or_else(|| ServerFnError::new("Forum publication language is unavailable"))?;
        let effective_locale = publication.requested().to_owned();
        let default_locale = publication.default_locale();
        let db = runtime_ctx.db_clone();
        let audience_facts = runtime_ctx.shared_get::<SharedForumAudienceFactsPort>();
        // Page sizes are the tenant's own settings, resolved through the owner accessor the
        // REST and GraphQL transports use: the widget must not freeze a constant that skips a
        // configured `topics_per_page` / `replies_per_page`. Only an empty reader pair
        // yields owner defaults; incomplete capabilities remain visible to the owner.
        let settings_providers = ForumSettingsProviders::from_optional_readers(
            runtime_ctx.shared_get::<SharedStaticModuleSettingsReader>(),
            runtime_ctx.shared_get::<SharedStaticModuleSettingsTransactionReader>(),
        );
        let topics_per_page = settings_providers
            .default_topics_per_page(tenant.id)
            .await
            .map_err(server_error)?;
        let replies_per_page = settings_providers
            .default_replies_per_page(tenant.id)
            .await
            .map_err(server_error)?;
        let category_audience_service = match audience_facts.clone() {
            Some(facts) => ForumCategoryAudienceReadService::with_audience_facts(db.clone(), facts),
            None => ForumCategoryAudienceReadService::new(db.clone()),
        }
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers.clone())
        .with_publication_locales(publication.policy());
        let topic_audience_service = match audience_facts.clone() {
            Some(facts) => ForumTopicAudienceReadService::with_audience_facts(
                db.clone(),
                event_bus.clone(),
                facts,
            ),
            None => ForumTopicAudienceReadService::new(db.clone(), event_bus.clone()),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers.clone())
        .with_publication_locales(publication.policy());
        let topic_audience_list_service = match audience_facts.clone() {
            Some(facts) => ForumTopicAudienceListService::with_audience_facts(
                db.clone(),
                event_bus.clone(),
                facts,
            ),
            None => ForumTopicAudienceListService::new(db.clone(), event_bus.clone()),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers.clone())
        .with_list_publication(publication.policy());
        let reply_audience_service = match audience_facts.clone() {
            Some(facts) => ForumReplyAudienceReadService::with_audience_facts(
                db.clone(),
                event_bus.clone(),
                facts,
            ),
            None => ForumReplyAudienceReadService::new(db.clone(), event_bus.clone()),
        }
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers.clone())
        .with_publication_locales(publication.policy());
        let read_state_service = match audience_facts {
            Some(facts) => ForumStorefrontReadStateService::with_audience_facts(
                db.clone(),
                event_bus.clone(),
                facts,
            ),
            None => ForumStorefrontReadStateService::new(db.clone(), event_bus.clone()),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers.clone())
        .with_list_publication(publication.policy());
        let channel_slug = request.channel_slug.as_deref();

        let category_tree = if let Some(auth) = auth.as_ref() {
            let security =
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
            let audience_context = category_read_audience_port_context(
                ForumCategoryReadTransport::NativeServer,
                ForumCategoryReadOperation::CategoryTree,
                tenant.id,
                auth,
                Some(&request),
                effective_locale.as_str(),
            )
            .map_err(server_error)?;
            category_audience_service
                .tree_authenticated_owner_visible_with_audience_context(
                    storage,
                    security,
                    audience_context,
                    CategoryTreeQuery {
                        locale: Some(effective_locale.clone()),
                        fallback_locale: Some(default_locale.to_owned()),
                    },
                )
                .await
                .map_err(server_error)?
        } else {
            category_audience_service
                .tree_public_storefront_visible_with_locale_fallback(
                    storage,
                    effective_locale.as_str(),
                    Some(default_locale),
                )
                .await
                .map_err(server_error)?
        };
        let categories_total = u64::from(category_tree.total_nodes);
        let mut categories = Vec::with_capacity(categories_total as usize);
        let mut images = rustok_forum::category_images::resolve_tree_images_from_host(
            &runtime_ctx,
            tenant.id,
            &effective_locale,
            channel_slug,
            &category_tree.roots,
        )
        .await;
        flatten_category_tree(category_tree.roots, &mut categories, &mut images);
        if categories.len() != categories_total as usize {
            return Err(ServerFnError::new(
                "Forum category tree response is incomplete",
            ));
        }

        let requested_topic_id = parse_optional_uuid(selected_topic_id.as_deref(), "topic_id")?;
        let mut selected_topic = match requested_topic_id {
            Some(topic_id) => {
                load_audience_visible_topic(
                    &topic_audience_service,
                    storage,
                    auth.as_ref(),
                    &request,
                    topic_id,
                    effective_locale.as_str(),
                    default_locale,
                )
                .await?
            }
            None => None,
        };

        let requested_category_id =
            parse_optional_uuid(selected_category_id.as_deref(), "category_id")?;
        let category_candidate_id = requested_category_id
            .or_else(|| selected_topic.as_ref().map(|topic| topic.category_id));
        let exact_selected_category = match category_candidate_id {
            Some(category_id) => {
                load_audience_visible_category(
                    &category_audience_service,
                    storage,
                    auth.as_ref(),
                    &request,
                    category_id,
                    effective_locale.as_str(),
                    default_locale,
                )
                .await?
            }
            None => None,
        };
        // An unscoped feed must remain all topics. Only an explicitly requested
        // or topic-derived, audience-visible category can narrow the owner read.
        let resolved_category_id = exact_selected_category.as_ref().map(|category| category.id);
        let topic_filter = ListTopicsFilter {
            search: None,
            order: Default::default(),
            solved_only: false,
            tag_id: None,
            category_id: resolved_category_id,
            status: None,
            locale: Some(effective_locale.clone()),
            after: None,
            per_page: topics_per_page,
        };
        let topic_filter = selected_topic_filter(topic_filter, selection.clone());

        let (mut topic_items, topics_next_cursor, first_topic_id, read_state_available) =
            if let Some(auth) = auth.as_ref() {
                let security = SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                );
                let audience_context = topic_read_audience_port_context(
                    ForumTopicReadTransport::NativeServer,
                    ForumTopicReadOperation::TopicList,
                    tenant.id,
                    auth,
                    Some(&request),
                    effective_locale.as_str(),
                )
                .map_err(server_error)?;
                let page = read_state_service
                    .list_topics_with_unread_audience_visible(
                        rustok_api::StorageScope::admitted(&tenant, Some(auth), None)
                            .map_err(|_| ServerFnError::new("Forum storage admission refused"))?,
                        security,
                        audience_context,
                        topic_filter,
                        Some(default_locale),
                        selection.unread_only,
                    )
                    .await
                    .map_err(server_error)?;
                let first_topic_id = page.items.first().map(|item| item.topic.id);
                (
                    page.items
                        .into_iter()
                        .map(map_unread_topic)
                        .collect::<Vec<_>>(),
                    page.next_cursor,
                    first_topic_id,
                    true,
                )
            } else {
                if selection.unread_only {
                    return Err(ServerFnError::new(
                        "Forum read state is unavailable for this principal",
                    ));
                }
                let page = topic_audience_list_service
                    .list_public_storefront_visible_with_locale_fallback(
                        storage,
                        topic_filter,
                        Some(default_locale),
                        channel_slug,
                    )
                    .await
                    .map_err(server_error)?;
                let first_topic_id = page.items.first().map(|topic| topic.id);
                (
                    page.items
                        .into_iter()
                        .map(map_topic_list_item)
                        .collect::<Vec<_>>(),
                    page.next_cursor,
                    first_topic_id,
                    false,
                )
            };

        populate_topic_covers(
            &runtime_ctx,
            tenant.id,
            &effective_locale,
            channel_slug,
            &mut topic_items,
        )
        .await;
        let resolved_topic_id = requested_topic_id.or_else(|| {
            if selection.has_explicit_filter() {
                None
            } else {
                first_topic_id
            }
        });
        if selected_topic.is_none()
            && let Some(topic_id) = resolved_topic_id
        {
            selected_topic = load_audience_visible_topic(
                &topic_audience_service,
                storage,
                auth.as_ref(),
                &request,
                topic_id,
                effective_locale.as_str(),
                default_locale,
            )
            .await?;
        }

        let replies = if let Some(topic_id) = resolved_topic_id
            && selected_topic.is_some()
        {
            let approved_statuses = [ReplyStatus::Approved];
            let page = if let Some(auth) = auth.as_ref() {
                let security = SecurityContext::from_permission_snapshot(
                    Some(auth.user_id),
                    &auth.permissions,
                );
                let audience_context = reply_read_audience_port_context(
                    ForumReplyReadTransport::NativeServer,
                    ForumReplyReadOperation::ReplyList,
                    tenant.id,
                    auth,
                    Some(&request),
                    effective_locale.as_str(),
                )
                .map_err(server_error)?;
                reply_audience_service
                    .list_authenticated_storefront_visible_with_audience_context(
                        storage,
                        security,
                        audience_context,
                        topic_id,
                        ListRepliesFilter {
                            locale: Some(effective_locale.clone()),
                            after: None,
                            per_page: replies_per_page,
                        },
                        Some(default_locale),
                        Some(&approved_statuses),
                    )
                    .await
                    .map_err(server_error)?
            } else {
                reply_audience_service
                    .list_public_storefront_visible_with_locale_fallback(
                        storage,
                        topic_id,
                        ListRepliesFilter {
                            locale: Some(effective_locale.clone()),
                            after: None,
                            per_page: replies_per_page,
                        },
                        Some(default_locale),
                        channel_slug,
                        Some(&approved_statuses),
                    )
                    .await
                    .map_err(server_error)?
            };
            ForumReplyPage {
                items: page.items.into_iter().map(map_reply).collect(),
                next_cursor: page.next_cursor,
            }
        } else {
            empty_replies()
        };
        let mut selected_topic_covers = rustok_forum::topic_covers::resolve_topic_covers_from_host(
            &runtime_ctx,
            tenant.id,
            &effective_locale,
            channel_slug,
            selected_topic
                .iter()
                .map(|topic| (topic.id, topic.effective_locale.clone()))
                .collect(),
        )
        .await;
        let selected_topic = selected_topic.map(|topic| {
            let can_manage_solution =
                rustok_forum::ModerationService::can_manage_solution_as_author(
                    storage,
                    &topic,
                    auth.as_ref(),
                );
            let can_manage_cover =
                rustok_forum::ForumAttachmentRelationService::can_manage_cover_as_author(
                    tenant.id,
                    &topic,
                    auth.as_ref(),
                );
            let cover_url = selected_topic_covers.remove(&topic.id);
            let mut detail = map_topic_detail(topic, can_manage_solution, can_manage_cover);
            detail.cover_url = cover_url;
            detail
        });
        let may_read_member_cards = auth.as_ref().is_some_and(|auth| {
            has_any_effective_permission(&auth.permissions, &[Permission::FORUM_TOPICS_READ])
        });
        let member_card_user_ids = if may_read_member_cards {
            storefront_author_ids(&topic_items, selected_topic.as_ref(), &replies)?
        } else {
            Vec::new()
        };
        let member_cards = if member_card_user_ids.is_empty() {
            Vec::new()
        } else {
            ForumMemberCardService::from_host(&runtime_ctx)
                .with_avatar_channel(channel_slug)
                .read_for_audience(
                    tenant.id,
                    storefront_member_card_audience(auth.as_ref()),
                    &member_card_user_ids,
                    Some(effective_locale.as_str()),
                    Some(default_locale),
                )
                .await
                .map_err(server_error)?
                .into_iter()
                .map(map_member_card)
                .collect()
        };

        Ok(StorefrontForumData {
            topic_selection: selection,
            categories: ForumCategoryConnection {
                items: categories,
                total: categories_total,
            },
            topics: ForumTopicPage {
                items: topic_items,
                next_cursor: topics_next_cursor,
            },
            selected_category_id: resolved_category_id.map(|id| id.to_string()),
            selected_topic_id: resolved_topic_id.map(|id| id.to_string()),
            selected_topic,
            replies,
            member_cards,
            read_state_available,
        })
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
            audience,
        );
        Err(ServerFnError::new(
            "forum/storefront-data requires the `ssr` feature",
        ))
    }
}

pub(crate) async fn fetch_storefront_forum_scoped_server(
    audience: ForumAudience,
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
) -> Result<StorefrontForumData, ApiError> {
    let result = if audience.is_authenticated() {
        storefront_forum_authenticated_native(
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
            audience,
        )
        .await
    } else {
        storefront_forum_native(
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
            Some(audience),
        )
        .await
    };
    result.map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-data-authenticated",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_forum_authenticated_native(
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    locale: Option<String>,
    selection: crate::model::ForumTopicSelection,
    audience: ForumAudience,
) -> Result<StorefrontForumData, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        if !audience.is_authenticated() {
            return Err(ServerFnError::new("Forum session unavailable"));
        }
        storefront_forum_native(
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
            Some(audience),
        )
        .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (
            selected_category_id,
            selected_topic_id,
            locale,
            selection,
            audience,
        );
        Err(ServerFnError::new("Forum session unavailable"))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-topic-read",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_topic_mark_read_native(
    topic_id: String,
    locale: Option<String>,
) -> Result<(), ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::{
            ForumError, ForumStorefrontReadStateService, ForumTopicReadOperation,
            ForumTopicReadTransport, SharedForumAudienceFactsPort,
            topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .ok_or_else(|| ServerFnError::new("Authentication required"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, tenant.id, &request).await? {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-topic-read requires TransactionalEventBus in host runtime context",
                )
            })?;
        let topic_id = uuid::Uuid::parse_str(topic_id.trim())
            .map_err(|_| ServerFnError::new("topic_id must be a valid UUID"))?;
        let effective_locale = normalize_locale(
            locale
                .as_deref()
                .or(Some(request.locale.as_str()))
                .or(Some(tenant.default_locale.as_str())),
        );
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::MarkRead,
            tenant.id,
            &auth,
            Some(&request),
            effective_locale.as_str(),
        )
        .map_err(server_error)?;
        let db = runtime_ctx.db_clone();
        let service = match runtime_ctx.shared_get::<SharedForumAudienceFactsPort>() {
            Some(facts) => {
                ForumStorefrontReadStateService::with_audience_facts(db, event_bus, facts)
            }
            None => ForumStorefrontReadStateService::new(db, event_bus),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx));
        match service
            .mark_topic_read_current_audience_visible(
                rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                    .map_err(|_| ServerFnError::new("Forum storage admission refused"))?,
                topic_id,
                security,
                audience_context,
                Some(tenant.default_locale.as_str()),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(ForumError::TopicNotFound(_)) => {
                Err(ServerFnError::new("Forum topic is unavailable"))
            }
            Err(error) => Err(server_error(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (topic_id, locale);
        Err(ServerFnError::new(
            "forum/storefront-topic-read requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
pub(super) fn normalize_locale(value: Option<&str>) -> String {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(rustok_api::PLATFORM_FALLBACK_LOCALE)
        .to_string()
}

#[cfg(feature = "ssr")]
pub(super) fn parse_optional_uuid(
    value: Option<&str>,
    field: &str,
) -> Result<Option<uuid::Uuid>, ServerFnError> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            uuid::Uuid::parse_str(value)
                .map_err(|_| ServerFnError::new(format!("{field} must be a valid UUID")))
        })
        .transpose()
}

#[cfg(feature = "ssr")]
async fn load_audience_visible_category(
    service: &rustok_forum::ForumCategoryAudienceReadService,
    storage: rustok_api::StorageScope,
    auth: Option<&rustok_api::AuthContext>,
    request: &rustok_api::RequestContext,
    category_id: uuid::Uuid,
    locale: &str,
    fallback_locale: &str,
) -> Result<Option<rustok_forum::CategoryResponse>, ServerFnError> {
    if let Some(auth) = auth {
        let security = rustok_core::SecurityContext::from_permission_snapshot(
            Some(auth.user_id),
            &auth.permissions,
        );
        let context = rustok_forum::category_read_audience_port_context(
            rustok_forum::ForumCategoryReadTransport::NativeServer,
            rustok_forum::ForumCategoryReadOperation::SelectedCategory,
            storage.for_adapter(),
            auth,
            Some(request),
            locale,
        )
        .map_err(server_error)?;
        match service
            .get_authenticated_storefront_list_visible_with_audience_context(
                storage,
                security,
                context,
                category_id,
                Some(fallback_locale),
            )
            .await
        {
            Ok(category) => Ok(Some(category)),
            Err(rustok_forum::ForumError::CategoryNotFound(_)) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    } else {
        match service
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                category_id,
                locale,
                Some(fallback_locale),
            )
            .await
        {
            Ok(category) => Ok(Some(category)),
            Err(rustok_forum::ForumError::CategoryNotFound(_)) => Ok(None),
            Err(error) => Err(server_error(error)),
        }
    }
}

#[cfg(feature = "ssr")]
async fn load_audience_visible_topic(
    service: &rustok_forum::ForumTopicAudienceReadService,
    storage: rustok_api::StorageScope,
    auth: Option<&rustok_api::AuthContext>,
    request: &rustok_api::RequestContext,
    topic_id: uuid::Uuid,
    locale: &str,
    fallback_locale: &str,
) -> Result<Option<rustok_forum::TopicResponse>, ServerFnError> {
    if let Some(auth) = auth {
        let security = rustok_core::SecurityContext::from_permission_snapshot(
            Some(auth.user_id),
            &auth.permissions,
        );
        let context = rustok_forum::topic_read_audience_port_context(
            rustok_forum::ForumTopicReadTransport::NativeServer,
            rustok_forum::ForumTopicReadOperation::SelectedTopic,
            storage.for_adapter(),
            auth,
            Some(request),
            locale,
        )
        .map_err(server_error)?;
        service
            .get_authenticated_storefront_visible_with_audience_context(
                storage,
                security,
                context,
                topic_id,
                Some(fallback_locale),
            )
            .await
            .map_err(server_error)
    } else {
        service
            .get_public_storefront_visible_with_locale_fallback(
                storage,
                topic_id,
                locale,
                Some(fallback_locale),
                request.channel_slug.as_deref(),
            )
            .await
            .map_err(server_error)
    }
}

#[cfg(feature = "ssr")]
fn storefront_member_card_audience(
    auth: Option<&rustok_api::AuthContext>,
) -> rustok_forum::services::user_stats::ForumMemberCardAudience {
    use rustok_forum::services::user_stats::ForumMemberCardAudience;

    match auth {
        None => ForumMemberCardAudience::Anonymous,
        Some(auth) if auth.is_service_principal() => {
            ForumMemberCardAudience::TrustedService { actor_id: None }
        }
        Some(auth) => ForumMemberCardAudience::Authenticated {
            actor_id: auth.user_id,
        },
    }
}

#[cfg(feature = "ssr")]
fn storefront_author_ids(
    topics: &[ForumTopicListItem],
    selected_topic: Option<&ForumTopicDetail>,
    replies: &ForumReplyPage,
) -> Result<Vec<uuid::Uuid>, ServerFnError> {
    let mut seen = std::collections::HashSet::new();
    let mut user_ids = Vec::new();
    for author_id in topics
        .iter()
        .filter_map(|topic| topic.author_id.as_deref())
        .chain(selected_topic.and_then(|topic| topic.author_id.as_deref()))
        .chain(
            replies
                .items
                .iter()
                .filter_map(|reply| reply.author_id.as_deref()),
        )
    {
        let user_id = uuid::Uuid::parse_str(author_id)
            .map_err(|_| ServerFnError::new("Forum storefront author ID is invalid"))?;
        if seen.insert(user_id) {
            user_ids.push(user_id);
        }
    }
    Ok(user_ids)
}

#[cfg(feature = "ssr")]
fn map_member_card(value: rustok_forum::services::user_stats::ForumMemberCard) -> ForumMemberCard {
    ForumMemberCard {
        user_id: value.user_id.to_string(),
        avatar_url: value.avatar_url,
        profile: ForumMemberProfileSummary {
            user_id: value.profile.user_id.to_string(),
            handle: value.profile.handle,
            display_name: value.profile.display_name,
            tags: value.profile.tags,
            avatar_media_id: value.profile.avatar_media_id.map(|id| id.to_string()),
            preferred_locale: value.profile.preferred_locale,
        },
        forum_stats: ForumMemberStats {
            topic_count: value.forum_stats.topic_count,
            reply_count: value.forum_stats.reply_count,
            solution_count: value.forum_stats.solution_count,
        },
    }
}

#[cfg(feature = "ssr")]
pub(super) async fn populate_topic_covers(
    host: &rustok_api::HostRuntimeContext,
    tenant_id: uuid::Uuid,
    locale: &str,
    channel: Option<&str>,
    topics: &mut [ForumTopicListItem],
) {
    let mut covers = rustok_forum::topic_covers::resolve_topic_covers_from_host(
        host,
        tenant_id,
        locale,
        channel,
        topics
            .iter()
            .filter_map(|topic| {
                uuid::Uuid::parse_str(&topic.id)
                    .ok()
                    .map(|id| (id, topic.effective_locale.clone()))
            })
            .collect(),
    )
    .await;
    for topic in topics {
        topic.cover_url = uuid::Uuid::parse_str(&topic.id)
            .ok()
            .and_then(|id| covers.remove(&id));
    }
}

#[cfg(feature = "ssr")]
pub(super) fn map_topic_list_item(value: rustok_forum::TopicListItem) -> ForumTopicListItem {
    ForumTopicListItem {
        id: value.id.to_string(),
        cover_url: None,
        effective_locale: value.effective_locale,
        category_id: value.category_id.to_string(),
        author_id: value.author_id.map(|id| id.to_string()),
        title: value.title,
        slug: value.slug,
        tag_terms: value
            .tag_terms
            .into_iter()
            .map(|tag| crate::model::ForumTopicTag {
                id: tag.id,
                name: tag.name,
            })
            .collect(),
        status: value.status,
        is_pinned: value.is_pinned,
        is_locked: value.is_locked,
        reply_count: value.reply_count,
        created_at: value.created_at,
        read_state_explicit: None,
        last_read_position: None,
        last_read_revision: None,
        unread_count: None,
        has_unread_topic_revision: None,
        is_unread: None,
        solution_reply_id: value.solution_reply_id.map(|id| id.to_string()),
        vote_score: Some(value.vote_score),
    }
}

#[cfg(feature = "ssr")]
pub(super) fn map_unread_topic(
    value: rustok_forum::ForumStorefrontUnreadTopic,
) -> ForumTopicListItem {
    ForumTopicListItem {
        id: value.topic.id.to_string(),
        cover_url: None,
        effective_locale: value.topic.effective_locale,
        category_id: value.topic.category_id.to_string(),
        author_id: value.topic.author_id.map(|id| id.to_string()),
        title: value.topic.title,
        slug: value.topic.slug,
        tag_terms: value
            .topic
            .tag_terms
            .into_iter()
            .map(|tag| crate::model::ForumTopicTag {
                id: tag.id,
                name: tag.name,
            })
            .collect(),
        status: value.topic.status,
        is_pinned: value.topic.is_pinned,
        is_locked: value.topic.is_locked,
        reply_count: value.topic.reply_count,
        created_at: value.topic.created_at,
        read_state_explicit: Some(value.read_state_explicit),
        last_read_position: Some(value.last_read_position),
        last_read_revision: Some(value.last_read_revision),
        unread_count: Some(value.unread_count),
        has_unread_topic_revision: Some(value.has_unread_topic_revision),
        is_unread: Some(value.is_unread),
        solution_reply_id: value.topic.solution_reply_id.map(|id| id.to_string()),
        vote_score: Some(value.topic.vote_score),
    }
}

#[cfg(feature = "ssr")]
fn map_topic_detail(
    value: rustok_forum::TopicResponse,
    can_manage_solution: bool,
    can_manage_cover: bool,
) -> ForumTopicDetail {
    ForumTopicDetail {
        id: value.id.to_string(),
        cover_url: None,
        quote_revision_id: value.quote_revision_id,
        saved_quotes: value
            .saved_quotes
            .into_iter()
            .map(
                |reference| crate::model::StorefrontForumSavedQuoteReference {
                    target_kind: reference.target_kind,
                    target_id: reference.target_id.to_string(),
                    revision_id: reference.revision_id,
                    locale: reference.locale,
                },
            )
            .collect(),
        effective_locale: value.effective_locale,
        available_locales: value.available_locales,
        category_id: value.category_id.to_string(),
        author_id: value.author_id.map(|id| id.to_string()),
        title: value.title,
        slug: value.slug,
        body: value.body,
        body_plain_text: value.body_plain_text,
        solution_reply_id: value.solution_reply_id.map(|id| id.to_string()),
        can_manage_solution,
        can_manage_cover,
        status: value.status,
        tag_terms: value
            .tag_terms
            .into_iter()
            .map(|tag| crate::model::ForumTopicTag {
                id: tag.id,
                name: tag.name,
            })
            .collect(),
        is_pinned: value.is_pinned,
        is_locked: value.is_locked,
        reply_count: value.reply_count,
        created_at: value.created_at,
        updated_at: value.updated_at,
    }
}

#[cfg(feature = "ssr")]
pub(super) fn map_reply(value: rustok_forum::ReplyResponse) -> ForumReplyDetail {
    ForumReplyDetail {
        id: value.id.to_string(),
        quote_revision_id: value.quote_revision_id,
        saved_quotes: value
            .saved_quotes
            .into_iter()
            .map(
                |reference| crate::model::StorefrontForumSavedQuoteReference {
                    target_kind: reference.target_kind,
                    target_id: reference.target_id.to_string(),
                    revision_id: reference.revision_id,
                    locale: reference.locale,
                },
            )
            .collect(),
        effective_locale: value.effective_locale,
        topic_id: value.topic_id.to_string(),
        author_id: value.author_id.map(|id| id.to_string()),
        content: value.content,
        content_plain_text: value.content_plain_text,
        status: value.status,
        parent_reply_id: value.parent_reply_id.map(|id| id.to_string()),
        is_solution: value.is_solution,
        created_at: value.created_at,
        updated_at: value.updated_at,
    }
}

#[cfg(feature = "ssr")]
fn empty_replies() -> ForumReplyPage {
    ForumReplyPage {
        items: Vec::new(),
        next_cursor: None,
    }
}

#[cfg(feature = "ssr")]
pub(super) fn server_error(error: impl std::fmt::Display) -> ServerFnError {
    ServerFnError::new(error.to_string())
}

pub async fn mark_storefront_category_read_server(
    category_id: String,
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<super::StorefrontForumBulkReadResult, ApiError> {
    storefront_category_mark_read_native(category_id, cursor, limit, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn mark_all_storefront_topics_read_server(
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<super::StorefrontForumBulkReadResult, ApiError> {
    storefront_all_topics_mark_read_native(cursor, limit, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-category-read",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_category_mark_read_native(
    category_id: String,
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<super::StorefrontForumBulkReadResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::{
            ForumError, ForumStorefrontReadStateService, ForumTopicReadOperation,
            ForumTopicReadTransport, MarkForumTopicsReadBatchInput, SharedForumAudienceFactsPort,
            topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .ok_or_else(|| ServerFnError::new("Authentication required"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !super::native_server_adapter::forum_channel_enabled(&runtime_ctx, tenant.id, &request)
            .await?
        {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-category-read requires TransactionalEventBus in host runtime context",
                )
            })?;
        let category_id = uuid::Uuid::parse_str(category_id.trim())
            .map_err(|_| ServerFnError::new("category_id must be a valid UUID"))?;
        let effective_locale = normalize_locale(
            locale
                .as_deref()
                .or(Some(request.locale.as_str()))
                .or(Some(tenant.default_locale.as_str())),
        );
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::MarkCategoryRead,
            tenant.id,
            &auth,
            Some(&request),
            effective_locale.as_str(),
        )
        .map_err(server_error)?;
        let db = runtime_ctx.db_clone();
        let service = match runtime_ctx.shared_get::<SharedForumAudienceFactsPort>() {
            Some(facts) => {
                ForumStorefrontReadStateService::with_audience_facts(db, event_bus, facts)
            }
            None => ForumStorefrontReadStateService::new(db, event_bus),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx));
        let result = match service
            .mark_category_read_audience_visible(
                rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                    .map_err(|_| ServerFnError::new("Forum storage admission refused"))?,
                category_id,
                security,
                audience_context,
                MarkForumTopicsReadBatchInput {
                    cursor,
                    limit: limit.map(|v| bounded_forum_read_limit(Some(v))),
                },
            )
            .await
        {
            Ok(result) => result,
            Err(ForumError::CategoryNotFound(_)) => {
                return Err(ServerFnError::new("Forum category is unavailable"));
            }
            Err(error) => return Err(server_error(error)),
        };
        Ok(map_storefront_bulk_read_result(result))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (category_id, cursor, limit, locale);
        Err(ServerFnError::new(
            "forum/storefront-category-read requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-all-read",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_all_topics_mark_read_native(
    cursor: Option<String>,
    limit: Option<u64>,
    locale: Option<String>,
) -> Result<super::StorefrontForumBulkReadResult, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::{
            ForumStorefrontReadStateService, ForumTopicReadOperation, ForumTopicReadTransport,
            MarkForumTopicsReadBatchInput, SharedForumAudienceFactsPort,
            topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .ok_or_else(|| ServerFnError::new("Authentication required"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !super::native_server_adapter::forum_channel_enabled(&runtime_ctx, tenant.id, &request)
            .await?
        {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-all-read requires TransactionalEventBus in host runtime context",
                )
            })?;
        let effective_locale = normalize_locale(
            locale
                .as_deref()
                .or(Some(request.locale.as_str()))
                .or(Some(tenant.default_locale.as_str())),
        );
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::MarkAllRead,
            tenant.id,
            &auth,
            Some(&request),
            effective_locale.as_str(),
        )
        .map_err(server_error)?;
        let db = runtime_ctx.db_clone();
        let service = match runtime_ctx.shared_get::<SharedForumAudienceFactsPort>() {
            Some(facts) => {
                ForumStorefrontReadStateService::with_audience_facts(db, event_bus, facts)
            }
            None => ForumStorefrontReadStateService::new(db, event_bus),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx));
        let result = service
            .mark_all_read_audience_visible(
                rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                    .map_err(|_| ServerFnError::new("Forum storage admission refused"))?,
                security,
                audience_context,
                MarkForumTopicsReadBatchInput {
                    cursor,
                    limit: limit.map(|v| bounded_forum_read_limit(Some(v))),
                },
            )
            .await
            .map_err(server_error)?;
        Ok(map_storefront_bulk_read_result(result))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (cursor, limit, locale);
        Err(ServerFnError::new(
            "forum/storefront-all-read requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn map_storefront_bulk_read_result(
    result: rustok_forum::MarkForumTopicsReadBatchResult,
) -> super::StorefrontForumBulkReadResult {
    super::StorefrontForumBulkReadResult {
        processed: result.processed,
        next_cursor: result.next_cursor,
        has_more: result.has_more,
        snapshot_at: result.snapshot_at,
    }
}

use crate::model::StorefrontForumCategoryRouteResolution;
#[cfg(feature = "ssr")]
use crate::model::{
    StorefrontForumCategoryRouteDescriptor, StorefrontForumCategoryRouteDisposition,
};

pub async fn resolve_storefront_category_route_server(
    locale: String,
    slug: String,
) -> Result<Option<StorefrontForumCategoryRouteResolution>, ApiError> {
    storefront_category_route_native(locale, slug)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(prefix = "/api/fn", endpoint = "forum/storefront-category-route")]
async fn storefront_category_route_native(
    locale: String,
    slug: String,
) -> Result<Option<StorefrontForumCategoryRouteResolution>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{
            HostRuntimeContext, OptionalAuthContext, RequestContext, StorageScope, TenantContext,
        };
        use rustok_core::SecurityContext;
        use rustok_forum::{
            ForumCategoryAudienceReadService, ForumCategoryReadOperation,
            ForumCategoryReadTransport, ForumCategoryRouteService, ForumError,
            SharedForumAudienceFactsPort, category_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        let storage =
            StorageScope::admitted(&tenant, auth.as_ref(), None).map_err(ServerFnError::new)?;
        rustok_forum::topic_read_transport::validate_forum_read_context(
            storage.for_adapter(),
            auth.as_ref(),
            Some(&request),
        )
        .map_err(server_error)?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let Some(publication) = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            Some(&locale),
        ) else {
            return Ok(None);
        };
        let locale = publication.requested().to_owned();
        let default_locale = publication.default_locale();
        let db = runtime_ctx.db_clone();
        let settings_providers =
            super::native_server_adapter::forum_settings_providers(&runtime_ctx);
        if auth.is_none()
            && !settings_providers
                .anonymous_reading_allowed(storage.for_adapter())
                .await
                .map_err(server_error)?
        {
            return Ok(None);
        }

        if !super::native_server_adapter::forum_channel_enabled(
            &runtime_ctx,
            storage.for_adapter(),
            &request,
        )
        .await?
        {
            return Ok(None);
        }

        let route_service =
            ForumCategoryRouteService::new(db.clone()).with_port(forum_taxonomy_port(&runtime_ctx));
        let resolution = match route_service
            .resolve(storage, &locale, &slug, Some(default_locale))
            .await
        {
            Ok(resolution) => resolution,
            Err(ForumError::CategoryNotFound(_)) | Err(ForumError::CategoryRouteNotFound) => {
                return Ok(None);
            }
            Err(error) => return Err(server_error(error)),
        };

        let Some(resolution) = publication
            .category_route(&route_service, storage, resolution)
            .await
            .map_err(server_error)?
        else {
            return Ok(None);
        };
        let service = match runtime_ctx.shared_get::<SharedForumAudienceFactsPort>() {
            Some(facts) => ForumCategoryAudienceReadService::with_audience_facts(db, facts),
            None => ForumCategoryAudienceReadService::new(db),
        }
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers)
        .with_publication_locales(publication.policy());
        let visible = if let Some(auth) = auth.as_ref() {
            let security =
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
            let context = category_read_audience_port_context(
                ForumCategoryReadTransport::NativeServer,
                ForumCategoryReadOperation::SelectedCategory,
                storage.for_adapter(),
                auth,
                Some(&request),
                resolution.canonical.locale.as_str(),
            )
            .map_err(server_error)?;
            service
                .get_authenticated_storefront_list_visible_with_audience_context(
                    storage,
                    security,
                    context,
                    resolution.canonical.category_id,
                    Some(default_locale),
                )
                .await
        } else {
            service
                .get_public_storefront_visible_with_locale_fallback(
                    storage,
                    resolution.canonical.category_id,
                    resolution.canonical.locale.as_str(),
                    Some(default_locale),
                )
                .await
        };

        match visible {
            Ok(category)
                if category.id == resolution.canonical.category_id
                    && category.effective_locale == resolution.canonical.locale
                    && publication.matches_canonical(
                        &category.effective_locale,
                        &category.available_locales,
                    ) =>
            {
                Ok(Some(map_native_category_route_resolution(resolution)))
            }
            Ok(_) => Ok(None),
            Err(ForumError::CategoryNotFound(_)) | Err(ForumError::CategoryRouteNotFound) => {
                Ok(None)
            }
            Err(error) => Err(server_error(error)),
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (locale, slug);
        Err(ServerFnError::new(
            "forum/storefront-category-route requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn map_native_category_route_resolution(
    resolution: rustok_forum::ForumCategoryRouteResolution,
) -> StorefrontForumCategoryRouteResolution {
    let disposition = match resolution.disposition {
        rustok_forum::ForumCategoryRouteDisposition::Canonical => {
            StorefrontForumCategoryRouteDisposition::Canonical
        }
        rustok_forum::ForumCategoryRouteDisposition::Redirect => {
            StorefrontForumCategoryRouteDisposition::Redirect
        }
    };
    StorefrontForumCategoryRouteResolution {
        requested_locale: resolution.requested_locale,
        requested_slug: resolution.requested_slug,
        disposition,
        canonical: StorefrontForumCategoryRouteDescriptor {
            category_id: resolution.canonical.category_id.to_string(),
            locale: resolution.canonical.locale,
            slug: resolution.canonical.slug,
            path: resolution.canonical.path,
        },
    }
}

use crate::model::StorefrontForumTopicRouteResolution;
#[cfg(feature = "ssr")]
use crate::model::{StorefrontForumTopicRouteDescriptor, StorefrontForumTopicRouteDisposition};

pub async fn resolve_storefront_topic_route_server(
    locale: String,
    short_id: String,
    slug: String,
) -> Result<Option<StorefrontForumTopicRouteResolution>, ApiError> {
    storefront_topic_route_native(locale, short_id, slug)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(prefix = "/api/fn", endpoint = "forum/storefront-topic-route")]
async fn storefront_topic_route_native(
    locale: String,
    short_id: String,
    slug: String,
) -> Result<Option<StorefrontForumTopicRouteResolution>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{
            HostRuntimeContext, OptionalAuthContext, RequestContext, StorageScope, TenantContext,
        };
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::services::ForumTopicRouteTombstoneVisibilityService;
        use rustok_forum::{
            ForumError, ForumTopicAudienceReadService, ForumTopicReadOperation,
            ForumTopicReadTransport, ForumTopicRouteDisposition, ForumTopicRouteService,
            SharedForumAudienceFactsPort, topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        let storage =
            StorageScope::admitted(&tenant, auth.as_ref(), None).map_err(ServerFnError::new)?;
        rustok_forum::topic_read_transport::validate_forum_read_context(
            storage.for_adapter(),
            auth.as_ref(),
            Some(&request),
        )
        .map_err(server_error)?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let Some(publication) = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            Some(&locale),
        ) else {
            return Ok(None);
        };
        let locale = publication.requested().to_owned();
        let default_locale = publication.default_locale();
        let db = runtime_ctx.db_clone();
        let settings_providers =
            super::native_server_adapter::forum_settings_providers(&runtime_ctx);
        if auth.is_none()
            && !settings_providers
                .anonymous_reading_allowed(storage.for_adapter())
                .await
                .map_err(server_error)?
        {
            return Ok(None);
        }
        if !super::native_server_adapter::forum_channel_enabled(
            &runtime_ctx,
            storage.for_adapter(),
            &request,
        )
        .await?
        {
            return Ok(None);
        }

        let route_service = ForumTopicRouteService::new(db.clone());
        let resolution = match route_service
            .resolve(storage, &locale, &short_id, &slug)
            .await
        {
            Ok(resolution) => resolution,
            Err(ForumError::TopicNotFound(_))
            | Err(ForumError::TopicDeleted)
            | Err(ForumError::TopicRouteNotFound) => return Ok(None),
            Err(error) => return Err(server_error(error)),
        };

        if resolution.disposition == ForumTopicRouteDisposition::Gone {
            let topic_id = resolution.requested_topic_id.ok_or_else(|| {
                ServerFnError::new(
                    "Forum gone route resolution did not provide its historical topic identity",
                )
            })?;
            let disclose = ForumTopicRouteTombstoneVisibilityService::new(db.clone())
                .can_disclose_public_gone(storage, topic_id, request.channel_slug.as_deref())
                .await
                .map_err(server_error)?;
            if !disclose {
                return Ok(None);
            }
            return map_native_topic_route_resolution(resolution);
        }

        let Some(resolution) = publication
            .topic_route(&route_service, storage, resolution)
            .await
            .map_err(server_error)?
        else {
            return Ok(None);
        };
        let canonical = resolution.canonical.as_ref().ok_or_else(|| {
            ServerFnError::new("Forum topic route resolution did not provide a canonical target")
        })?;
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-topic-route requires TransactionalEventBus in host runtime context",
                )
            })?;
        let service = match runtime_ctx.shared_get::<SharedForumAudienceFactsPort>() {
            Some(facts) => ForumTopicAudienceReadService::with_audience_facts(db, event_bus, facts),
            None => ForumTopicAudienceReadService::new(db, event_bus),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(settings_providers);
        let visible = if let Some(auth) = auth.as_ref() {
            let security =
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
            let context = topic_read_audience_port_context(
                ForumTopicReadTransport::NativeServer,
                ForumTopicReadOperation::SelectedTopic,
                storage.for_adapter(),
                auth,
                Some(&request),
                canonical.locale.as_str(),
            )
            .map_err(server_error)?;
            service
                .get_authenticated_storefront_visible_with_audience_context(
                    storage,
                    security,
                    context,
                    canonical.topic_id,
                    Some(default_locale),
                )
                .await
                .map_err(server_error)?
        } else {
            service
                .get_public_storefront_visible_with_locale_fallback(
                    storage,
                    canonical.topic_id,
                    canonical.locale.as_str(),
                    Some(default_locale),
                    request.channel_slug.as_deref(),
                )
                .await
                .map_err(server_error)?
        };
        if !visible.is_some_and(|topic| {
            topic.id == canonical.topic_id
                && topic.effective_locale == canonical.locale
                && publication.matches_canonical(&topic.effective_locale, &topic.available_locales)
        }) {
            return Ok(None);
        }

        map_native_topic_route_resolution(resolution)
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (locale, short_id, slug);
        Err(ServerFnError::new(
            "forum/storefront-topic-route requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn map_native_topic_route_resolution(
    resolution: rustok_forum::ForumTopicRouteResolution,
) -> Result<Option<StorefrontForumTopicRouteResolution>, ServerFnError> {
    let (disposition, canonical) = match resolution.disposition {
        rustok_forum::ForumTopicRouteDisposition::Canonical => (
            StorefrontForumTopicRouteDisposition::Canonical,
            Some(map_native_canonical_descriptor(
                resolution.canonical.ok_or_else(|| {
                    ServerFnError::new(
                        "Forum topic route resolution did not provide a canonical target",
                    )
                })?,
            )),
        ),
        rustok_forum::ForumTopicRouteDisposition::Redirect => (
            StorefrontForumTopicRouteDisposition::Redirect,
            Some(map_native_canonical_descriptor(
                resolution.canonical.ok_or_else(|| {
                    ServerFnError::new(
                        "Forum topic route resolution did not provide a canonical target",
                    )
                })?,
            )),
        ),
        rustok_forum::ForumTopicRouteDisposition::Gone => {
            if resolution.canonical.is_some() {
                return Err(ServerFnError::new(
                    "Forum gone route resolution unexpectedly provided a canonical target",
                ));
            }
            (StorefrontForumTopicRouteDisposition::Gone, None)
        }
    };

    Ok(Some(StorefrontForumTopicRouteResolution {
        requested_locale: resolution.requested_locale,
        requested_short_id: resolution.requested_short_id,
        requested_slug: resolution.requested_slug,
        disposition,
        canonical,
    }))
}

#[cfg(feature = "ssr")]
fn map_native_canonical_descriptor(
    canonical: rustok_forum::ForumTopicRouteDescriptor,
) -> StorefrontForumTopicRouteDescriptor {
    StorefrontForumTopicRouteDescriptor {
        topic_id: canonical.topic_id.to_string(),
        locale: canonical.locale,
        short_id: canonical.short_id,
        slug: canonical.slug,
        path: canonical.path,
    }
}

pub async fn fetch_storefront_topic_current_revision_server(
    topic_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ApiError> {
    storefront_topic_current_revision_native(topic_id, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn fetch_storefront_reply_current_revision_server(
    reply_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ApiError> {
    storefront_reply_current_revision_native(reply_id, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn fetch_storefront_quote_content_server(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, ApiError> {
    storefront_quote_content_native(target_kind, target_id, revision_id, locale, None)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn fetch_storefront_quote_content_owner_server(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, ApiError> {
    storefront_quote_content_owner_native(target_kind, target_id, revision_id, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn report_storefront_topic_server(
    topic_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, ApiError> {
    storefront_report_topic_native(topic_id, reason_code, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

pub async fn report_storefront_reply_server(
    reply_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, ApiError> {
    storefront_report_reply_native(reply_id, reason_code, locale)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-topic-current-revision"
)]
async fn storefront_topic_current_revision_native(
    topic_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::{
            ForumTopicAudienceReadService, RevisionService, SharedForumAudienceFactsPort,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        let storage = rustok_api::StorageScope::admitted(&tenant, auth.as_ref(), None)
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, storage.for_adapter(), &request).await? {
            return Ok(None);
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-topic-current-revision requires TransactionalEventBus in host runtime context",
                )
            })?;
        let topic_id = uuid::Uuid::parse_str(topic_id.trim())
            .map_err(|_| ServerFnError::new("topic_id must be a valid UUID"))?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let Some(publication) = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            locale.as_deref(),
        ) else {
            return Ok(None);
        };
        let db = runtime_ctx.db_clone();
        let audience_facts = runtime_ctx.shared_get::<SharedForumAudienceFactsPort>();
        let topic_audience_service = match audience_facts {
            Some(facts) => {
                ForumTopicAudienceReadService::with_audience_facts(db.clone(), event_bus, facts)
            }
            None => ForumTopicAudienceReadService::new(db.clone(), event_bus),
        }
        .with_flex_runtime(runtime_ctx.shared_get::<rustok_forum::ForumTopicFlexRuntime>())
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(super::native_server_adapter::forum_settings_providers(
            &runtime_ctx,
        ))
        .with_publication_locales(publication.policy());
        let topic = load_audience_visible_topic(
            &topic_audience_service,
            storage,
            auth.as_ref(),
            &request,
            topic_id,
            publication.requested(),
            publication.default_locale(),
        )
        .await?;
        let Some(topic) = topic else {
            return Ok(None);
        };
        let revision = RevisionService::new(db)
            .current_topic_revision(storage, topic.id)
            .await
            .map_err(server_error)?;
        Ok(Some(revision.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (topic_id, locale);
        Err(ServerFnError::new(
            "forum/storefront-topic-current-revision requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-reply-current-revision"
)]
async fn storefront_reply_current_revision_native(
    reply_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::SecurityContext;
        use rustok_core::events::TransactionalEventBus;
        use rustok_forum::{
            ForumReplyAudienceReadService, ForumReplyReadOperation, ForumReplyReadTransport,
            ReplyStatus, RevisionService, SharedForumAudienceFactsPort,
            reply_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        let storage = rustok_api::StorageScope::admitted(&tenant, auth.as_ref(), None)
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, tenant.id, &request).await? {
            return Ok(None);
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-reply-current-revision requires TransactionalEventBus in host runtime context",
                )
            })?;
        let reply_id = uuid::Uuid::parse_str(reply_id.trim())
            .map_err(|_| ServerFnError::new("reply_id must be a valid UUID"))?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let Some(publication) = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            locale.as_deref(),
        ) else {
            return Ok(None);
        };
        let effective_locale = publication.requested().to_owned();
        let db = runtime_ctx.db_clone();
        let audience_facts = runtime_ctx.shared_get::<SharedForumAudienceFactsPort>();
        let reply_audience_service = match audience_facts {
            Some(facts) => {
                ForumReplyAudienceReadService::with_audience_facts(db.clone(), event_bus, facts)
            }
            None => ForumReplyAudienceReadService::new(db.clone(), event_bus),
        }
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(super::native_server_adapter::forum_settings_providers(
            &runtime_ctx,
        ))
        .with_publication_locales(publication.policy());
        let approved_statuses = [ReplyStatus::Approved];
        let reply = if let Some(auth) = auth.as_ref() {
            let security =
                SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
            let context = reply_read_audience_port_context(
                ForumReplyReadTransport::NativeServer,
                ForumReplyReadOperation::SelectedReply,
                tenant.id,
                auth,
                Some(&request),
                effective_locale.as_str(),
            )
            .map_err(server_error)?;
            reply_audience_service
                .get_authenticated_storefront_visible_with_audience_context(
                    storage,
                    security,
                    context,
                    reply_id,
                    Some(publication.default_locale()),
                    Some(&approved_statuses),
                )
                .await
                .map_err(server_error)?
        } else {
            reply_audience_service
                .get_public_storefront_visible_with_locale_fallback(
                    storage,
                    reply_id,
                    effective_locale.as_str(),
                    Some(publication.default_locale()),
                    request.channel_slug.as_deref(),
                    Some(&approved_statuses),
                )
                .await
                .map_err(server_error)?
        };
        let Some(reply) = reply else {
            return Ok(None);
        };
        let revision = RevisionService::new(db)
            .current_reply_revision(storage, reply.id)
            .await
            .map_err(server_error)?;
        Ok(Some(revision.to_string()))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (reply_id, locale);
        Err(ServerFnError::new(
            "forum/storefront-reply-current-revision requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "forum/storefront-reply-quote-revision")]
async fn storefront_reply_quote_revision_native(
    reply_id: String,
    locale: Option<String>,
) -> Result<Option<String>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::events::TransactionalEventBus;
        use rustok_core::security_context_from_access_token;
        use rustok_forum::{
            ForumReplyAudienceReadService, ForumReplyReadOperation, ForumReplyReadTransport,
            ReplyStatus, SharedForumAudienceFactsPort, reply_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0;
        let storage = rustok_api::StorageScope::admitted(&tenant, auth.as_ref(), None)
            .map_err(ServerFnError::new)?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, tenant.id, &request).await? {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let event_bus = runtime_ctx
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| {
                ServerFnError::new(
                    "forum/storefront-reply-quote-revision requires TransactionalEventBus in host runtime context",
                )
            })?;
        let reply_id = uuid::Uuid::parse_str(reply_id.trim())
            .map_err(|_| ServerFnError::new("reply_id must be a valid UUID"))?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let Some(publication) = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            locale.as_deref(),
        ) else {
            return Ok(None);
        };
        let effective_locale = publication.requested().to_owned();
        let db = runtime_ctx.db_clone();
        let audience_facts = runtime_ctx.shared_get::<SharedForumAudienceFactsPort>();
        let reply_audience_service = match audience_facts {
            Some(facts) => {
                ForumReplyAudienceReadService::with_audience_facts(db.clone(), event_bus, facts)
            }
            None => ForumReplyAudienceReadService::new(db.clone(), event_bus),
        }
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .with_settings_providers(super::native_server_adapter::forum_settings_providers(
            &runtime_ctx,
        ))
        .with_publication_locales(publication.policy());
        let approved_statuses = [ReplyStatus::Approved];
        let reply = if let Some(auth) = auth.as_ref() {
            let security = security_context_from_access_token(
                auth.user_id,
                &auth.grant_type,
                &auth.permissions,
            );
            let context = reply_read_audience_port_context(
                ForumReplyReadTransport::NativeServer,
                ForumReplyReadOperation::SelectedReply,
                tenant.id,
                auth,
                Some(&request),
                effective_locale.as_str(),
            )
            .map_err(server_error)?;
            reply_audience_service
                .get_authenticated_storefront_visible_with_audience_context(
                    storage,
                    security,
                    context,
                    reply_id,
                    Some(publication.default_locale()),
                    Some(&approved_statuses),
                )
                .await
                .map_err(server_error)?
        } else {
            reply_audience_service
                .get_public_storefront_visible_with_locale_fallback(
                    storage,
                    reply_id,
                    effective_locale.as_str(),
                    Some(publication.default_locale()),
                    request.channel_slug.as_deref(),
                    Some(&approved_statuses),
                )
                .await
                .map_err(server_error)?
        };
        Ok(reply.and_then(|reply| reply.quote_revision_id))
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (reply_id, locale);
        Err(ServerFnError::new(
            "forum/storefront-reply-quote-revision requires the `ssr` feature",
        ))
    }
}

#[server(prefix = "/api/fn", endpoint = "forum/storefront-quote-content")]
async fn storefront_quote_content_native(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
    audience: Option<ForumAudience>,
) -> Result<Option<StorefrontForumQuoteContent>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        resolve_quote_content_native(target_kind, target_id, revision_id, locale, false, audience)
            .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (target_kind, target_id, revision_id, locale, audience);
        Err(ServerFnError::new(
            "forum/storefront-quote-content requires the `ssr` feature",
        ))
    }
}

pub(crate) async fn fetch_storefront_quote_content_scoped_server(
    audience: ForumAudience,
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, ApiError> {
    let result = if audience.is_authenticated() {
        storefront_quote_content_authenticated_native(
            target_kind,
            target_id,
            revision_id,
            locale,
            audience,
        )
        .await
    } else {
        storefront_quote_content_native(target_kind, target_id, revision_id, locale, Some(audience))
            .await
    };
    result.map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-quote-content-authenticated",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_quote_content_authenticated_native(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
    audience: ForumAudience,
) -> Result<Option<StorefrontForumQuoteContent>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        if !audience.is_authenticated() {
            return Err(ServerFnError::new("Forum session unavailable"));
        }
        storefront_quote_content_native(target_kind, target_id, revision_id, locale, Some(audience))
            .await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (target_kind, target_id, revision_id, locale, audience);
        Err(ServerFnError::new("Forum session unavailable"))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-quote-content-owner",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_quote_content_owner_native(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
) -> Result<Option<StorefrontForumQuoteContent>, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        resolve_quote_content_native(target_kind, target_id, revision_id, locale, true, None).await
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (target_kind, target_id, revision_id, locale);
        Err(ServerFnError::new(
            "forum/storefront-quote-content-owner requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
async fn resolve_quote_content_native(
    target_kind: StorefrontForumQuoteTargetKind,
    target_id: String,
    revision_id: i64,
    locale: String,
    owner_read: bool,
    audience: Option<ForumAudience>,
) -> Result<Option<StorefrontForumQuoteContent>, ServerFnError> {
    use rustok_api::{
        HostRuntimeContext, OptionalAuthContext, Permission, RequestContext, TenantContext,
        has_any_effective_permission, normalize_locale_tag,
    };
    use rustok_core::security_context_from_access_token;
    use rustok_forum::topic_read_transport::validate_quote_read_context;
    use rustok_forum::{
        ForumContentTarget, ForumQuoteContentReadService, ForumTopicReadOperation,
        ForumTopicReadTransport, SharedForumAudienceFactsPort, topic_read_audience_port_context,
    };

    let runtime = expect_context::<HostRuntimeContext>();
    let tenant = leptos_axum::extract::<TenantContext>()
        .await
        .map_err(ServerFnError::new)?;
    if tenant.id.is_nil() {
        return Err(ServerFnError::new("Invalid Forum tenant"));
    }
    if !forum_module_available(&runtime, tenant.id).await? {
        return Err(ServerFnError::new(
            "Module 'forum' is not enabled for this tenant",
        ));
    }
    let auth = leptos_axum::extract::<OptionalAuthContext>()
        .await
        .map_err(ServerFnError::new)?
        .0;
    if audience
        .as_ref()
        .is_some_and(|audience| !audience.admits(auth.as_ref(), &tenant))
    {
        return Err(ServerFnError::new("Forum session unavailable"));
    }
    let request = leptos_axum::extract::<RequestContext>()
        .await
        .map_err(ServerFnError::new)?;
    validate_quote_read_context(tenant.id, auth.as_ref(), Some(&request)).map_err(server_error)?;
    if !owner_read && !forum_channel_enabled(&runtime, tenant.id, &request).await? {
        return Err(ServerFnError::new(
            "The current Forum channel is unavailable",
        ));
    }
    let target_id = uuid::Uuid::parse_str(target_id.trim())
        .map_err(|_| ServerFnError::new("target_id must be a valid UUID"))?;
    let target = match target_kind {
        StorefrontForumQuoteTargetKind::Topic => ForumContentTarget::topic(target_id),
        StorefrontForumQuoteTargetKind::Reply => ForumContentTarget::reply(target_id),
    };
    let locale = normalize_locale_tag(locale.trim())
        .ok_or_else(|| ServerFnError::new("Quote content locale is invalid"))?;
    let publication = if owner_read {
        None
    } else {
        let storage = rustok_api::StorageScope::admitted(&tenant, auth.as_ref(), None)
            .map_err(ServerFnError::new)?;
        let admission = leptos_axum::extract::<rustok_api::SiteLocaleAdmission>()
            .await
            .ok();
        let Some(publication) = rustok_forum::ForumPublicationLocale::admit(
            storage,
            Some(&request),
            admission.as_ref(),
            Some(&locale),
        ) else {
            return Ok(None);
        };
        Some(publication)
    };
    let db = runtime.db_clone();
    let service =
        ForumQuoteContentReadService::new(db, runtime.shared_get::<SharedForumAudienceFactsPort>())
            .with_settings_providers(rustok_forum::ForumSettingsProviders::from_optional_readers(
                runtime.shared_get::<rustok_api::SharedStaticModuleSettingsReader>(),
                runtime.shared_get::<rustok_api::SharedStaticModuleSettingsTransactionReader>(),
            ))
            .with_taxonomy_port(forum_taxonomy_port(&runtime))
            .with_publication_locales(
                publication
                    .as_ref()
                    .and_then(|publication| publication.policy()),
            );

    let response = if owner_read {
        let auth = auth.ok_or_else(|| ServerFnError::new("Authentication required"))?;
        if auth.user_id.is_nil() || auth.tenant_id != tenant.id {
            return Err(ServerFnError::new("Invalid Forum authenticated identity"));
        }
        let permissions: &[Permission] = match target_kind {
            StorefrontForumQuoteTargetKind::Topic => &[Permission::FORUM_TOPICS_READ],
            StorefrontForumQuoteTargetKind::Reply => &[
                Permission::FORUM_REPLIES_READ,
                Permission::FORUM_TOPICS_READ,
            ],
        };
        if !permissions
            .iter()
            .all(|permission| has_any_effective_permission(&auth.permissions, &[*permission]))
        {
            return Err(ServerFnError::new(
                "Permission denied: forum target and parent topic read permissions required",
            ));
        }
        let context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::QuoteTarget,
            tenant.id,
            &auth,
            Some(&request),
            &locale,
        )
        .map_err(server_error)?;
        service
            .resolve_authenticated_owner_visible(
                tenant.id,
                security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                context,
                target,
                revision_id,
                &locale,
            )
            .await
            .map_err(server_error)?
    } else if let Some(auth) = auth {
        if auth.user_id.is_nil() || auth.tenant_id != tenant.id {
            return Err(ServerFnError::new("Invalid Forum authenticated identity"));
        }
        let context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::QuoteTarget,
            tenant.id,
            &auth,
            Some(&request),
            &locale,
        )
        .map_err(server_error)?;
        service
            .resolve_authenticated_storefront_visible(
                tenant.id,
                security_context_from_access_token(
                    auth.user_id,
                    &auth.grant_type,
                    &auth.permissions,
                ),
                context,
                target,
                revision_id,
                &locale,
            )
            .await
            .map_err(server_error)?
    } else {
        service
            .resolve_public_storefront_visible(
                tenant.id,
                target,
                revision_id,
                &locale,
                request.channel_slug.as_deref(),
            )
            .await
            .map_err(server_error)?
    };

    Ok(response.map(|value| StorefrontForumQuoteContent {
        target_kind: value.target_kind,
        target_id: value.target_id.to_string(),
        revision_id: value.revision_id.to_string(),
        snapshot_id: value.snapshot_id.to_string(),
        locale: value.locale,
        title: value.title,
        content: value.content,
        content_html: value.content_html,
        content_plain_text: value.content_plain_text,
    }))
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-report-topic",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_report_topic_native(
    topic_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::SecurityContext;
        use rustok_forum::{
            ForumModerationReportService, ForumTopicReadOperation, ForumTopicReadTransport,
            SharedForumAudienceFactsPort, SharedForumModerationReportPort,
            topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .ok_or_else(|| ServerFnError::new("Authentication required"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, tenant.id, &request).await? {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let topic_id = uuid::Uuid::parse_str(topic_id.trim())
            .map_err(|_| ServerFnError::new("topic_id must be a valid UUID"))?;
        let reason_code =
            ForumModerationReportService::parse_reason_code(&reason_code).map_err(server_error)?;
        let effective_locale = normalize_locale(
            locale
                .as_deref()
                .or(Some(request.locale.as_str()))
                .or(Some(tenant.default_locale.as_str())),
        );
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::Report,
            tenant.id,
            &auth,
            Some(&request),
            effective_locale.as_str(),
        )
        .map_err(server_error)?;
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let report_id = ForumModerationReportService::new(
            runtime_ctx.db_clone(),
            runtime_ctx.shared_get::<SharedForumAudienceFactsPort>(),
            runtime_ctx.shared_get::<SharedForumModerationReportPort>(),
        )
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .report_topic(
            rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                .map_err(ServerFnError::new)?,
            topic_id,
            security,
            audience_context,
            reason_code,
        )
        .await
        .map_err(server_error)?;
        Ok(report_id.to_string())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (topic_id, reason_code, locale);
        Err(ServerFnError::new(
            "forum/storefront-report-topic requires the `ssr` feature",
        ))
    }
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-report-reply",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_report_reply_native(
    reply_id: String,
    reason_code: String,
    locale: Option<String>,
) -> Result<String, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::SecurityContext;
        use rustok_forum::{
            ForumModerationReportService, ForumTopicReadOperation, ForumTopicReadTransport,
            SharedForumAudienceFactsPort, SharedForumModerationReportPort,
            topic_read_audience_port_context,
        };

        let runtime_ctx = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .ok_or_else(|| ServerFnError::new("Authentication required"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime_ctx, tenant.id, &request).await? {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let reply_id = uuid::Uuid::parse_str(reply_id.trim())
            .map_err(|_| ServerFnError::new("reply_id must be a valid UUID"))?;
        let reason_code =
            ForumModerationReportService::parse_reason_code(&reason_code).map_err(server_error)?;
        let effective_locale = normalize_locale(
            locale
                .as_deref()
                .or(Some(request.locale.as_str()))
                .or(Some(tenant.default_locale.as_str())),
        );
        let audience_context = topic_read_audience_port_context(
            ForumTopicReadTransport::NativeServer,
            ForumTopicReadOperation::Report,
            tenant.id,
            &auth,
            Some(&request),
            effective_locale.as_str(),
        )
        .map_err(server_error)?;
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let report_id = ForumModerationReportService::new(
            runtime_ctx.db_clone(),
            runtime_ctx.shared_get::<SharedForumAudienceFactsPort>(),
            runtime_ctx.shared_get::<SharedForumModerationReportPort>(),
        )
        .with_taxonomy_port(forum_taxonomy_port(&runtime_ctx))
        .report_reply(
            rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                .map_err(ServerFnError::new)?,
            reply_id,
            security,
            audience_context,
            reason_code,
        )
        .await
        .map_err(server_error)?;
        Ok(report_id.to_string())
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (reply_id, reason_code, locale);
        Err(ServerFnError::new(
            "forum/storefront-report-reply requires the `ssr` feature",
        ))
    }
}

pub(super) async fn change_storefront_topic_solution_server(
    audience: ForumAudience,
    topic_id: String,
    reply_id: String,
    clear: bool,
) -> Result<bool, ApiError> {
    storefront_change_topic_solution_native(audience, topic_id, reply_id, clear)
        .await
        .map_err(|error| ApiError::ServerFn(error.to_string()))
}

#[server(
    prefix = "/api/fn",
    endpoint = "forum/storefront-change-topic-solution",
    client = rustok_auth_ui::ui::leptos::AuthorizedBrowserClient
)]
async fn storefront_change_topic_solution_native(
    audience: ForumAudience,
    topic_id: String,
    reply_id: String,
    clear: bool,
) -> Result<bool, ServerFnError> {
    #[cfg(feature = "ssr")]
    {
        use rustok_api::{HostRuntimeContext, OptionalAuthContext, RequestContext, TenantContext};
        use rustok_core::{SecurityContext, events::TransactionalEventBus};
        use rustok_forum::{
            ModerationService, SharedForumAudienceFactsPort,
            native_moderation_audience_port_context,
        };

        let runtime = expect_context::<HostRuntimeContext>();
        let tenant = leptos_axum::extract::<TenantContext>()
            .await
            .map_err(ServerFnError::new)?;
        let auth = leptos_axum::extract::<OptionalAuthContext>()
            .await
            .map_err(ServerFnError::new)?
            .0
            .filter(|auth| audience.is_authenticated() && audience.admits(Some(auth), &tenant))
            .ok_or_else(|| ServerFnError::new("Forum session unavailable"))?;
        let request = leptos_axum::extract::<RequestContext>()
            .await
            .map_err(ServerFnError::new)?;
        if !forum_channel_enabled(&runtime, tenant.id, &request).await? {
            return Err(ServerFnError::new(
                "The current Forum channel is unavailable",
            ));
        }
        let topic_id = uuid::Uuid::parse_str(&topic_id).map_err(server_error)?;
        let reply_id = uuid::Uuid::parse_str(&reply_id).map_err(server_error)?;
        let audience_context = native_moderation_audience_port_context(
            tenant.id,
            &auth,
            &request,
            &tenant.default_locale,
        )
        .map_err(server_error)?;
        let security =
            SecurityContext::from_permission_snapshot(Some(auth.user_id), &auth.permissions);
        let events = runtime
            .shared_get::<TransactionalEventBus>()
            .ok_or_else(|| ServerFnError::new("Forum event bus is unavailable"))?;
        let db = runtime.db_clone();
        let service = match runtime.shared_get::<SharedForumAudienceFactsPort>() {
            Some(facts) => ModerationService::with_audience_facts(db, events, facts),
            None => ModerationService::new(db, events),
        }
        .with_taxonomy_port(forum_taxonomy_port(&runtime));
        if clear {
            service
                .clear_solution_if_current_with_audience_context(
                    rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                        .map_err(ServerFnError::new)?,
                    topic_id,
                    reply_id,
                    security,
                    audience_context,
                )
                .await
                .map_err(server_error)
        } else {
            service
                .mark_solution_with_audience_context(
                    rustok_api::StorageScope::admitted(&tenant, Some(&auth), None)
                        .map_err(ServerFnError::new)?,
                    topic_id,
                    reply_id,
                    security,
                    audience_context,
                )
                .await
                .map_err(server_error)?;
            Ok(true)
        }
    }
    #[cfg(not(feature = "ssr"))]
    {
        let _ = (audience, topic_id, reply_id, clear);
        Err(ServerFnError::new(
            "forum/storefront-change-topic-solution requires the `ssr` feature",
        ))
    }
}

#[cfg(feature = "ssr")]
fn flatten_category_tree(
    nodes: Vec<rustok_forum::CategoryTreeNode>,
    output: &mut Vec<ForumCategoryListItem>,
    images: &mut std::collections::HashMap<
        uuid::Uuid,
        rustok_forum::category_images::ForumCategoryImages,
    >,
) {
    for node in nodes {
        let rustok_forum::CategoryTreeNode {
            id,
            parent_id,
            effective_locale,
            name,
            slug,
            description,
            icon,
            color,
            topic_count,
            reply_count,
            children,
            ..
        } = node;
        let presentation = images.remove(&id).unwrap_or_default();
        output.push(ForumCategoryListItem {
            id: id.to_string(),
            image_url: presentation.image_url,
            cover_url: presentation.cover_url,
            effective_locale,
            name,
            slug,
            description,
            icon,
            color: color.and_then(|value| rustok_ui_core::normalize_css_hex_color(value.as_str())),
            parent_id: parent_id.map(|value| value.to_string()),
            topic_count,
            reply_count,
        });
        flatten_category_tree(children, output, images);
    }
}

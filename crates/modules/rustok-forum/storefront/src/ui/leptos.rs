use std::num::NonZeroUsize;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_ui_routing::read_route_query_value;
use rustok_api::normalize_locale_tag;
use rustok_auth_ui::{model::ClientAuthScope, ui::leptos::AuthContext};
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::RichTextHtml;
use rustok_ui_leptos::{Button, ButtonVariant, Size, TableOfContents, TocItem};

use super::category_media::{ForumCategoryCover, ForumCategoryImage, ForumTopicCoverBanner};
use super::category_overview::CategoryOverview;
use super::composer::{ComposerSignal, ForumComposer, ForumNewTopicTarget};
use super::member_card::{ForumAuthorBadge, member_card_context};
use super::timeline::{TimelineScroller, thread_reading_position};
use super::topic_cover::TopicCoverEditor;
use super::topic_feed::{ForumFeedControls, ForumTopicFeed};
use crate::core::{
    ComposerQuote, ComposerState, ForumReplyCursorWalk, ForumReplyNavigation, ForumTopicFeedMode,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForumViewMode {
    Topics,
    Categories,
}
use crate::core::{
    FORUM_STOREFRONT_REPORT_REASON_CODES, FORUM_THREAD_REPLIES_ANCHOR, ForumRelatedTopicRow,
    ForumStorefrontCategoryRailLabels, category_context, category_href, forum_query_uuid,
    forum_related_topic_rows, forum_storefront_category_card_class,
    forum_storefront_category_card_view_model, forum_storefront_discussion_return_href,
    forum_storefront_feed_href, forum_storefront_feed_return_href, forum_storefront_feed_tab_href,
    forum_storefront_linked_reply_href, forum_storefront_quote_revision,
    forum_storefront_search_href, forum_storefront_search_query,
    forum_storefront_status_badge_class, forum_storefront_tag_href,
    forum_storefront_topic_accepts_reply, forum_storefront_topic_feed_href, saved_quote_request,
    thread_post_numbers, thread_reply_anchor, thread_reply_index, topic_href, topic_status_class,
    verified_reply_quote_revision, verified_saved_quote_view,
};
use crate::i18n::{count_message, reply_parent_label, slug_message, t};
use crate::model::{
    ForumCategoryListItem, ForumReplyDetail, ForumReplyPage, ForumTopicDetail, StorefrontForumData,
    StorefrontForumQuoteTargetKind, StorefrontForumSavedQuoteReference,
};
use crate::transport::{self, ForumAuth};

fn forum_storefront_content_lang(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| "und".to_string())
}

// Every continuation belongs to the same category, thread, locale, refresh and
// selection as its initial page, even while Suspense retains an old result.
type ForumResourceKey = (
    Option<String>,
    Option<String>,
    Option<String>,
    u64,
    crate::model::ForumTopicSelection,
);

fn forum_page_is_current(current: Memo<ForumResourceKey>, expected: &ForumResourceKey) -> bool {
    current.try_get_untracked().as_ref() == Some(expected)
}

// Reads must happen when Resource tracks its source, never during component
// construction. Keeping this closure shared with the reactive regression test
// prevents a category or selection from accidentally becoming a captured value.
fn forum_resource_source(
    category_override: ReadSignal<Option<String>>,
    route_category: Option<String>,
    route_topic: Option<String>,
    locale: Option<String>,
    refresh_nonce: ReadSignal<u64>,
    selection: RwSignal<crate::model::ForumTopicSelection>,
) -> impl Fn() -> ForumResourceKey {
    move || {
        let category = category_override.get();
        (
            category.clone().or_else(|| route_category.clone()),
            if category.is_some() {
                None
            } else {
                route_topic.clone()
            },
            locale.clone(),
            refresh_nonce.get(),
            selection.get(),
        )
    }
}

/// Host-admitted presentation only; the Forum continues to own data, selection and auth.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ForumBlockLayout {
    pub categories: bool,
    pub topics: bool,
    pub opening: bool,
    pub replies: bool,
    pub outline: bool,
    pub tags: bool,
    pub composer: bool,
    pub breadcrumbs: bool,
    pub actions: bool,
    pub new_topic: bool,
    pub listing_header: bool,
    pub feed_filters: bool,
    pub related_topics: bool,
}

#[component]
pub fn ForumView() -> impl IntoView {
    let auth = use_context::<AuthContext>();
    let admission = Memo::new({
        let auth = auth.clone();
        move |_| {
            let auth = auth.as_ref()?;
            let scope = auth.client_scope();
            if !scope.is_ready() {
                return None;
            }
            let authenticated = auth.is_authenticated();
            if !authenticated && (auth.user().get().is_some() || auth.session().get().is_some()) {
                return None;
            }
            Some((scope, authenticated))
        }
    });
    move || {
        let auth = auth.as_ref()?;
        let (scope, authenticated) = admission.get()?;
        Some(view! {
            <ScopedForumView auth=auth.clone() scope=scope authenticated=authenticated />
        })
    }
}

#[component]
fn ScopedForumView(
    auth: AuthContext,
    scope: ClientAuthScope,
    authenticated: bool,
) -> impl IntoView {
    let scope = ForumAuth::new(auth, scope, authenticated);
    provide_context(scope);
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let selected_category_id = read_route_query_value(&route_context, "category");
    let selected_topic_id = read_route_query_value(&route_context, "topic");
    let full_topic = selected_topic_id.is_some() && selected_category_id.is_none();
    let mut block_layout = use_context::<ForumBlockLayout>().unwrap_or_default();
    if full_topic {
        block_layout.categories = false;
        block_layout.topics = false;
        block_layout.new_topic = false;
        block_layout.listing_header = false;
        block_layout.feed_filters = false;
    } else {
        block_layout.opening = false;
        block_layout.replies = false;
        block_layout.outline = false;
        block_layout.tags = false;
        block_layout.composer = false;
        block_layout.actions = false;
        block_layout.related_topics = false;
    }
    let locale = route_context.locale.clone();
    let mutation_locale = route_context.locale.clone();
    let load_error_label = t(
        locale.as_deref(),
        "forum.error.loadStorefront",
        "Failed to load forum storefront data",
    );
    let mutation_error_label = t(
        locale.as_deref(),
        "forum.error.updateReadState",
        "Failed to update forum read state",
    );

    // Draft ownership follows the mounted Forum view, not a result page. A
    // category/search refresh must not discard an open or pending submission.
    let composer_signal: ComposerSignal = RwSignal::new(ComposerState::default());
    provide_context(composer_signal);
    let (inline_reply_target, set_inline_reply_target) = signal(None::<(String, String)>);
    let (inline_topic_page, set_inline_topic_page) =
        signal(None::<(ForumResourceKey, ForumNewTopicTarget)>);
    let (breadcrumb_trail, set_breadcrumb_trail) = signal(None::<ForumBreadcrumbTrail>);
    let (topic_actions, set_topic_actions) = signal(None::<ForumTopicActionTarget>);
    let topic_actions = Memo::new(move |_| topic_actions.get());

    let (refresh_nonce, set_refresh_nonce) = signal(0_u64);
    // Category chosen from the community overview. The selected category is a route
    // query value, so an in-page switch is kept as a local override that feeds the
    // same read transport instead of inventing a second selection source.
    let (category_override, set_category_override) = signal(Option::<String>::None);
    let mut initial_selection = if full_topic {
        crate::model::ForumTopicSelection::default()
    } else {
        crate::model::ForumTopicSelection {
            search: read_route_query_value(&route_context, "search")
                .as_deref()
                .and_then(forum_storefront_search_query)
                .map(str::to_owned),
            tag_id: read_route_query_value(&route_context, "tag")
                .as_deref()
                .and_then(forum_query_uuid),
            ..Default::default()
        }
    };
    if !full_topic
        && let Some(mode) = read_route_query_value(&route_context, "tab")
            .as_deref()
            .and_then(ForumTopicFeedMode::from_query)
        && (mode != ForumTopicFeedMode::Unread || scope.can_write())
    {
        initial_selection.set_mode(mode);
    }
    let selection = RwSignal::new(initial_selection);
    let (read_state_available, set_read_state_available) = signal(false);
    let (mutation_busy, set_mutation_busy) = signal(false);
    let (mutation_error, set_mutation_error) = signal(Option::<transport::TransportError>::None);

    let source = forum_resource_source(
        category_override,
        selected_category_id,
        selected_topic_id,
        locale,
        refresh_nonce,
        selection,
    );
    let resource_key = Memo::new(move |_| source());
    // Stable editor roots may outlive a requested page; do not use an old
    // category list for a new draft while the current page is loading.
    let inline_topic_target = Memo::new(move |_| {
        let current = resource_key.get();
        inline_topic_page.with(|page| {
            page.as_ref()
                .filter(|(key, _)| key == &current)
                .map(|(_, target)| target.clone())
        })
    });
    let reset_index_href = route_context.module_route_base("forum");
    let route_has_search_filters = read_route_query_value(&route_context, "search").is_some()
        || read_route_query_value(&route_context, "tab").is_some();
    let reset_filters_href = Memo::new(move |_| {
        route_has_search_filters.then(|| {
            resource_key.with(|(category_id, _, _, _, selection)| {
                let tag_id = selection.tag_id.map(|id| id.to_string());
                forum_storefront_feed_return_href(
                    &reset_index_href,
                    category_id.as_deref(),
                    tag_id.as_deref(),
                    None,
                    None,
                )
                .unwrap_or_else(|| reset_index_href.clone())
            })
        })
    });
    let forum_resource = Resource::new_blocking(
        move || resource_key.get(),
        move |requested_key| async move {
            let (category_id, topic_id, locale, _, selection) = requested_key.clone();
            if !scope.current() {
                return Err(transport::scope_unavailable());
            }
            let result = transport::fetch_storefront_forum_scoped(
                scope,
                category_id,
                topic_id,
                locale,
                selection,
            )
            .await;
            if !scope.current() {
                return Err(transport::scope_unavailable());
            }
            result.map(|data| (requested_key, data))
        },
    );

    let on_mark_topic_read = Callback::new(move |topic_id: String| {
        if !scope.can_write() || mutation_busy.get_untracked() {
            return;
        }
        let locale = mutation_locale.clone();
        set_mutation_busy.set(true);
        set_mutation_error.set(None);
        spawn_local(async move {
            if !scope.can_write() || mutation_busy.try_get_untracked().is_none() {
                return;
            }
            let result =
                transport::mark_storefront_topic_read_scoped(scope, topic_id, locale).await;
            if !scope.can_write() || mutation_busy.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(()) => set_refresh_nonce.update(|value| *value = value.saturating_add(1)),
                Err(error) => set_mutation_error.set(Some(error)),
            }
            set_mutation_busy.set(false);
        });
    });

    let on_post_submitted = Callback::new(move |_topic_id: String| {
        if scope.can_write() && refresh_nonce.try_get_untracked().is_some() {
            set_refresh_nonce.update(|value| *value = value.saturating_add(1));
        }
    });
    let on_select_category = Callback::new(move |category_id: String| {
        if scope.current() {
            set_category_override.set(Some(category_id));
        }
    });

    view! {
        <section data-rustok-forum-scope-root="true" class="overflow-hidden rounded-[2rem] border border-border bg-gradient-to-br from-card via-card to-muted/35 p-8 shadow-sm">
            {(!full_topic && !block_layout.listing_header).then(|| view! {
                <ForumListingIntro locale=route_context.locale.clone() />
            })}

            <div class="mt-8 space-y-4">
                {move || mutation_error.get().map(|error| view! {
                    <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                        {format!("{}: {error}", mutation_error_label)}
                    </div>
                })}
                {(!full_topic).then(|| view! {
                    <div lang=route_context.locale.clone()
                        data-rustok-forum-feed-controls-source=(block_layout.topics && !block_layout.feed_filters).then_some("true")
                        data-rustok-forum-part-source=block_layout.feed_filters.then_some("feed-filters-v1")>
                        <ForumFeedControls selection read_state_available reset_filters_href />
                    </div>
                })}
                <Suspense fallback=|| view! {
                    <div class="grid gap-4 xl:grid-cols-[16rem_minmax(0,1fr)_24rem]">
                        <div class="h-80 animate-pulse rounded-[1.5rem] bg-muted"></div>
                        <div class="h-[32rem] animate-pulse rounded-[1.5rem] bg-muted"></div>
                        <div class="h-[32rem] animate-pulse rounded-[1.5rem] bg-muted"></div>
                    </div>
                }>
                    {move || {
                        let forum_resource = forum_resource;
                        let load_error_label = load_error_label.clone();
                        let on_mark_topic_read = on_mark_topic_read;
                        Suspend::new(async move {
                            let result = forum_resource.await;
                            if !scope.current() {
                                return ().into_any();
                            }
                            match result {
                                Ok((page_key, data)) => {
                                    if !forum_page_is_current(resource_key, &page_key) {
                                        return ().into_any();
                                    }
                                    set_read_state_available.set(scope.can_write() && data.read_state_available);
                                    if block_layout.new_topic {
                                        set_inline_topic_page.set(
                                            ForumNewTopicTarget::from_listing(
                                                page_key.0.as_deref(),
                                                &data.categories.items,
                                            ).map(|target| (page_key.clone(), target))
                                        );
                                    }
                                    if block_layout.actions {
                                        set_topic_actions.set(data.selected_topic.as_ref().map(|topic| {
                                            ForumTopicActionTarget::new(topic, scope.can_write() && data.read_state_available, true)
                                        }));
                                    }
                                    if block_layout.composer {
                                        set_inline_reply_target.set(data.selected_topic.as_ref()
                                            .filter(|topic| forum_storefront_topic_accepts_reply(topic.status.as_str(), topic.is_locked))
                                            .map(|topic| (topic.id.clone(), topic.title.clone())));
                                    }
                                    view! {
                                        <ForumShowcase
                                            resource_key
                                            page_key
                                            reset_filters_href
                                            full_topic
                                            block_layout
                                            set_breadcrumb_trail
                                            data
                                            selection
                                            on_mark_topic_read
                                            on_post_submitted
                                            on_select_category
                                            mutation_busy
                                        />
                                    }.into_any()
                                },
                                Err(err) => {
                                    if block_layout.new_topic {
                                        set_inline_topic_page.set(None);
                                    }
                                    if block_layout.actions {
                                        set_topic_actions.set(None);
                                    }
                                    if block_layout.breadcrumbs {
                                        set_breadcrumb_trail.set(None);
                                    }
                                    if block_layout.composer {
                                        set_inline_reply_target.set(None);
                                    }
                                    view! {
                                        <div class="rounded-2xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-sm text-destructive">
                                            {format!("{}: {err}", load_error_label)}
                                        </div>
                                    }.into_any()
                                },
                            }
                        })
                    }}
                </Suspense>
                {block_layout.breadcrumbs.then(|| view! {
                    // The movable source outlives refreshes of the authorized result.
                    <div data-rustok-forum-part-source="breadcrumbs-v1" lang=route_context.locale.clone()>
                        {move || breadcrumb_trail.get().map(|trail| view! {
                            <ForumBreadcrumbs trail />
                        })}
                    </div>
                })}
                {block_layout.actions.then(|| view! {
                    <div data-rustok-forum-part-source="actions-v1" lang=route_context.locale.clone()>
                        {move || topic_actions.get().map(|target| view! {
                            <ForumTopicActions target mutation_busy on_mark_topic_read />
                        })}
                    </div>
                })}
                {block_layout.new_topic.then(|| view! {
                    <div data-rustok-forum-part-source="new-topic-v1" class="min-w-0" lang=route_context.locale.clone() dir="auto">
                        <ForumComposer inline_topic_target on_submitted=on_post_submitted />
                    </div>
                })}
                {block_layout.composer.then(|| view! {
                    // Outside the refreshed resource subtree: one stable owner
                    // root survives reply submission and read-state refresh.
                    <div data-rustok-forum-part-source="composer-v1" class="min-w-0" lang=route_context.locale.clone() dir="auto">
                        <ForumComposer inline_reply_target on_submitted=on_post_submitted />
                    </div>
                })}
            </div>
        </section>
    }
}

#[component]
fn ForumListingIntro(locale: Option<String>) -> impl IntoView {
    let badge_label = t(locale.as_deref(), "forum.badge", "forum");
    let title_label = t(
        locale.as_deref(),
        "forum.title",
        "Community threads from the module package",
    );
    let subtitle_label = t(
        locale.as_deref(),
        "forum.subtitle",
        "A NodeBB-inspired storefront surface that reads categories, topic feed, and thread replies through the forum module's public GraphQL contract.",
    );
    view! {
        <div class="max-w-4xl space-y-3">
            <span class="inline-flex items-center gap-2 rounded-full border border-border bg-background/80 px-3 py-1 text-xs font-medium uppercase tracking-[0.22em] text-muted-foreground">
                <span class="h-2 w-2 rounded-full bg-amber-500"></span>
                {badge_label}
            </span>
            <h2 class="text-3xl font-semibold text-card-foreground">
                {title_label}
            </h2>
            <p class="text-sm leading-6 text-muted-foreground">
                {subtitle_label}
            </p>
        </div>
    }
}

#[component]
fn ForumShowcase(
    resource_key: Memo<ForumResourceKey>,
    page_key: ForumResourceKey,
    reset_filters_href: Memo<Option<String>>,
    full_topic: bool,
    block_layout: ForumBlockLayout,
    set_breadcrumb_trail: WriteSignal<Option<ForumBreadcrumbTrail>>,
    data: StorefrontForumData,
    selection: RwSignal<crate::model::ForumTopicSelection>,
    on_post_submitted: Callback<String>,
    on_select_category: Callback<String>,
    on_mark_topic_read: Callback<String>,
    mutation_busy: ReadSignal<bool>,
) -> impl IntoView {
    let scope = expect_context::<ForumAuth>();
    let StorefrontForumData {
        topic_selection,
        categories,
        topics,
        selected_category_id,
        selected_topic_id,
        selected_topic,
        replies,
        member_cards,
        read_state_available,
    } = data;
    provide_context(member_card_context(member_cards));

    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let showcase_locale = route_context.locale.clone();
    let category_header = (!full_topic)
        .then(|| {
            selected_category_id
                .as_ref()
                .and_then(|id| categories.items.iter().find(|item| &item.id == id))
                .cloned()
        })
        .flatten();
    let breadcrumb_category = if full_topic {
        selected_topic.as_ref().map(|topic| &topic.category_id)
    } else {
        selected_category_id
            .as_ref()
            .or_else(|| selected_topic.as_ref().map(|topic| &topic.category_id))
    };
    let category_links = breadcrumb_category.map(|id| {
        let (mut ancestors, children) = category_context(&categories.items, id);
        if full_topic {
            ancestors.extend(categories.items.iter().find(|item| &item.id == id));
        }
        ForumCategoryLinks {
            ancestors: ancestors.into_iter().cloned().collect(),
            children: if full_topic {
                Vec::new()
            } else {
                children.into_iter().cloned().collect()
            },
        }
    });
    let category_locale = showcase_locale.clone();
    let index_href = route_context.module_route_base("forum");
    // The full thread's return filters affect navigation only, not its owner reads.
    let (return_category, return_tag, return_search, return_tab) = if full_topic {
        (
            read_route_query_value(&route_context, "feedCategory"),
            read_route_query_value(&route_context, "feedTag"),
            read_route_query_value(&route_context, "feedSearch"),
            read_route_query_value(&route_context, "feedTab"),
        )
    } else {
        (None, None, None, None)
    };
    let discussion_href = full_topic.then(|| {
        forum_storefront_discussion_return_href(
            &index_href,
            &categories.items,
            return_category.as_deref(),
            return_tag.as_deref(),
            return_search.as_deref(),
            return_tab.as_deref(),
        )
    });
    let related_rows = if full_topic {
        selected_topic.as_ref().map_or_else(Vec::new, |topic| {
            forum_related_topic_rows(&topics.items, &topic.id, &topic.category_id)
                .into_iter()
                .map(|mut row| {
                    row.href = forum_storefront_topic_feed_href(
                        &row.href,
                        return_category.as_deref(),
                        return_tag.as_deref(),
                        return_search.as_deref(),
                        return_tab.as_deref(),
                    );
                    row
                })
                .collect()
        })
    } else {
        Vec::new()
    };
    let tag_id = topic_selection.tag_id;
    let feed_tab = topic_selection.mode().query_value();
    let solution_route = selected_topic.as_ref().and_then(|topic| {
        let id = forum_query_uuid(topic.solution_reply_id.as_deref()?)?;
        let base = topic_href(&topic.id, &topic.effective_locale, &topic.slug)?;
        let selected_tag = tag_id.map(|id| id.to_string());
        let (category, tag, search, tab) = if full_topic {
            (
                return_category.as_deref(),
                return_tag.as_deref(),
                return_search.as_deref(),
                return_tab.as_deref(),
            )
        } else {
            (
                selected_category_id.as_deref(),
                selected_tag.as_deref(),
                topic_selection.search.as_deref(),
                feed_tab,
            )
        };
        let scoped = forum_storefront_topic_feed_href(&base, category, tag, search, tab);
        let href = forum_storefront_linked_reply_href(&scoped, &id.to_string())?;
        Some((id, href))
    });
    let back_label = t(
        showcase_locale.as_deref(),
        "forum.feed.backToDiscussions",
        "Back to discussions",
    );
    let search = StoredValue::new(topic_selection.search.clone());
    let (breadcrumb_tag, breadcrumb_search, breadcrumb_tab) = if full_topic {
        (
            return_tag.as_deref().and_then(forum_query_uuid),
            StoredValue::new(return_search),
            return_tab
                .as_deref()
                .and_then(ForumTopicFeedMode::from_query)
                .and_then(ForumTopicFeedMode::query_value),
        )
    } else {
        (tag_id, search, feed_tab)
    };
    let filtered_index_href = breadcrumb_search.with_value(|query| {
        forum_storefront_feed_href(
            &index_href,
            breadcrumb_tag,
            query.as_deref(),
            breadcrumb_tab,
        )
    });
    let index_current = !full_topic && selected_category_id.is_none();
    let mut breadcrumb_items = vec![ForumBreadcrumbItem {
        label: t(showcase_locale.as_deref(), "forum.badge", "Forum"),
        lang: showcase_locale.clone(),
        href: (!index_current).then_some(filtered_index_href),
        current: index_current,
    }];
    if let Some(links) = category_links.as_ref() {
        breadcrumb_items.extend(links.ancestors.iter().filter_map(|category| {
            let href = category_href(&category.effective_locale, &category.slug)?;
            let href = breadcrumb_search.with_value(|query| {
                forum_storefront_feed_href(&href, breadcrumb_tag, query.as_deref(), breadcrumb_tab)
            });
            Some(ForumBreadcrumbItem {
                label: category.name.clone(),
                lang: Some(category.effective_locale.clone()),
                href: Some(href),
                current: false,
            })
        }));
    }
    if let Some(category) = category_header.as_ref() {
        breadcrumb_items.push(ForumBreadcrumbItem {
            label: category.name.clone(),
            lang: Some(category.effective_locale.clone()),
            href: None,
            current: true,
        });
    }
    if full_topic && let Some(topic) = selected_topic.as_ref() {
        breadcrumb_items.push(ForumBreadcrumbItem {
            label: topic.title.clone(),
            lang: Some(topic.effective_locale.clone()),
            href: None,
            current: true,
        });
    }
    let trail = ForumBreadcrumbTrail {
        label: t(
            showcase_locale.as_deref(),
            "forum.categories.label",
            "Categories",
        ),
        back: discussion_href.clone().map(|href| (href, back_label)),
        items: breadcrumb_items,
    };
    if block_layout.breadcrumbs {
        set_breadcrumb_trail.set(Some(trail.clone()));
    }
    let category_href = category_header
        .as_ref()
        .and_then(|category| category_href(&category.effective_locale, &category.slug));
    let feed_href = category_href.clone().unwrap_or_else(|| {
        forum_storefront_feed_return_href(
            &index_href,
            selected_category_id.as_deref(),
            None,
            None,
            None,
        )
        .unwrap_or_else(|| index_href.clone())
    });
    let tag_feed_href = if full_topic {
        discussion_href
            .clone()
            .unwrap_or_else(|| index_href.clone())
    } else {
        forum_storefront_feed_href(
            &feed_href,
            tag_id,
            topic_selection.search.as_deref(),
            feed_tab,
        )
    };
    let search_link = if full_topic || (selected_category_id.is_some() && category_href.is_none()) {
        None
    } else {
        topic_selection
            .search
            .as_deref()
            .and_then(forum_storefront_search_query)
            .map(|query| {
                let href = forum_storefront_feed_href(&feed_href, tag_id, Some(query), feed_tab);
                let label = t(
                    showcase_locale.as_deref(),
                    "forum.feed.searchLink",
                    "Link to this search",
                );
                view! {
                    <a href=href class="inline-flex text-sm text-primary underline">{label}</a>
                }
            })
    };
    let clear_tag_href = tag_id.map(|_| {
        forum_storefront_feed_tab_href(
            &forum_storefront_search_href(&feed_href, topic_selection.search.as_deref()),
            feed_tab,
        )
    });
    let tag_filter = clear_tag_href.clone().map(|href| {
        let title = t(
            showcase_locale.as_deref(),
            "forum.feed.tagFilter",
            "Filtered by tag",
        );
        let clear = t(
            showcase_locale.as_deref(),
            "forum.feed.clearTag",
            "Clear tag",
        );
        view! {
            <p class="flex flex-wrap items-center gap-3 text-sm text-muted-foreground">
                <span>{title}</span>
                <a href=href class="text-primary underline">{clear}</a>
            </p>
        }
    });
    let discussions_label = t(
        showcase_locale.as_deref(),
        "forum.view.discussions",
        "Discussions",
    );
    let categories_switch_label = t(
        showcase_locale.as_deref(),
        "forum.view.categories",
        "Categories",
    );
    let composer_categories = categories.items.clone();
    let overview_categories = categories.items.clone();
    let overview_total = categories.total;
    let overview_locale = StoredValue::new(showcase_locale.clone());
    let (view_mode, set_view_mode) = signal(ForumViewMode::Topics);
    let split_layout = block_layout.categories || block_layout.topics;

    // Cursor paging state. The owner returns `nextCursor` with every list page, so the widget can
    // extend the page it already rendered instead of stopping at one page. `ForumShowcase` is
    // rebuilt whenever the read resource reloads (category switch, refresh after a post), so an
    // appended page cannot leak across selections and a late response cannot corrupt a new one.
    let topics_page = RwSignal::new(topics);
    let (topics_busy, set_topics_busy) = signal(false);
    let (topics_error, set_topics_error) = signal(Option::<String>::None);
    let replies_page = RwSignal::new(replies);
    let (replies_busy, set_replies_busy) = signal(false);
    let (replies_error, set_replies_error) = signal(Option::<String>::None);
    let (jump_incomplete, set_jump_incomplete) = signal(false);
    let numbered_jump = RwSignal::new(Option::<(NonZeroUsize, bool)>::None);
    let linked_reply = selected_topic.as_ref().and_then(|_| {
        read_route_query_value(&route_context, "reply")
            .as_deref()
            .and_then(forum_query_uuid)
    });
    let focus_reply = RwSignal::new(Option::<uuid::Uuid>::None);
    let thread_start = NodeRef::<leptos::html::Div>::new();
    let thread_end = NodeRef::<leptos::html::Div>::new();
    let feed_category_id = selected_category_id.clone();
    let feed_locale = showcase_locale.clone();
    let thread_topic_id = selected_topic_id.clone();
    let thread_locale = showcase_locale.clone();
    // Identity travels with the fetched page. A retained/late result must not
    // acquire the identity of a newer request while its subtree is mounted.
    // A topic preview on the forum index must not turn the placed header into
    // a category header. Only the listing route owns that choice.
    let placed_index = block_layout.listing_header && page_key.0.is_none();
    let show_listing_intro =
        block_layout.listing_header && (placed_index || category_header.is_none());

    let topic_page_key = page_key;
    let reply_page_key = topic_page_key.clone();
    let paging_selection = topic_selection.clone();
    let load_more_topics = Callback::new(move |_: ()| {
        if !scope.current()
            || topics_busy.get()
            || !forum_page_is_current(resource_key, &topic_page_key)
        {
            return;
        }
        let Some(cursor) = topics_page.get().next_cursor else {
            return;
        };
        let category_id = feed_category_id.clone();
        let locale = feed_locale.clone();
        let requested_selection = paging_selection.clone();
        let requested_key = topic_page_key.clone();
        set_topics_busy.set(true);
        set_topics_error.set(None);
        spawn_local(async move {
            if !scope.current() || !forum_page_is_current(resource_key, &requested_key) {
                if scope.current() {
                    let _ = set_topics_busy.try_update(|value| *value = false);
                }
                return;
            }
            let result = transport::fetch_storefront_forum_topic_page(
                scope,
                category_id,
                cursor,
                locale,
                read_state_available,
                requested_selection.clone(),
            )
            .await;
            // Fence all source dimensions, not just the selected feed filter.
            if !scope.current() || topics_page.try_get_untracked().is_none() {
                return;
            }
            if !forum_page_is_current(resource_key, &requested_key) {
                set_topics_busy.set(false);
                return;
            }
            match result {
                Ok(page) => topics_page.update(|state| state.append_page(page)),
                Err(error) => set_topics_error.set(Some(error.to_string())),
            }
            set_topics_busy.set(false);
        });
    });
    let load_more_replies = Callback::new(move |target: ForumReplyNavigation| {
        if !scope.current()
            || replies_busy.get_untracked()
            || !forum_page_is_current(resource_key, &reply_page_key)
        {
            return;
        }
        let Some(topic_id) = thread_topic_id.clone() else {
            return;
        };
        let post = match target {
            ForumReplyNavigation::Post(post) => Some(post),
            _ => None,
        };
        let post_index = post.and_then(thread_reply_index);
        if post.is_some() {
            numbered_jump.set(None);
            set_jump_incomplete.set(false);
            if post_index.is_none() {
                if let Some(start) = thread_start.get_untracked() {
                    if start.focus().is_err() {
                        leptos::logging::warn!("Could not focus the forum opening post");
                    }
                    start.scroll_into_view();
                }
                return;
            }
        }
        let reply_target = match target {
            ForumReplyNavigation::Reply(id) => Some(id),
            ForumReplyNavigation::NextPage => linked_reply,
            ForumReplyNavigation::End | ForumReplyNavigation::Post(_) => None,
        }
        .map(|id| (id, id.to_string()));
        let (cursor, already_loaded, loaded_post_id, mut loaded_ids) =
            replies_page.with_untracked(|page| {
                let found = reply_target
                    .as_ref()
                    .is_some_and(|(_, id)| page.items.iter().any(|reply| reply.id == *id));
                let post_id = post_index
                    .and_then(|index| page.items.get(index))
                    .map(|reply| forum_query_uuid(&reply.id));
                let ids = (post_index.is_some() && post_id.is_none()).then(|| {
                    page.items
                        .iter()
                        .map(|reply| reply.id.clone())
                        .collect::<std::collections::HashSet<_>>()
                });
                (page.next_cursor.clone(), found, post_id, ids)
            });
        if let Some(id) = loaded_post_id {
            focus_reply.set(id);
            if id.is_none()
                && let Some(post) = post
            {
                numbered_jump.set(Some((post, false)));
            }
            return;
        }
        if already_loaded && matches!(target, ForumReplyNavigation::Reply(_)) {
            focus_reply.set(reply_target.map(|(id, _)| id));
            return;
        }
        let reply_target = reply_target.filter(|_| !already_loaded);
        if cursor.is_none() {
            if let Some(post) = post {
                numbered_jump.set(Some((post, false)));
            }
            return;
        }
        let locale = thread_locale.clone();
        let requested_key = reply_page_key.clone();
        set_replies_busy.set(true);
        set_replies_error.set(None);
        set_jump_incomplete.set(false);
        spawn_local(async move {
            let mut cursor = cursor;
            let mut found = false;
            let mut walk = ForumReplyCursorWalk::new(target);
            let mut accepted_pages = Vec::new();
            let mut error_message = None;
            while let Some(next) = cursor.as_deref() {
                if !scope.current() || !forum_page_is_current(resource_key, &requested_key) {
                    let _ = set_replies_busy.try_update(|value| *value = false);
                    return;
                }
                if !walk.request(next) {
                    break;
                }
                let result = transport::fetch_storefront_forum_reply_page(
                    scope,
                    topic_id.clone(),
                    next.to_owned(),
                    locale.clone(),
                )
                .await;
                if !scope.current() || replies_page.try_with_untracked(|_| ()).is_none() {
                    return;
                }
                if !forum_page_is_current(resource_key, &requested_key) {
                    set_replies_busy.set(false);
                    return;
                }
                match result {
                    Ok(page) if walk.accepts_next(page.next_cursor.as_deref()) => {
                        cursor = page.next_cursor.clone();
                        found = reply_target
                            .as_ref()
                            .is_some_and(|(_, id)| page.items.iter().any(|reply| reply.id == *id));
                        if let Some(ids) = loaded_ids.as_mut() {
                            ids.extend(page.items.iter().map(|reply| reply.id.clone()));
                        }
                        accepted_pages.push(page);
                        if found
                            || post_index.is_some_and(|index| {
                                loaded_ids.as_ref().is_some_and(|ids| ids.len() > index)
                            })
                        {
                            break;
                        }
                    }
                    Ok(_) => {
                        error_message = Some(t(
                            locale.as_deref(),
                            "forum.thread.cursorStalled",
                            "The replies cursor did not advance.",
                        ));
                        break;
                    }
                    Err(error) => {
                        error_message = Some(error.to_string());
                        break;
                    }
                }
            }
            // Publish one batch to keep the mounted timeline stable during the
            // walk. A retry resumes after the last successfully admitted page.
            if !accepted_pages.is_empty() {
                replies_page.update(|state| {
                    for page in accepted_pages {
                        state.append_page(page);
                    }
                });
            }
            let succeeded = error_message.is_none();
            set_replies_error.set(error_message);
            set_replies_busy.set(false);
            if let Some(post) = post {
                let ready = post_index.and_then(|index| {
                    replies_page.with_untracked(|state| {
                        state
                            .items
                            .get(index)
                            .map(|reply| &reply.id)
                            .and_then(|id| forum_query_uuid(id))
                    })
                });
                if let Some(id) = ready {
                    focus_reply.set(Some(id));
                } else {
                    numbered_jump.set(Some((post, cursor.is_some())));
                }
            } else if found {
                focus_reply.set(reply_target.map(|(id, _)| id));
            } else if target == ForumReplyNavigation::End {
                set_jump_incomplete.set(cursor.is_some());
                if !succeeded {
                    return;
                }
                request_animation_frame(move || {
                    if scope.current()
                        && forum_page_is_current(resource_key, &requested_key)
                        && let Some(Some(end)) = thread_end.try_get_untracked()
                        && end.is_connected()
                    {
                        if end.focus().is_err() {
                            leptos::logging::warn!("Could not focus the forum thread end");
                        }
                        end.scroll_into_view();
                    }
                });
            }
        });
    });
    if let Some(id) = linked_reply {
        Effect::new(move |_| load_more_replies.run(ForumReplyNavigation::Reply(id)));
    }

    view! {
        <div data-rustok-forum-result-root="true" class="space-y-6">
            {(!block_layout.breadcrumbs).then(|| view! { <ForumBreadcrumbs trail /> })}
            <div class:hidden=full_topic class="space-y-4 min-w-0" lang=overview_locale.get_value() dir="auto"
                data-rustok-forum-part-source=block_layout.listing_header.then_some("listing-header-v1")>
                {show_listing_intro.then(|| view! { <ForumListingIntro locale=overview_locale.get_value() /> })}
                <ForumCategoryContext
                    header={if placed_index { None } else { category_header }}
                    links={if placed_index { None } else { category_links }}
                    tag_id=breadcrumb_tag search=breadcrumb_search feed_tab=breadcrumb_tab
                    locale=category_locale
                />
                // View Mode Switcher
                <div class:hidden={full_topic || split_layout} class="flex items-center justify-end">
                    <div class="flex items-center rounded-2xl border border-border bg-background p-1 shadow-xs">
                        <button
                            type="button"
                            class=move || format!(
                                "flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold transition {}",
                                if view_mode.get() == ForumViewMode::Topics {
                                    "bg-primary text-primary-foreground shadow-xs"
                                } else {
                                    "text-muted-foreground hover:text-foreground"
                                }
                            )
                            on:click=move |_| set_view_mode.set(ForumViewMode::Topics)
                        >
                            <span>"💬"</span>
                            <span>{discussions_label}</span>
                        </button>
                        <button
                            type="button"
                            class=move || format!(
                                "flex items-center gap-2 rounded-xl px-4 py-2 text-xs font-semibold transition {}",
                                if view_mode.get() == ForumViewMode::Categories {
                                    "bg-primary text-primary-foreground shadow-xs"
                                } else {
                                    "text-muted-foreground hover:text-foreground"
                                }
                            )
                            on:click=move |_| set_view_mode.set(ForumViewMode::Categories)
                        >
                            <span>"📁"</span>
                            <span>{categories_switch_label}</span>
                        </button>
                    </div>
                </div>
            </div>
            {tag_filter}
            {search_link}

            {block_layout.categories.then(|| view! {
                <div lang=overview_locale.get_value() dir="auto" data-rustok-forum-part-source="categories-v1">
                    <CategoryOverview
                        items=overview_categories.clone()
                        total=overview_total
                        locale=overview_locale.get_value()
                        tag_id
                        search
                        feed_tab
                        on_select_category=on_select_category
                    />
                </div>
            })}
            {move || match if split_layout { ForumViewMode::Topics } else { view_mode.get() } {
                ForumViewMode::Categories => {
                    let overview_categories = overview_categories.clone();
                    view! {
                        <CategoryOverview
                            items=overview_categories
                            total=overview_total
                            locale=overview_locale.get_value()
                            tag_id
                            search
                            feed_tab
                            on_select_category=Callback::new(move |category_id: String| {
                                set_view_mode.set(ForumViewMode::Topics);
                                on_select_category.run(category_id);
                            })
                        />
                    }.into_any()
                }
                ForumViewMode::Topics => {
                    view! {
                        <div data-rustok-forum-feed-grid=(!full_topic).then_some("true")
                            data-rustok-forum-has-rail=(!block_layout.categories && !full_topic).then_some("true")
                            class=if full_topic { "mx-auto max-w-5xl" } else if block_layout.categories && block_layout.topics { "grid gap-6" } else if block_layout.categories { "grid gap-6 xl:grid-cols-[minmax(0,1fr)_24rem]" } else if block_layout.topics { "grid gap-6 xl:grid-cols-[16rem_minmax(0,1fr)]" } else { "grid gap-6 xl:grid-cols-[16rem_minmax(0,1fr)_24rem]" }>
                            {(!full_topic && !block_layout.categories).then(|| view! { <ForumCategoryRail
                                items=categories.items.clone()
                                total=categories.total
                                tag_id
                                search
                                feed_tab
                                selected_category_id=selected_category_id.clone()
                                hide_grid=split_layout
                                on_switch_to_overview=Callback::new(move |_| set_view_mode.set(ForumViewMode::Categories))
                            /> })}
                            {(!full_topic).then(|| view! {
                            <div class="min-w-0" lang=overview_locale.get_value() dir="auto" data-rustok-forum-part-source=block_layout.topics.then_some("topics-v1")>
                            <ForumTopicFeed
                                hide_new_topic=block_layout.new_topic
                                topics=topics_page
                                selection
                                applied_selection=topic_selection.clone()
                                feed_href=feed_href.clone()
                                clear_tag_href=clear_tag_href.clone()
                                reset_filters_href
                                total=selected_category_topic_count(&categories.items, selected_category_id.as_deref())
                                selected_category_id=selected_category_id.clone()
                                selected_topic_id=selected_topic_id.clone()
                                paging_busy=topics_busy
                                paging_error=topics_error
                                on_load_more=load_more_topics
                            />
                            </div> })}
                            <ForumThreadPanel
                                full_topic
                                block_layout
                                tag_feed_href=tag_feed_href.clone()
                                solution_route=solution_route.clone()
                                topic=selected_topic.clone()
                                replies=replies_page
                                paging_busy=replies_busy
                                paging_error=replies_error
                                jump_incomplete
                                numbered_jump
                                thread_start
                                linked_reply=linked_reply
                                focus_reply
                                thread_end
                                on_load_more=load_more_replies
                                replies_total=selected_topic
                                    .as_ref()
                                    .map(|topic| u64::try_from(topic.reply_count).unwrap_or_default())
                                    .unwrap_or_default()
                                read_state_available
                                on_mark_topic_read
                                on_reload_topic=on_post_submitted
                                mutation_busy
                            />
                        </div>
                    }.into_any()
                }
            }}
            {(full_topic && !related_rows.is_empty()).then(|| view! {
                <div lang=overview_locale.get_value() data-rustok-forum-part-source=block_layout.related_topics.then_some("related-topics-v1")>
                    <ForumRelatedTopics rows=related_rows locale=overview_locale.get_value() />
                </div>
            })}
        </div>

        {(!block_layout.composer && !block_layout.new_topic).then(|| view! {
            <ForumComposer
                categories=composer_categories
                on_submitted=on_post_submitted
            />
        })}
    }
}

#[component]
fn ForumRelatedTopics(rows: Vec<ForumRelatedTopicRow>, locale: Option<String>) -> impl IntoView {
    let heading = t(
        locale.as_deref(),
        "forum.thread.relatedTopics",
        "Other topics in this category",
    );
    let aria_label = heading.clone();
    let replies = t(locale.as_deref(), "forum.thread.repliesTitle", "Replies");
    view! {
        <section aria-label=aria_label class="min-w-0 space-y-3 rounded-[1.75rem] border border-border bg-card p-4 sm:p-6">
            <h2 class="text-lg font-semibold text-card-foreground">{heading}</h2>
            <ul class="divide-y divide-border">
                {rows.into_iter().map(|row| view! {
                    <li>
                        <a href=row.href class="flex min-w-0 flex-wrap items-center justify-between gap-2 py-3 text-sm hover:text-primary">
                            <bdi lang=row.locale dir="auto" class="min-w-0 flex-1 font-medium [overflow-wrap:anywhere]">{row.title}</bdi>
                            <span class="shrink-0 text-xs text-muted-foreground">{row.reply_count} " " {replies.clone()}</span>
                        </a>
                    </li>
                }).collect_view()}
            </ul>
        </section>
    }
}

struct ForumCategoryLinks {
    ancestors: Vec<ForumCategoryListItem>,
    children: Vec<ForumCategoryListItem>,
}

#[derive(Clone)]
struct ForumBreadcrumbItem {
    label: String,
    lang: Option<String>,
    href: Option<String>,
    current: bool,
}

#[derive(Clone)]
struct ForumBreadcrumbTrail {
    label: String,
    back: Option<(String, String)>,
    items: Vec<ForumBreadcrumbItem>,
}

#[component]
fn ForumBreadcrumbs(trail: ForumBreadcrumbTrail) -> impl IntoView {
    let ForumBreadcrumbTrail { label, back, items } = trail;
    let has_back = back.is_some();
    view! {
        <nav aria-label=label class="flex min-w-0 flex-wrap items-center gap-2 text-sm text-muted-foreground">
            {back.map(|(href, label)| view! {
                <a href=href class="inline-flex items-center gap-1.5 font-medium text-primary hover:underline">
                    <span aria-hidden="true">"←"</span>{label}
                </a>
            })}
            <ol class="flex min-w-0 flex-wrap items-center gap-2">
                {items.into_iter().enumerate().map(|(index, item)| view! {
                    <li class="flex min-w-0 items-baseline gap-2">
                        {(has_back || index > 0).then(|| view! { <span aria-hidden="true">"/"</span> })}
                        {if let Some(href) = item.href {
                            view! {
                                <a href=href class="min-w-0 hover:underline">
                                    <bdi lang=item.lang dir="auto" class="[overflow-wrap:anywhere]">{item.label}</bdi>
                                </a>
                            }.into_any()
                        } else {
                            view! {
                                <bdi lang=item.lang dir="auto" aria-current=item.current.then_some("page")
                                    class="min-w-0 font-semibold text-foreground [overflow-wrap:anywhere]">{item.label}</bdi>
                            }.into_any()
                        }}
                    </li>
                }).collect_view()}
            </ol>
        </nav>
    }
}

#[component]
fn ForumCategoryContext(
    header: Option<ForumCategoryListItem>,
    links: Option<ForumCategoryLinks>,
    tag_id: Option<uuid::Uuid>,
    search: StoredValue<Option<String>>,
    feed_tab: Option<&'static str>,
    locale: Option<String>,
) -> impl IntoView {
    let Some(ForumCategoryLinks { children, .. }) = links else {
        return ().into_any();
    };
    let children_label = t(
        locale.as_deref(),
        "forum.categories.subcategories",
        "Subcategories",
    );
    view! {
        <div class="space-y-4">
            {header.map(|category| view! {
                <div lang=category.effective_locale dir="auto">
                    <ForumCategoryCover url=category.cover_url.clone() />
                    <h1 data-rustok-forum-live-heading="category-v1" class="flex items-center gap-3 text-3xl font-semibold text-foreground">
                        <ForumCategoryImage url=category.image_url.clone()
                            fallback=category.icon.clone().unwrap_or_else(|| category.name.chars().take(2).collect::<String>().to_uppercase())
                            class="h-12 w-12 rounded-xl bg-primary/10 text-primary".to_string() />
                        <span class="min-w-0 [overflow-wrap:anywhere]">{category.name}</span>
                    </h1>
                    <p class="mt-2 text-sm text-muted-foreground [overflow-wrap:anywhere]">{category.description}</p>
                </div>
            })}
            {(!children.is_empty()).then(|| view! {
                <section aria-labelledby="forum-subcategories" class="space-y-3">
                    <h2 id="forum-subcategories" class="text-sm font-semibold text-foreground">{children_label}</h2>
                    <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                        {children.into_iter().filter_map(|category| {
                            let href = category_href(&category.effective_locale, &category.slug)?;
                            let href = search.with_value(|query| forum_storefront_feed_href(&href, tag_id, query.as_deref(), feed_tab));
                            Some(view! {
                                <a href=href lang=category.effective_locale dir="auto" class="min-w-0 rounded-2xl border border-border bg-background p-4 hover:border-primary/50">
                                    <span class="flex items-center gap-2 text-sm font-semibold">
                                        <ForumCategoryImage url=category.image_url.clone()
                                            fallback=category.icon.clone().unwrap_or_else(|| category.name.chars().take(2).collect::<String>().to_uppercase())
                                            class="h-8 w-8 rounded-lg bg-primary/10 text-xs text-primary".to_string() />
                                        <span class="min-w-0 [overflow-wrap:anywhere]">{category.name}</span>
                                    </span>
                                    <p class="mt-1 text-xs text-muted-foreground [overflow-wrap:anywhere]">{category.description}</p>
                                </a>
                            })
                        }).collect_view()}
                    </div>
                </section>
            })}
        </div>
    }.into_any()
}

#[component]
fn ForumCategoryRail(
    items: Vec<ForumCategoryListItem>,
    total: u64,
    selected_category_id: Option<String>,
    tag_id: Option<uuid::Uuid>,
    search: StoredValue<Option<String>>,
    feed_tab: Option<&'static str>,
    on_switch_to_overview: Callback<()>,
    #[prop(default = false)] hide_grid: bool,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let route_segment = route_context
        .route_segment
        .as_ref()
        .cloned()
        .unwrap_or_else(|| "forum".to_string());
    let module_route_base = route_context.module_route_base(route_segment.as_str());
    let categories_label = t(locale.as_deref(), "forum.categories.label", "Categories");
    let categories_title = t(locale.as_deref(), "forum.categories.title", "Community map");
    let grid_label = t(locale.as_deref(), "forum.categories.grid", "Grid");
    let grid_title = t(
        locale.as_deref(),
        "forum.categories.openMatrix",
        "Open category matrix with subcategories",
    );
    let category_totals_hint = t(
        locale.as_deref(),
        "forum.categories.overviewTotalsHint",
        "Category totals may include discussions unavailable to you.",
    );
    let categories_total_label = count_message(
        locale.as_deref(),
        "forum.categories.overviewTotalCount",
        "All categories: {count}",
        total,
    );
    let no_description_label = t(
        locale.as_deref(),
        "forum.categories.noDescription",
        "No description yet.",
    );
    let ui_content_lang = forum_storefront_content_lang(locale.as_deref().unwrap_or_default());
    let all_topics_active = selected_category_id.is_none();
    let all_topics_href = search.with_value(|query| {
        forum_storefront_feed_href(&module_route_base, tag_id, query.as_deref(), feed_tab)
    });
    let all_topics_label = t(
        locale.as_deref(),
        "forum.categories.allTopics",
        "All topics",
    );
    let all_topics_hint = t(
        locale.as_deref(),
        "forum.categories.allTopicsHint",
        "View discussions across all categories",
    );
    let mobile_open = RwSignal::new(false);
    let selected_category = selected_category_id
        .as_ref()
        .and_then(|id| items.iter().find(|item| &item.id == id));
    let current_label = selected_category
        .map(|item| item.name.clone())
        .unwrap_or_else(|| {
            if all_topics_active {
                all_topics_label.clone()
            } else {
                categories_label.clone()
            }
        });
    let current_lang = selected_category
        .map(|item| forum_storefront_content_lang(item.effective_locale.as_str()))
        .unwrap_or_else(|| ui_content_lang.clone());
    let mobile_categories_label = categories_label.clone();
    let category_list_ref = NodeRef::<leptos::html::Div>::new();

    #[cfg(target_arch = "wasm32")]
    {
        use leptos::ev;
        use leptos::leptos_dom::helpers::{request_animation_frame, window_event_listener};
        use leptos::wasm_bindgen::JsCast;
        use rustok_ui_leptos::toc::reveal_scrollport_item;

        let (viewport_revision, set_viewport_revision) = signal(0_u32);
        let resize = window_event_listener(ev::resize, move |_| {
            let _ = set_viewport_revision.try_update(|value| *value = value.wrapping_add(1));
        });
        on_cleanup(move || resize.remove());
        Effect::new(move |_| {
            let _ = viewport_revision.get();
            let _ = mobile_open.get();
            if category_list_ref.get().is_none() {
                return;
            }
            request_animation_frame(move || {
                let Some(list) = category_list_ref.try_get_untracked().flatten() else {
                    return;
                };
                reveal_scrollport_item(
                    list.unchecked_ref::<web_sys::Element>(),
                    r#":scope > a[aria-current="page"]"#,
                );
            });
        });
    }

    view! {
        <aside class="space-y-4 rounded-[1.75rem] border border-border bg-card p-5 shadow-sm xl:sticky xl:top-6 xl:self-start">
            <div class="flex min-w-0 items-center justify-between gap-2 xl:items-start">
                <button type="button" aria-expanded=move || mobile_open.get().to_string()
                    on:click=move |_| mobile_open.update(|open| *open = !*open)
                    class="flex min-w-0 flex-1 items-center justify-between gap-2 text-start xl:hidden">
                    <span class="min-w-0">
                        <span class="block text-xs font-semibold uppercase tracking-wider text-muted-foreground">{mobile_categories_label}</span>
                        <bdi lang=current_lang dir="auto" class="block text-sm font-semibold text-foreground [overflow-wrap:anywhere]">{current_label}</bdi>
                    </span>
                    <span aria-hidden="true" class="shrink-0 text-lg leading-none text-muted-foreground">{move || if mobile_open.get() { "−" } else { "+" }}</span>
                </button>
                <div class="hidden min-w-0 xl:block">
                    <p class="text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                        {categories_label}
                    </p>
                    <h3 class="mt-2 text-xl font-semibold text-card-foreground">{categories_title}</h3>
                    <p class="mt-2 text-sm leading-6 text-muted-foreground">
                        {categories_total_label}
                    </p>
                    <p class="mt-1 text-xs text-muted-foreground">{category_totals_hint.clone()}</p>
                </div>
                <button
                    type="button"
                    title=grid_title
                    class:hidden=hide_grid
                    class="shrink-0 rounded-full border border-border bg-background p-2 text-xs font-medium text-muted-foreground transition hover:border-primary hover:text-foreground"
                    on:click=move |_| on_switch_to_overview.run(())
                >
                    {grid_label} " " <span aria-hidden="true">"⊞"</span>
                </button>
            </div>

            <div node_ref=category_list_ref class=move || if mobile_open.get() {
                "max-h-[50vh] space-y-2 overflow-y-auto pe-1 xl:max-h-[65vh]"
            } else {
                "hidden max-h-[50vh] space-y-2 overflow-y-auto pe-1 xl:block xl:max-h-[65vh]"
            }>
                <a
                    href=all_topics_href
                    aria-current=all_topics_active.then_some("page")
                    on:click=move |_| mobile_open.set(false)
                    class=format!("relative block overflow-hidden rounded-[1.35rem] border p-4 transition {}", forum_storefront_category_card_class(all_topics_active))
                >
                    <span class=if all_topics_active { "absolute inset-y-0 start-0 w-1.5 bg-primary" } else { "absolute inset-y-0 start-0 w-1.5 bg-transparent" }></span>
                    <div class="ps-3">
                        <h4 class="text-sm font-semibold text-foreground">{all_topics_label}</h4>
                        <p class="mt-1 text-xs text-muted-foreground">{all_topics_hint}</p>
                    </div>
                </a>
                {items.into_iter().map(|item| {
                    let is_subcategory = item.parent_id.is_some();
                    let subcategory_indent = if is_subcategory { "ms-3 w-[calc(100%-0.75rem)] border-dashed" } else { "" };
                    let labels = ForumStorefrontCategoryRailLabels {
                        no_description: no_description_label.clone(),
                    };
                    let content_lang = forum_storefront_content_lang(item.effective_locale.as_str());
                    let description_lang = if item
                        .description
                        .as_deref()
                        .map(str::trim)
                        .is_some_and(|value| !value.is_empty())
                    {
                        content_lang.clone()
                    } else {
                        ui_content_lang.clone()
                    };
                    let card = search.with_value(|query| forum_storefront_category_card_view_model(
                        module_route_base.as_str(),
                        &item,
                        selected_category_id.as_deref(),
                        tag_id,
                        query.as_deref(),
                        feed_tab,
                        &labels,
                    ));
                    let topic_count_label = count_message(
                        locale.as_deref(),
                        "forum.categories.overviewTopicCount",
                        "Topics: {count}",
                        i64::from(card.topic_count),
                    );
                    let topic_count_hint = category_totals_hint.clone();
                    view! {
                        <a
                            class=format!(
                                "relative block overflow-hidden rounded-[1.35rem] border p-4 transition {} {}",
                                card.container_class,
                                subcategory_indent
                            )
                            href=card.href
                            aria-current=card.is_active.then_some("page")
                            on:click=move |_| mobile_open.set(false)
                        >
                            <span class=format!("absolute inset-y-0 start-0 w-1.5 {}", card.accent_class)></span>
                            <div class="ps-3">
                                <div class="flex flex-wrap items-start justify-between gap-2">
                                    <div class="min-w-0 flex-1 basis-24">
                                        <h4
                                            data-forum-target-localized=""
                                            lang=content_lang
                                            dir="auto"
                                            class="flex items-center gap-1.5 text-sm font-semibold text-foreground"
                                        >
                                            {is_subcategory.then(|| view! { <span aria-hidden="true" class="text-xs text-muted-foreground">"↳"</span> })}
                                            <ForumCategoryImage url=item.image_url.clone()
                                                fallback=item.icon.clone().unwrap_or_else(|| item.name.chars().take(1).collect::<String>().to_uppercase())
                                                class="h-6 w-6 rounded-md bg-primary/10 text-xs text-primary".to_string() />
                                            <span class="min-w-0 [overflow-wrap:anywhere]">{card.name}</span>
                                        </h4>
                                        <p
                                            data-forum-route-identifier=""
                                            dir="ltr"
                                            class="mt-1 text-xs text-muted-foreground [overflow-wrap:anywhere]"
                                        >{card.slug_badge}</p>
                                    </div>
                                    <span title=topic_count_hint class="max-w-full rounded-full border border-border px-2 py-0.5 text-[11px] font-medium text-muted-foreground [overflow-wrap:anywhere]">
                                        {topic_count_label}
                                    </span>
                                </div>
                                <p
                                    data-forum-target-localized=""
                                    lang=description_lang
                                    dir="auto"
                                    class="mt-3 line-clamp-3 text-sm text-muted-foreground [overflow-wrap:anywhere]"
                                >
                                    {card.description}
                                </p>
                            </div>
                        </a>
                    }
                }).collect_view()}
            </div>
        </aside>
    }
}

#[component]
fn ForumThreadPanel(
    full_topic: bool,
    block_layout: ForumBlockLayout,
    tag_feed_href: String,
    solution_route: Option<(uuid::Uuid, String)>,
    topic: Option<ForumTopicDetail>,
    replies: RwSignal<ForumReplyPage>,
    replies_total: u64,
    read_state_available: bool,
    on_mark_topic_read: Callback<String>,
    on_reload_topic: Callback<String>,
    mutation_busy: ReadSignal<bool>,
    paging_busy: ReadSignal<bool>,
    paging_error: ReadSignal<Option<String>>,
    jump_incomplete: ReadSignal<bool>,
    numbered_jump: RwSignal<Option<(NonZeroUsize, bool)>>,
    thread_start: NodeRef<leptos::html::Div>,
    linked_reply: Option<uuid::Uuid>,
    focus_reply: RwSignal<Option<uuid::Uuid>>,
    thread_end: NodeRef<leptos::html::Div>,
    on_load_more: Callback<ForumReplyNavigation>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale;
    let open_thread_title = t(locale.as_deref(), "forum.thread.openTitle", "Open a thread");
    let open_thread_body = t(
        locale.as_deref(),
        "forum.thread.openBody",
        "Pick a topic from the feed to read the opening post and latest replies.",
    );
    let Some(topic) = topic else {
        return view! {
            <aside class="rounded-[1.75rem] border border-dashed border-border p-8 text-center xl:sticky xl:top-6 xl:self-start">
                <h3 class="text-lg font-semibold text-card-foreground">{open_thread_title}</h3>
                <p class="mt-2 text-sm text-muted-foreground">
                    {open_thread_body}
                </p>
            </aside>
        }.into_any();
    };

    let topic_id = topic.id.clone();
    let topic_title = topic.title.clone();
    let author_id = topic.author_id.clone();
    let status_class = topic_status_class(topic.status.as_str());
    // The owner refuses replies into a locked or non-open topic, so the composer
    // affordances are hidden here instead of failing after submit.
    let scope = expect_context::<ForumAuth>();
    let can_reply = forum_storefront_topic_accepts_reply(topic.status.as_str(), topic.is_locked);
    let can_manage_solution = full_topic && topic.can_manage_solution && scope.can_write();
    let cover_url = RwSignal::new(topic.cover_url.clone());
    let on_cover_change = Callback::new(move |url: Option<String>| {
        let _ = cover_url.try_set(url);
    });
    // An override exists only after the owner confirms the operation. Keep the
    // loaded reply pages and use it for the badge, outline and shortcut together.
    let solution_override = RwSignal::new(None::<Option<String>>);
    let initial_solution = StoredValue::new(topic.solution_reply_id.clone());
    let solution_id = Memo::new(move |_| {
        solution_override
            .get()
            .unwrap_or_else(|| initial_solution.get_value())
    });
    let solution_busy = RwSignal::new(false);
    let solution_issue = RwSignal::new(None::<bool>);
    let change_topic_id = topic_id.clone();
    let reload_topic_id = topic_id.clone();
    let change_solution = Callback::new(move |reply_id: String| {
        if !can_manage_solution
            || !scope.can_write()
            || solution_busy.get_untracked()
            || solution_issue.get_untracked() == Some(true)
        {
            return;
        }
        let clear = solution_id.get_untracked().as_deref() == Some(reply_id.as_str());
        let topic_id = change_topic_id.clone();
        solution_busy.set(true);
        solution_issue.set(None);
        spawn_local(async move {
            if !scope.can_write() || solution_busy.try_get_untracked().is_none() {
                return;
            }
            let result = transport::change_storefront_topic_solution(
                scope,
                topic_id,
                reply_id.clone(),
                clear,
            )
            .await;
            if !scope.can_write() || solution_busy.try_get_untracked().is_none() {
                return;
            }
            match result {
                Ok(true) => solution_override.set(Some((!clear).then_some(reply_id))),
                Ok(false) => solution_issue.set(Some(true)),
                Err(_) => solution_issue.set(Some(false)),
            }
            solution_busy.set(false);
        });
    });
    let solution_changed_label = t(
        locale.as_deref(),
        "forum.topic.solutionChanged",
        "The accepted answer changed. Reload the discussion to see it.",
    );
    let solution_failed_label = t(
        locale.as_deref(),
        "forum.topic.errorChangeSolution",
        "Could not update the accepted answer.",
    );
    let reload_solution_label = t(
        locale.as_deref(),
        "forum.topic.reloadSolution",
        "Reload discussion",
    );
    let body = topic.body.clone();
    let outline_title = topic.title.clone();
    let outline_label = t(
        locale.as_deref(),
        "forum.thread.contents",
        "In this discussion",
    );
    let outline_replies = t(locale.as_deref(), "forum.thread.repliesTitle", "Replies");
    let solution_label = t(
        locale.as_deref(),
        "forum.topic.jumpToSolution",
        "Go to accepted answer",
    );
    let outline_accepted_answer = t(
        locale.as_deref(),
        "forum.reply.acceptedAnswer",
        "Accepted answer",
    );
    let to_top_label = t(
        locale.as_deref(),
        "forum.timeline.toTop",
        "Jump to the first post",
    );
    let body_locale = topic.effective_locale.clone();
    let content_lang = forum_storefront_content_lang(topic.effective_locale.as_str());
    let pinned_label = t(locale.as_deref(), "forum.topic.pinned", "Pinned");
    let locked_label = t(locale.as_deref(), "forum.topic.locked", "Locked");
    let slug_label = slug_message(
        locale.as_deref(),
        "forum.thread.slug",
        "slug: {slug}",
        topic.slug.as_str(),
    );
    let replies_title = t(locale.as_deref(), "forum.thread.repliesTitle", "Replies");
    let replies_total_label = count_message(
        locale.as_deref(),
        "forum.thread.repliesTotal",
        "{count} total",
        replies_total,
    );
    let no_replies_label = t(
        locale.as_deref(),
        "forum.thread.noReplies",
        "No replies yet.",
    );
    let load_more_label = t(
        locale.as_deref(),
        "forum.thread.loadMore",
        "Load more replies",
    );
    let loading_label = t(locale.as_deref(), "forum.thread.loading", "Loading…");
    let page_error_label = t(
        locale.as_deref(),
        "forum.thread.pageFailed",
        "Could not load the next replies page",
    );
    let paging_locale = locale.clone();
    let permalink_base = topic_href(&topic.id, &topic.effective_locale, &topic.slug);
    let actions_target = ForumTopicActionTarget::new(&topic, read_state_available, full_topic);
    let linked_reply_unavailable = t(
        locale.as_deref(),
        "forum.thread.linkedReplyUnavailable",
        "The linked reply is unavailable.",
    );
    let continue_to_reply = t(
        locale.as_deref(),
        "forum.thread.continueToReply",
        "Continue to linked reply",
    );
    let permalink_label = t(
        locale.as_deref(),
        "forum.thread.replyPermalink",
        "Link to reply",
    );
    let resume_jump_label = t(locale.as_deref(), "forum.timeline.toEnd", "Jump to end");
    let incomplete_label = t(
        locale.as_deref(),
        "forum.thread.jumpIncomplete",
        "More replies remain. Use Jump to end again to keep going.",
    );
    let posts_root = NodeRef::<leptos::html::Aside>::new();
    let opening_root = NodeRef::<leptos::html::Div>::new();
    let replies_root = NodeRef::<leptos::html::Div>::new();
    let current_post = thread_reading_position(posts_root, opening_root, replies_root, replies);
    // Keep the disclosure stable when the reactive reply-page outline is rebuilt.
    let outline_open = RwSignal::new(false);
    let active_outline_id = Memo::new(move |_| {
        let index = current_post
            .get()
            .checked_sub(2)
            .and_then(|index| usize::try_from(index).ok());
        replies.with(|page| {
            index
                .and_then(|index| page.items.get(index))
                .map(|reply| thread_reply_anchor(&reply.id))
                .unwrap_or_else(|| "forum-thread-top".to_owned())
        })
    });

    let locale_for_parts = locale.clone();
    let outline_locale = locale.clone();
    let opening_view = view! {
        <>
                <div class="scroll-mt-24 space-y-3" id="forum-thread-top" node_ref=thread_start data-thread-post-number="1" tabindex="-1">
                <div class="flex flex-wrap items-center gap-2">
                    <span class=forum_storefront_status_badge_class(status_class)>
                        {crate::i18n::status_label(
                            locale.as_deref(),
                            topic.status.as_str(),
                        )}
                    </span>
                    <span dir="ltr" class="rounded-full border border-border px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
                        {topic.effective_locale.clone()}
                    </span>
                    {topic.is_pinned.then(|| view! {
                        <span class="rounded-full bg-amber-500/15 px-2.5 py-1 text-[11px] font-medium text-amber-700 dark:text-amber-300">
                            {pinned_label}
                        </span>
                    })}
                    {topic.is_locked.then(|| view! {
                        <span class="rounded-full bg-destructive/10 px-2.5 py-1 text-[11px] font-medium text-destructive">
                            {locked_label}
                        </span>
                    })}
                </div>
                <div>
                    {if full_topic {
                        view! {
                            <h1 data-rustok-forum-live-heading="topic-v1" data-forum-target-localized="" lang=content_lang.clone() dir="auto"
                                class="text-2xl font-semibold text-card-foreground [overflow-wrap:anywhere]">{topic.title}</h1>
                        }.into_any()
                    } else {
                        view! {
                            <h3 data-forum-target-localized="" lang=content_lang.clone() dir="auto"
                                class="text-2xl font-semibold text-card-foreground [overflow-wrap:anywhere]">{topic.title}</h3>
                        }.into_any()
                    }}
                    <p
                        data-forum-route-identifier=""
                        dir="ltr"
                        class="mt-2 text-sm text-muted-foreground [overflow-wrap:anywhere]"
                    >{slug_label}</p>
                </div>
                {move || cover_url.get().map(|url| view! {
                    <ForumTopicCoverBanner url />
                })}
                {(full_topic && topic.can_manage_cover && scope.can_write()).then(|| view! {
                    <TopicCoverEditor topic_id=topic_id.clone()
                        topic_locale=topic.effective_locale.clone() locale=locale.clone()
                        on_cover_change />
                })}
                <ForumAuthorBadge author_id />
                <RichTextHtml
                    view=body
                    content_locale=body_locale
                    class="richtext text-sm leading-7 text-muted-foreground"
                />
                <SavedQuoteList references=topic.saved_quotes />
                {(!block_layout.actions).then(|| view! {
                    <ForumTopicActions target=actions_target mutation_busy on_mark_topic_read />
                })}
            </div>

            {if topic.tag_terms.is_empty() {
                view! { <span class="hidden"></span> }.into_any()
            } else {
                view! {
                    <div class="flex flex-wrap gap-2" lang=content_lang.clone()
                        data-rustok-forum-part-source=block_layout.tags.then_some("tags-v1")>
                        {topic.tag_terms.into_iter().map(|tag| view! {
                            <a
                                href=forum_storefront_tag_href(&tag_feed_href, Some(tag.id))
                                data-forum-target-localized=""
                                lang=content_lang.clone()
                                dir="auto"
                                class="rounded-full border border-border px-3 py-1 text-xs text-muted-foreground hover:underline"
                            >
                                {format!("#{}", tag.name)}
                            </a>
                        }).collect_view()}
                    </div>
                }.into_any()
            }}

            {move || {
                let id = solution_id.get()?;
                let href = if replies.with(|page| page.items.iter().any(|reply| reply.id == id)) {
                    format!("#{}", thread_reply_anchor(&id))
                } else {
                    let (_, href) = solution_route.as_ref().filter(|(reply, _)| reply.to_string() == id)?;
                    href.clone()
                };
                Some(view! {
                    <a href=href class="inline-flex rounded-full border border-primary/30 px-3 py-1 text-xs font-medium text-primary hover:underline">
                        {solution_label.clone()}
                    </a>
                })
            }}
        </>
    };
    let replies_view = view! {
        <>
            {move || solution_issue.get().map(|changed| {
                let label = if changed { solution_changed_label.clone() } else { solution_failed_label.clone() };
                let topic_id = reload_topic_id.clone();
                let reload_label = reload_solution_label.clone();
                view! {
                    <div class="space-y-1">
                        <p role="status" class="text-sm text-destructive">{label}</p>
                        {changed.then(|| view! {
                            <button type="button" class="text-xs underline"
                                on:click=move |_| on_reload_topic.run(topic_id.clone())
                            >{reload_label}</button>
                        })}
                    </div>
                }
            })}
            <div data-forum-thread-replies="" class="rounded-[1.35rem] border border-border bg-background p-3 sm:p-4">
                <div class="flex items-center justify-between gap-3">
                    <h2 id=FORUM_THREAD_REPLIES_ANCHOR tabindex="-1" class="scroll-mt-24 text-sm font-semibold text-foreground">{replies_title}</h2>
                    <span class="text-xs text-muted-foreground">{replies_total_label}</span>
                </div>
                {move || {
                    let page = replies.get();
                    // Read the cursor and the loaded count before `items` moves into the list.
                    let has_more = page.has_more();
                    let missing_link = linked_reply.filter(|id| {
                        let id = id.to_string();
                        !page.items.iter().any(|reply| reply.id == id)
                    });
                    let loaded = count_message(
                        paging_locale.as_deref(),
                        "forum.thread.loaded",
                        "{count} loaded",
                        u64::try_from(page.items.len()).unwrap_or(u64::MAX).saturating_add(1),
                    );
                    let body = if page.items.is_empty() {
                        view! {
                            <p class="mt-3 text-sm text-muted-foreground">
                                {no_replies_label.clone()}
                            </p>
                        }
                        .into_any()
                    } else {
                        let numbers = thread_post_numbers(&page.items);
                        let cards = page.items.iter().cloned().enumerate().map(|(index, reply)| {
                            let parent_number = reply.parent_reply_id.as_deref().and_then(|id| numbers.get(id).copied());
                            view! {
                                        <ReplyCard
                                            reply
                                            post_number=index.saturating_add(2)
                                            parent_number
                                            topic_id=topic_id.clone()
                                            topic_title=topic_title.clone()
                                            can_reply
                                            can_manage_solution
                                            solution_id
                                            solution_override
                                            solution_busy
                                            solution_issue
                                            change_solution
                                            focus_reply
                                            permalink_base=permalink_base.clone()
                                            permalink_label=permalink_label.clone()
                                        />
                            }
                        }).collect_view();
                        view! {
                            <div data-forum-reply-list="" class="mt-4 space-y-3">{cards}</div>
                        }
                        .into_any()
                    };
                    // The owner's cursor is the only source of "more exists": the control disappears
                    // when the thread is exhausted, and a failed page is named instead of silently
                    // leaving the list short.
                    let footer = {
                        let page_error_label = page_error_label.clone();
                        let loading_label = loading_label.clone();
                        let load_more_label = load_more_label.clone();
                        view! {
                            <div class="mt-4 space-y-2">
                                {paging_error.get().map(move |message| view! {
                                    <p class="rounded-xl border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">
                                        {format!("{}: {message}", page_error_label.clone())}
                                    </p>
                                })}
                                <div class="flex flex-wrap items-center justify-between gap-3">
                                    <span class="text-xs text-muted-foreground">
                                        {loaded}
                                    </span>
                                    {has_more.then(move || {
                                        let loading_label = loading_label.clone();
                                        let load_more_label = load_more_label.clone();
                                        view! {
                                            <button
                                                type="button"
                                                class="inline-flex items-center gap-1.5 rounded-xl border border-primary/30 bg-primary/5 px-4 py-2 text-sm font-semibold text-primary transition hover:bg-primary/10 disabled:cursor-not-allowed disabled:opacity-60"
                                                disabled=move || paging_busy.get()
                                                on:click=move |_| on_load_more.run(ForumReplyNavigation::NextPage)
                                            >
                                                {move || if paging_busy.get() {
                                                    loading_label.clone()
                                                } else {
                                                    load_more_label.clone()
                                                }}
                                            </button>
                                        }
                                    })}
                                </div>
                            </div>
                        }
                    };
                    view! {
                        <>
                            {body}
                            {footer}
                            {missing_link.map(|id| {
                                let unavailable = linked_reply_unavailable.clone();
                                let resume = continue_to_reply.clone();
                                if has_more {
                                    view! {
                                        <Button variant=ButtonVariant::Outline size=Size::Sm loading=paging_busy
                                            on_click=Box::new(move || on_load_more.run(ForumReplyNavigation::Reply(id)))>
                                            {resume}
                                        </Button>
                                    }.into_any()
                                } else {
                                    view! { <p role="status" class="mt-2 text-sm text-muted-foreground">{unavailable}</p> }.into_any()
                                }
                            })}
                        </>
                    }
                    .into_any()
                }}
            </div>
            <div id="forum-thread-end" node_ref=thread_end tabindex="-1" class="scroll-mt-24">
                <p role="status" class="text-sm text-muted-foreground">
                    {move || jump_incomplete.get().then(|| incomplete_label.clone())}
                </p>
                {move || {
                    let resume_jump_label = resume_jump_label.clone();
                    jump_incomplete.get().then(|| view! {
                        <Button variant=ButtonVariant::Outline size=Size::Sm loading=paging_busy
                            on_click=Box::new(move || on_load_more.run(ForumReplyNavigation::End))>
                            {resume_jump_label}
                        </Button>
                    })
                }}
                {(full_topic || replies_total > 0).then(|| view! {
                    <a href="#forum-thread-top" class=if full_topic {
                        "inline-flex text-xs text-muted-foreground hover:underline lg:hidden"
                    } else {
                        "inline-flex text-xs text-muted-foreground hover:underline"
                    }>
                        {to_top_label}
                    </a>
                })}
            </div>
        </>
    };

    view! {
        <div class=if full_topic && (block_layout.outline || (block_layout.opening && block_layout.replies)) { "grid min-w-0 gap-4" } else if full_topic { "grid min-w-0 gap-4 lg:grid-cols-[minmax(0,1fr)_15rem]" } else { "grid min-w-0 content-start gap-3 xl:self-start" }>
        {move || {
            let page = replies.get();
            let loaded = u64::try_from(page.items.len()).unwrap_or(u64::MAX).saturating_add(1);
            let has_more = page.has_more();
            let total = if has_more {
                replies_total.saturating_add(1).max(loaded.saturating_add(1))
            } else {
                loaded
            };
            let mut items = vec![TocItem::new("forum-thread-top", outline_title.clone(), 2)];
            if !page.items.is_empty() {
                items.push(TocItem::new(FORUM_THREAD_REPLIES_ANCHOR, outline_replies.clone(), 2));
                items.extend(page.items.iter().enumerate().map(|(index, reply)| {
                    let number = index + 2;
                    let accepted = solution_override.with(|current| match current {
                        Some(solution) => solution.as_deref() == Some(reply.id.as_str()),
                        None => reply.is_solution,
                    });
                    let label = if accepted {
                        format!("#{number} · {outline_accepted_answer}")
                    } else {
                        format!("#{number}")
                    };
                    TocItem::new(thread_reply_anchor(&reply.id), label, 3)
                }));
            }
            view! {
                <div class:hidden=move || !full_topic && total <= 1 && numbered_jump.get().is_none()
                    lang=outline_locale.clone() data-rustok-forum-part-source=block_layout.outline.then_some("outline-v1")
                    class=if block_layout.outline || (block_layout.opening && block_layout.replies) {
                        "min-w-0 self-start space-y-3"
                    } else if full_topic {
                    "row-start-1 min-w-0 self-start space-y-3 lg:sticky lg:top-20 lg:col-start-2"
                } else {
                    "min-w-0 self-start"
                }>
                    {full_topic.then(|| view! { <TableOfContents items active_item_id=Signal::from(active_outline_id) mobile_open=outline_open title=outline_label.clone() sticky=false class="[&_ul]:max-h-40 lg:[&_ul]:max-h-[45vh]".to_string() /> })}
                    <TimelineScroller current_post loaded_posts=loaded total_posts=total has_more paging_busy numbered_jump compact=true
                        on_jump_to_end=Callback::new(move |_| on_load_more.run(ForumReplyNavigation::End))
                        on_jump_to_post=Callback::new(move |post| on_load_more.run(ForumReplyNavigation::Post(post))) />
                </div>
            }
        }}
            <aside node_ref=posts_root data-rustok-forum-thread-root="true" class=if full_topic {
                "min-w-0 space-y-4 rounded-[1.75rem] border border-border bg-card p-4 sm:p-6 lg:col-start-1 lg:row-start-1"
            } else {
                "min-w-0 space-y-4 rounded-[1.75rem] border border-border bg-card p-4 overflow-hidden"
            }>
                {if block_layout.opening {
                    view! { <div node_ref=opening_root class="space-y-4" lang=locale_for_parts.clone() dir="auto"
                        data-rustok-forum-part-source="opening-v1">{opening_view}</div> }.into_any()
                } else {
                    opening_view.into_any()
                }}
                {if block_layout.replies {
                    view! { <div node_ref=replies_root class="space-y-4" lang=locale_for_parts.clone()
                        data-rustok-forum-part-source="replies-v1">{replies_view}</div> }.into_any()
                } else {
                    replies_view.into_any()
                }}
        </aside>
    </div>
    }.into_any()
}

#[component]
fn ReplyCard(
    reply: ForumReplyDetail,
    post_number: usize,
    parent_number: Option<usize>,
    topic_id: String,
    topic_title: String,
    can_reply: bool,
    can_manage_solution: bool,
    solution_id: Memo<Option<String>>,
    solution_override: RwSignal<Option<Option<String>>>,
    solution_busy: RwSignal<bool>,
    solution_issue: RwSignal<Option<bool>>,
    change_solution: Callback<String>,
    focus_reply: RwSignal<Option<uuid::Uuid>>,
    permalink_base: Option<String>,
    permalink_label: String,
) -> impl IntoView {
    let scope = expect_context::<ForumAuth>();
    let composer = use_context::<ComposerSignal>();
    let author_id = reply.author_id.clone();
    let status_class = topic_status_class(reply.status.as_str());
    let content = reply.content.clone();
    let content_locale = reply.effective_locale.clone();
    let quote_locale = content_locale.clone();
    let rendered_revision_id = forum_storefront_quote_revision(
        reply
            .quote_revision_id
            .as_deref()
            .and_then(|revision| revision.parse::<i64>().ok()),
    );
    let reply_id = reply.id.clone();
    let quoted_text = reply.content_plain_text.clone();
    let rendered_document = content.document.clone();
    let node = NodeRef::<leptos::html::Article>::new();
    let permalink =
        permalink_base.and_then(|path| forum_storefront_linked_reply_href(&path, &reply_id));
    let anchor_id = forum_query_uuid(&reply_id);
    Effect::new(move |_| {
        if anchor_id.is_some() && focus_reply.get() == anchor_id {
            request_animation_frame(move || {
                if scope.current()
                    && focus_reply.try_get_untracked() == Some(anchor_id)
                    && let Some(Some(article)) = node.try_get_untracked()
                    && article.is_connected()
                {
                    if article.focus().is_err() {
                        leptos::logging::warn!("Could not focus the linked forum reply");
                    }
                    article.scroll_into_view();
                    focus_reply.set(None);
                }
            });
        }
    });
    let quote_source_active = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let source_cleanup = quote_source_active.clone();
    on_cleanup(move || source_cleanup.store(false, std::sync::atomic::Ordering::Release));
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let reply_label = t(
        route_context.locale.as_deref(),
        "forum.thread.reply",
        "Reply",
    );
    let accepted_answer_label = t(
        route_context.locale.as_deref(),
        "forum.reply.acceptedAnswer",
        "Accepted answer",
    );
    let accept_label = t(
        route_context.locale.as_deref(),
        "forum.reply.acceptSolution",
        "Accept answer",
    );
    let remove_label = t(
        route_context.locale.as_deref(),
        "forum.reply.removeSolution",
        "Remove accepted answer",
    );
    let can_choose_answer = can_manage_solution && reply.status == "approved";
    let badge_id = reply_id.clone();
    let reply_is_solution = reply.is_solution;
    let action_id = reply_id.clone();
    let parent_link = reply
        .parent_reply_id
        .as_ref()
        .zip(parent_number)
        .map(|(id, number)| {
            (
                format!("#{}", thread_reply_anchor(id)),
                reply_parent_label(route_context.locale.as_deref(), number),
            )
        });
    let quote_label = t(
        route_context.locale.as_deref(),
        "forum.thread.quote",
        "Quote",
    );
    let quote_title = t(
        route_context.locale.as_deref(),
        "forum.thread.quoteTitle",
        "Quote this reply",
    );

    view! {
        <article id=thread_reply_anchor(&reply_id) node_ref=node data-thread-post-number=post_number.to_string() tabindex="-1"
            class="scroll-mt-24 rounded-[1.15rem] border border-border bg-card p-4 target:ring-2 target:ring-primary/40 focus:ring-2 focus:ring-primary/40">
            <div class="flex flex-wrap items-center justify-between gap-3">
                <span class=forum_storefront_status_badge_class(status_class)>
                {crate::i18n::status_label(
                    route_context.locale.as_deref(),
                    reply.status.as_str(),
                )}
            </span>
                <div class="flex flex-wrap items-center gap-2">
                    <span dir="ltr" class="text-[11px] font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                        {reply.effective_locale}
                    </span>
                    {match permalink {
                        Some(href) => view! {
                            <a href=href title=permalink_label class="text-xs text-muted-foreground hover:underline">
                                {format!("#{post_number}")}
                            </a>
                        }.into_any(),
                        None => view! { <span class="text-xs text-muted-foreground">{format!("#{post_number}")}</span> }.into_any(),
                    }}
                    <ReportControl is_topic=false target_id=reply_id.clone() />
                    {can_choose_answer.then(|| {
                        let label_id = action_id.clone();
                        view! {
                            <button type="button"
                                class="rounded-lg border border-border px-2 py-0.5 text-xs hover:bg-muted disabled:opacity-60"
                                disabled=move || solution_busy.get() || solution_issue.get() == Some(true)
                                on:click=move |_| change_solution.run(action_id.clone())
                            >
                                {move || if solution_id.get().as_deref() == Some(label_id.as_str()) {
                                    remove_label.clone()
                                } else {
                                    accept_label.clone()
                                }}
                            </button>
                        }
                    })}
                    {(can_reply && scope.can_write()).then(|| {
                        let (reply_id, topic_id, topic_title) = (reply_id.clone(), topic_id.clone(), topic_title.clone());
                        view! {
                            <button type="button" class="rounded-lg border border-border px-2 py-0.5 text-xs hover:bg-muted"
                                on:click=move |_| {
                                    if scope.can_write() && let Some(composer) = composer {
                                        let _ = composer.try_update(|state| state.open_reply(topic_id.clone(), topic_title.clone(), Some(reply_id.clone())));
                                    }
                                }
                            >{reply_label.clone()}</button>
                        }
                    })}
                    {(can_reply && scope.can_write()).then(|| {
                        let reply_id = reply_id.clone();
                        let quoted_text = quoted_text.clone();
                        let rendered_document = rendered_document.clone();
                        let quote_source_active = quote_source_active.clone();
                        let quote_locale = quote_locale.clone();
                        let topic_id = topic_id.clone();
                        let topic_title = topic_title.clone();
                        view! {
                            <button
                                type="button"
                                class="rounded-lg border border-border px-2 py-0.5 text-xs text-muted-foreground transition hover:bg-muted hover:text-foreground"
                                title=quote_title.clone()
                                on:click=move |_| {
                                    if !scope.can_write() {
                                        return;
                                    }
                                    let Some(composer) = composer else {
                                        return;
                                    };
                                    let reply_id = reply_id.clone();
                                    let quoted_text = quoted_text.clone();
                                    let rendered_document = rendered_document.clone();
                                    let quote_source_active = quote_source_active.clone();
                                    let topic_id = topic_id.clone();
                                    let topic_title = topic_title.clone();
                                    let locale = quote_locale.clone();
                                    let Some(generation) = composer.try_update(|state| {
                                        state.begin_reply_quote(topic_id, topic_title)
                                    }).flatten() else {
                                        return;
                                    };
                                    // Verify only the revision captured with the displayed reply.
                                    // A later relation revision, even with identical text, is not its identity.
                                    spawn_local(async move {
                                        if !scope.can_write() || !quote_source_active.load(std::sync::atomic::Ordering::Acquire) {
                                            return;
                                        }
                                        let revision_id = if let Some(revision_id) = rendered_revision_id {
                                            match transport::fetch_storefront_quote_content_scoped(
                                                scope,
                                                StorefrontForumQuoteTargetKind::Reply,
                                                reply_id.clone(),
                                                revision_id,
                                                locale.clone(),
                                            ).await {
                                                Ok(Some(snapshot)) => verified_reply_quote_revision(
                                                    &reply_id, &locale, revision_id, &quoted_text, &rendered_document, &snapshot,
                                                ),
                                                Ok(None) | Err(_) => None,
                                            }
                                        } else {
                                            None
                                        };
                                        if scope.can_write()
                                            && quote_source_active.load(std::sync::atomic::Ordering::Acquire)
                                            && composer.try_get_untracked().is_some() {
                                            composer.update(|state| state.finish_reply_quote(
                                                generation,
                                                ComposerQuote {
                                                    target_kind: "REPLY".to_string(),
                                                    target_id: reply_id,
                                                    revision_id,
                                                    author_handle: None,
                                                    snippet: Some(quoted_text.clone()),
                                                },
                                                quoted_text,
                                            ));
                                        }
                                    });
                                }
                            >
                                {quote_label.clone()}
                            </button>
                        }
                    })}
                </div>
            </div>
            <div class="mt-3">
                <ForumAuthorBadge author_id />
            </div>
            {move || {
                let accepted = solution_override.with(|current| match current {
                    Some(solution) => solution.as_deref() == Some(badge_id.as_str()),
                    None => reply_is_solution,
                });
                accepted.then(|| view! {
                    <div class="mt-3">
                        <span class="inline-flex items-center gap-1 rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-xs font-medium text-emerald-700 dark:text-emerald-300">
                            <span aria-hidden="true">"✓"</span>
                            {accepted_answer_label.clone()}
                        </span>
                    </div>
                })
            }}
            {parent_link.map(|(href, label)| view! {
                <a href=href class="mt-2 inline-flex text-xs text-muted-foreground hover:underline">{label}</a>
            })}
            <RichTextHtml
                view=content
                content_locale=content_locale
                class="richtext mt-3 text-sm leading-6 text-muted-foreground"
            />
            <SavedQuoteList references=reply.saved_quotes />
        </article>
    }
}

#[component]
fn SavedQuoteList(references: Vec<StorefrontForumSavedQuoteReference>) -> impl IntoView {
    view! {
        {(!references.is_empty()).then(|| view! {
            <div class="mt-3 space-y-2">
                {references.into_iter().map(|reference| view! {
                    <SavedQuoteCard reference />
                }).collect_view()}
            </div>
        })}
    }
}

#[derive(Clone)]
enum SavedQuoteState {
    Closed,
    Loading,
    Unavailable,
    Ready {
        title: Option<String>,
        locale: String,
        view: rustok_api::RichTextView,
    },
}

#[component]
fn SavedQuoteCard(reference: StorefrontForumSavedQuoteReference) -> impl IntoView {
    let scope = expect_context::<ForumAuth>();
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.as_deref();
    let open_label = t(
        locale,
        "forum.thread.openHistoricalQuote",
        "Open historical quote",
    );
    let close_label = t(
        locale,
        "forum.thread.closeHistoricalQuote",
        "Close historical quote",
    );
    let loading_label = t(
        locale,
        "forum.thread.loadingHistoricalQuote",
        "Loading historical quote…",
    );
    let unavailable_label = t(
        locale,
        "forum.thread.historicalQuoteUnavailable",
        "Historical quote unavailable",
    );
    let state = RwSignal::new(SavedQuoteState::Closed);
    let generation = RwSignal::new(uuid::Uuid::new_v4());

    view! {
        <div class="rounded-lg border border-border p-3">
            <button type="button"
                class="text-xs font-medium text-primary hover:underline"
                aria-expanded=move || if matches!(state.get(), SavedQuoteState::Closed) { "false" } else { "true" }
                on:click=move |_| {
                    if !scope.current() {
                        return;
                    }
                    let request = uuid::Uuid::new_v4();
                    generation.set(request);
                    if !matches!(state.get_untracked(), SavedQuoteState::Closed) {
                        state.set(SavedQuoteState::Closed);
                        return;
                    }
                    let Some((kind, revision)) = saved_quote_request(&reference) else {
                        state.set(SavedQuoteState::Unavailable);
                        return;
                    };
                    let reference = reference.clone();
                    state.set(SavedQuoteState::Loading);
                    spawn_local(async move {
                        if !scope.current() || generation.try_get_untracked() != Some(request) {
                            return;
                        }
                        let result = transport::fetch_storefront_quote_content_scoped(
                            scope, kind, reference.target_id.clone(), revision, reference.locale.clone(),
                        ).await;
                        let next = match result {
                            Ok(Some(snapshot)) => match verified_saved_quote_view(&reference, &snapshot) {
                                Some(view) => SavedQuoteState::Ready {
                                    title: snapshot.title, locale: snapshot.locale, view,
                                },
                                None => SavedQuoteState::Unavailable,
                            },
                            Ok(None) | Err(_) => SavedQuoteState::Unavailable,
                        };
                        // Disposed/replaced cards and closed previews cannot consume a late result.
                        if scope.current() && generation.try_get_untracked() == Some(request) {
                            state.try_update(|current| *current = next);
                        }
                    });
                }
            >
                {move || if matches!(state.get(), SavedQuoteState::Closed) {
                    open_label.clone()
                } else {
                    close_label.clone()
                }}
            </button>
            {move || match state.get() {
                SavedQuoteState::Closed => ().into_any(),
                SavedQuoteState::Loading => view! {
                    <p role="status" class="mt-2 text-xs text-muted-foreground">{loading_label.clone()}</p>
                }.into_any(),
                SavedQuoteState::Unavailable => view! {
                    <p role="status" class="mt-2 text-xs text-muted-foreground">{unavailable_label.clone()}</p>
                }.into_any(),
                SavedQuoteState::Ready { title, locale, view } => {
                    let content_locale = locale.clone();
                    view! {
                        <div class="mt-2 space-y-2" lang=locale dir="auto">
                            {title.map(|title| view! { <p class="font-semibold">{title}</p> })}
                            <RichTextHtml view content_locale class="richtext text-sm leading-6 text-foreground" />
                        </div>
                    }.into_any()
                },
            }}
        </div>
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ForumTopicActionTarget {
    id: String,
    title: String,
    can_reply: bool,
    read_state_available: bool,
    share_href: Option<String>,
}

impl ForumTopicActionTarget {
    fn new(topic: &ForumTopicDetail, read_state_available: bool, full_topic: bool) -> Self {
        Self {
            id: topic.id.clone(),
            title: topic.title.clone(),
            can_reply: forum_storefront_topic_accepts_reply(topic.status.as_str(), topic.is_locked),
            read_state_available,
            share_href: full_topic
                .then(|| topic_href(&topic.id, &topic.effective_locale, &topic.slug))
                .flatten(),
        }
    }
}

#[component]
fn ForumTopicActions(
    target: ForumTopicActionTarget,
    mutation_busy: ReadSignal<bool>,
    on_mark_topic_read: Callback<String>,
) -> impl IntoView {
    let scope = expect_context::<ForumAuth>();
    let composer = use_context::<ComposerSignal>();
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let reply_label = t(locale.as_deref(), "forum.thread.reply", "Reply");
    let reply_closed_label = t(
        locale.as_deref(),
        "forum.thread.replyClosed",
        "Replies are closed for this topic.",
    );
    let mark_read_label = t(
        locale.as_deref(),
        "forum.thread.markRead",
        "Mark topic read",
    );
    let marking_read_label = t(
        locale.as_deref(),
        "forum.thread.markingRead",
        "Marking read…",
    );
    let ForumTopicActionTarget {
        id,
        title,
        can_reply,
        read_state_available,
        share_href,
    } = target;
    let read_id = id.clone();
    let reply_id = id.clone();

    view! {
        <div class="flex flex-wrap items-center gap-2">
            {share_href.map(|href| view! { <ForumTopicShare href /> })}
            {(read_state_available && scope.can_write()).then(|| view! {
                <button type="button"
                    class="inline-flex items-center justify-center rounded-xl border border-primary/30 bg-primary/5 px-4 py-2 text-sm font-semibold text-primary transition hover:bg-primary/10 disabled:cursor-not-allowed disabled:opacity-60"
                    disabled=move || mutation_busy.get()
                    on:click=move |_| on_mark_topic_read.run(read_id.clone())>
                    {move || if mutation_busy.get() {
                        marking_read_label.clone()
                    } else {
                        mark_read_label.clone()
                    }}
                </button>
            })}
            {(can_reply && scope.can_write()).then(|| view! {
                <button type="button"
                    class="inline-flex items-center justify-center rounded-xl bg-primary px-4 py-2 text-sm font-semibold text-primary-foreground shadow-xs transition hover:bg-primary/90"
                    on:click=move |_| {
                        if scope.can_write() && let Some(composer) = composer {
                            let _ = composer.try_update(|c| c.open_reply(reply_id.clone(), title.clone(), None));
                        }
                    }>
                    {reply_label}
                </button>
            })}
            {(!can_reply).then(|| view! {
                <span class="text-xs text-muted-foreground">{reply_closed_label}</span>
            })}
            <ReportControl is_topic=true target_id=id />
        </div>
    }
}

#[component]
fn ForumTopicShare(href: String) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let share = t(locale.as_deref(), "forum.thread.share", "Copy topic link");
    let copied = t(
        locale.as_deref(),
        "forum.thread.shareCopied",
        "Topic link copied",
    );
    let failed = t(
        locale.as_deref(),
        "forum.thread.shareFailed",
        "Could not copy the link",
    );
    let permalink = t(
        locale.as_deref(),
        "forum.thread.permalink",
        "Open topic link",
    );
    let (result, set_result) = signal(None::<bool>);
    let copy_href = href.clone();
    view! {
        <div class="flex min-w-0 flex-wrap items-center gap-2">
            <button type="button"
                class="rounded-xl border border-border bg-background px-3 py-2 text-sm font-medium text-foreground hover:bg-muted"
                on:click=move |_| copy_forum_topic_link(&copy_href, set_result)>
                {share}
            </button>
            <span role="status" class="text-xs text-muted-foreground">
                {move || result.get().map(|ok| if ok { copied.clone() } else { failed.clone() })}
            </span>
            {move || (result.get() == Some(false)).then(|| view! {
                <a href=href.clone() class="text-xs text-primary underline">{permalink.clone()}</a>
            })}
        </div>
    }
}

fn copy_forum_topic_link(href: &str, result: WriteSignal<Option<bool>>) {
    #[cfg(target_arch = "wasm32")]
    {
        use leptos::wasm_bindgen::JsCast;
        use wasm_bindgen_futures::JsFuture;

        let clipboard_and_url = web_sys::window().and_then(|window| {
            let origin = window.location().origin().ok()?;
            let clipboard = js_sys::Reflect::get(&window.navigator(), &"clipboard".into())
                .ok()?
                .dyn_into::<web_sys::Clipboard>()
                .ok()?;
            Some((clipboard, format!("{origin}{href}")))
        });
        if let Some((clipboard, url)) = clipboard_and_url {
            // Begin the permission-sensitive copy during the user's click.
            let pending = clipboard.write_text(&url);
            spawn_local(async move {
                let _ = result.try_set(Some(JsFuture::from(pending).await.is_ok()));
            });
            return;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = href;
    let _ = result.try_set(Some(false));
}

#[component]
fn ReportControl(is_topic: bool, target_id: String) -> AnyView {
    let scope = expect_context::<ForumAuth>();
    if !scope.can_write() {
        return ().into_any();
    }
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let report_label = t(locale.as_deref(), "forum.thread.report", "Report");
    let report_title = t(
        locale.as_deref(),
        "forum.thread.reportTitle",
        "Report this content",
    );
    let reason_label = t(locale.as_deref(), "forum.thread.reportReason", "Reason");
    let submit_label = t(
        locale.as_deref(),
        "forum.thread.reportSubmit",
        "Send report",
    );
    let pending_label = t(locale.as_deref(), "forum.thread.reportPending", "Sending…");
    let done_label = t(
        locale.as_deref(),
        "forum.thread.reportDone",
        "Report submitted",
    );
    let failed_label = t(
        locale.as_deref(),
        "forum.thread.reportFailed",
        "Could not submit the report",
    );
    let (open, set_open) = signal(false);
    let (reason, set_reason) = signal("spam".to_string());
    let (busy, set_busy) = signal(false);
    let (status, set_status) = signal(None::<Result<(), String>>);

    view! {
        <div class="relative">
            <button
                type="button"
                class="rounded-lg border border-border px-2 py-0.5 text-xs text-muted-foreground transition hover:bg-muted hover:text-foreground"
                title=report_title
                on:click=move |_| {
                    set_open.update(|value| *value = !*value);
                    set_status.set(None);
                }
            >
                {report_label}
            </button>
            {move || open.get().then(|| {
                let target_id = target_id.clone();
                let locale = locale.clone();
                let failed_label = failed_label.clone();
                let done_label = done_label.clone();
                let pending_label = pending_label.clone();
                let submit_label = submit_label.clone();
                view! {
                    <form
                        class="absolute right-0 z-20 mt-2 w-64 space-y-2 rounded-xl border border-border bg-card p-3 shadow-lg"
                        on:submit=move |event| {
                            event.prevent_default();
                            if !scope.can_write() || busy.get_untracked() {
                                return;
                            }
                            let target_id = target_id.clone();
                            let reason_code = reason.get_untracked();
                            let locale = locale.clone();
                            let failed_label = failed_label.clone();
                            set_busy.set(true);
                            set_status.set(None);
                            spawn_local(async move {
                                if !scope.can_write() || busy.try_get_untracked().is_none() {
                                    return;
                                }
                                let result = if is_topic {
                                    transport::report_storefront_topic(scope, target_id, reason_code, locale).await
                                } else {
                                    transport::report_storefront_reply(scope, target_id, reason_code, locale).await
                                };
                                if !scope.can_write() || busy.try_get_untracked().is_none() {
                                    return;
                                }
                                match result {
                                    Ok(_) => set_status.set(Some(Ok(()))),
                                    Err(_) => set_status.set(Some(Err(failed_label))),
                                }
                                set_busy.set(false);
                            });
                        }
                    >
                        <label class="block space-y-1 text-xs font-medium text-foreground">
                            <span>{reason_label.clone()}</span>
                            <select
                                class="w-full rounded-lg border border-border bg-background px-2 py-1 text-xs"
                                prop:value=move || reason.get()
                                on:change=move |event| set_reason.set(event_target_value(&event))
                            >
                                {FORUM_STOREFRONT_REPORT_REASON_CODES.iter().map(|code| {
                                    let code = (*code).to_string();
                                    let value = code.clone();
                                    view! { <option value=value>{code}</option> }
                                }).collect_view()}
                            </select>
                        </label>
                        {move || status.get().map(|result| match result {
                            Ok(()) => view! {
                                <p class="text-xs text-emerald-700 dark:text-emerald-300">{done_label.clone()}</p>
                            }.into_any(),
                            Err(message) => view! {
                                <p class="text-xs text-destructive">{message}</p>
                            }.into_any(),
                        })}
                        <button
                            type="submit"
                            class="w-full rounded-lg bg-primary px-2 py-1 text-xs font-medium text-primary-foreground disabled:opacity-60"
                            disabled=move || busy.get()
                        >
                            {move || if busy.get() { pending_label.clone() } else { submit_label.clone() }}
                        </button>
                    </form>
                }
            })}
        </div>
    }.into_any()
}

/// Thread count shown by the topic feed. Topics are paged by cursor and never counted, so the
/// count comes from the owner-provided `topic_count` of the selected category (all categories
/// when none is selected).
fn selected_category_topic_count(
    categories: &[crate::model::ForumCategoryListItem],
    selected_category_id: Option<&str>,
) -> u64 {
    let count =
        |item: &crate::model::ForumCategoryListItem| u64::try_from(item.topic_count).unwrap_or(0);
    match selected_category_id {
        Some(id) => categories
            .iter()
            .find(|item| item.id == id)
            .map(count)
            .unwrap_or(0),
        None => categories.iter().map(count).sum(),
    }
}

#[cfg(test)]
mod reactive_feed_tests {
    use super::*;
    use crate::core::ForumTopicFeedMode;
    use crate::model::ForumTopicSelection;

    #[test]
    fn historical_quote_preview_uses_a_non_repeating_request_identity() {
        let source = include_str!("leptos.rs");
        assert!(source.contains("let generation = RwSignal::new(uuid::Uuid::new_v4());"));
        assert!(source.contains("let request = uuid::Uuid::new_v4();"));
        assert!(!source.contains("wrapping_add(1)"));
    }

    #[test]
    fn continuation_admission_covers_every_resource_dimension() {
        Owner::new().with(|| {
            let expected: ForumResourceKey = (
                Some("category-a".into()),
                Some("topic-a".into()),
                Some("en".into()),
                0,
                ForumTopicSelection::default(),
            );
            let state = RwSignal::new(expected.clone());
            let key = Memo::new(move |_| state.get());
            assert!(forum_page_is_current(key, &expected));
            let mut category = expected.clone();
            category.0 = Some("category-b".into());
            let mut thread = expected.clone();
            thread.1 = Some("topic-b".into());
            let mut locale = expected.clone();
            locale.2 = Some("ru".into());
            let mut refresh = expected.clone();
            refresh.3 += 1;
            let mut selection = expected.clone();
            selection.4.unread_only = true;
            for changed in [category, thread, locale, refresh, selection] {
                state.set(changed.clone());
                assert!(!forum_page_is_current(key, &expected));
                assert!(forum_page_is_current(key, &changed));
            }
        });
    }

    #[test]
    fn resource_source_tracks_category_selection_and_refresh_without_remounting() {
        Owner::new().with(|| {
            let (category, set_category) = signal(None);
            let (refresh, set_refresh) = signal(0_u64);
            let selection = RwSignal::new(ForumTopicSelection::default());
            let source = forum_resource_source(
                category,
                Some("route-category".into()),
                Some("route-topic".into()),
                Some("ru".into()),
                refresh,
                selection,
            );
            let key = Memo::new(move |_| source());
            let original = key.get();
            assert!(forum_page_is_current(key, &original));
            assert_eq!(original.0.as_deref(), Some("route-category"));
            assert_eq!(original.1.as_deref(), Some("route-topic"));
            set_category.set(Some("other-category".into()));
            let changed = key.get();
            assert_ne!(original, changed);
            assert!(!forum_page_is_current(key, &original));
            assert!(forum_page_is_current(key, &changed));
            assert_eq!(changed.0.as_deref(), Some("other-category"));
            assert_eq!(
                changed.1, None,
                "a category override cannot retain another category's routed thread"
            );
            selection.update(|value| value.set_mode(ForumTopicFeedMode::Unread));
            assert!(key.get().4.unread_only);
            selection.update(|value| value.search = Some("older-page-match".into()));
            assert_eq!(key.get().4.search.as_deref(), Some("older-page-match"));
            let before_refresh = key.get();
            set_refresh.set(1);
            assert_eq!(key.get().3, 1);
            assert!(!forum_page_is_current(key, &before_refresh));
            set_category.set(None);
            assert_eq!(key.get().0, original.0);
            assert_eq!(key.get().1, original.1);
        });
    }
}

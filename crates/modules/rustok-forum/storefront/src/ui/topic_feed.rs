use leptos::prelude::*;
use rustok_api::normalize_locale_tag;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Icon, IconName};

use super::composer::ComposerSignal;
use super::member_card::ForumAuthorBadge;
use crate::core::ForumTopicFeedMode;
use crate::core::{
    FORUM_THREAD_REPLIES_ANCHOR, forum_storefront_feed_href, forum_storefront_linked_reply_href,
    forum_storefront_topic_card_view_model, forum_storefront_topic_feed_href,
};
use crate::i18n::{count_message, slug_message, t};
use crate::model::{ForumTopicPage, ForumTopicSelection};
use crate::transport::ForumAuth;

fn forum_storefront_content_lang(locale: &str) -> String {
    normalize_locale_tag(locale).unwrap_or_else(|| "en".to_string())
}

#[component]
pub fn ForumTopicFeed(
    topics: RwSignal<ForumTopicPage>,
    total: u64,
    selected_category_id: Option<String>,
    selected_topic_id: Option<String>,
    paging_busy: ReadSignal<bool>,
    paging_error: ReadSignal<Option<String>>,
    on_load_more: Callback<()>,
    selection: RwSignal<ForumTopicSelection>,
    applied_selection: ForumTopicSelection,
    feed_href: String,
    clear_tag_href: Option<String>,
    reset_filters_href: Memo<Option<String>>,
    #[prop(default = false)] hide_new_topic: bool,
) -> impl IntoView {
    let scope = use_context::<ForumAuth>();
    let composer = use_context::<ComposerSignal>();
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale.clone();
    let route_segment = route_context
        .route_segment
        .as_ref()
        .cloned()
        .unwrap_or_else(|| "forum".to_string());
    let module_route_base = route_context.module_route_base(route_segment.as_str());

    let active_tag = applied_selection.tag_id;
    let feed_tag = active_tag.map(|id| id.to_string());
    let mode = applied_selection.mode();
    let can_reset_local_filters = matches!(
        mode,
        ForumTopicFeedMode::Solved | ForumTopicFeedMode::Unread
    ) || applied_selection
        .search
        .as_deref()
        .is_some_and(|query| !query.trim().is_empty());
    let feed_tab = mode.query_value();
    let feed_search = applied_selection.search;
    let feed_label = t(locale.as_deref(), "forum.feed.label", "Topic feed");
    let feed_title = t(locale.as_deref(), "forum.feed.title", "Discussions");
    let empty_title = t(
        locale.as_deref(),
        "forum.feed.noMatches",
        "No matching discussions found",
    );
    let empty_body = t(
        locale.as_deref(),
        "forum.feed.noMatchesBody",
        "No topics match the selected feed or search.",
    );
    let clear_label = t(locale.as_deref(), "forum.feed.clear", "Clear filters");
    let clear_tag_label = t(locale.as_deref(), "forum.feed.clearTag", "Clear tag");
    let new_topic_label = t(locale.as_deref(), "forum.feed.newTopic", "New topic");
    let pinned_label = t(locale.as_deref(), "forum.topic.pinned", "Pinned");
    let locked_label = t(locale.as_deref(), "forum.topic.locked", "Locked");
    let solved_label = t(locale.as_deref(), "forum.topic.solved", "Solved");
    let solution_label = t(
        locale.as_deref(),
        "forum.topic.jumpToSolution",
        "Go to accepted answer",
    );
    let updated_unread_label = t(locale.as_deref(), "forum.topic.updatedUnread", "Updated");
    let replies_label = t(locale.as_deref(), "forum.topic.replies", "Replies");
    let load_more_label = t(locale.as_deref(), "forum.feed.loadMore", "Load more topics");
    let loading_label = t(locale.as_deref(), "forum.feed.loading", "Loading\u{2026}");
    let page_error_label = t(
        locale.as_deref(),
        "forum.feed.pageFailed",
        "Could not load the next topic page",
    );
    let paging_locale = locale.clone();
    // Card labels resolve per topic because each card interpolates its own count and slug.
    let feed_locale = locale.clone();

    view! {
        <section class="min-w-0 space-y-4 rounded-[1.75rem] border border-border bg-card p-4 shadow-sm 2xl:p-6">
            // Header
            <div class="flex flex-wrap items-center justify-between gap-3">
                <div>
                    <p class="text-xs font-semibold uppercase tracking-[0.22em] text-muted-foreground">
                        {feed_label}
                    </p>
                    <h3 class="mt-2 text-2xl font-semibold text-card-foreground">{feed_title}</h3>
                </div>
                <div class="flex min-w-0 flex-wrap items-center gap-2">
                    <span class="rounded-full border border-border px-3 py-1 text-xs font-medium text-muted-foreground">
                        {count_message(
                            locale.as_deref(),
                            "forum.feed.threads",
                            "{count} threads",
                            total,
                        )}
                    </span>
                    {(!hide_new_topic).then(|| view! {
                    <button
                        type="button"
                        class="inline-flex items-center gap-1.5 rounded-full bg-primary px-3.5 py-1 text-xs font-semibold text-primary-foreground shadow-xs transition hover:bg-primary/90"
                        disabled=move || !scope.is_some_and(ForumAuth::can_write)
                        on:click={
                            let selected_category_id = selected_category_id.clone();
                            move |_| {
                                if scope.is_some_and(ForumAuth::can_write) && let Some(composer) = composer {
                                    let _ = composer.try_update(|c| c.open_topic(selected_category_id.clone()));
                                }
                            }
                        }
                    >
                        {new_topic_label}
                    </button>
                    })}
                </div>
            </div>

            // Filtered Topics List
            {
                let selected_category_id = selected_category_id.clone();
                let selected_topic_id = selected_topic_id.clone();
                let module_route_base = module_route_base.clone();
                let updated_unread_label = updated_unread_label.clone();
                let pinned_label = pinned_label.clone();
                let locked_label = locked_label.clone();
                let replies_label = replies_label.clone();

                move || {
                    let list = topics.get().items;
                    if list.is_empty() {
                        return view! {
                            <div class="rounded-[1.5rem] border border-dashed border-border p-8 text-center">
                                <h4 class="text-base font-semibold text-card-foreground">
                                    {empty_title.clone()}
                                </h4>
                                <p class="mt-2 text-sm text-muted-foreground">
                                    {empty_body.clone()}
                                </p>
                                <div class="mt-4 flex flex-wrap justify-center gap-3">
                                    {clear_tag_href.clone().map(|href| view! {
                                        <a
                                            href=href
                                            class="inline-flex items-center rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground shadow-xs transition hover:bg-muted"
                                        >{clear_tag_label.clone()}</a>
                                    })}
                                    {can_reset_local_filters.then(|| view! {
                                        <ForumFilterReset
                                            href=reset_filters_href
                                            label=clear_label.clone()
                                            class="inline-flex items-center rounded-xl border border-border bg-background px-4 py-2 text-xs font-semibold text-foreground shadow-xs transition hover:bg-muted"
                                            on_reset=Callback::new(move |_| reset_local_filters(selection))
                                        />
                                    })}
                                </div>
                            </div>
                        }.into_any();
                    }

                    view! {
                        <div class="space-y-3">
                            {list.into_iter().map(|item| {
                                let author_id = item.author_id.clone();
                                let tag_lang = forum_storefront_content_lang(feed_locale.as_deref().unwrap_or_default());
                                let slug_label = slug_message(
                                    feed_locale.as_deref(),
                                    "forum.topic.slug",
                                    "thread slug: {slug}",
                                    item.slug.as_str(),
                                );
                                let card = forum_storefront_topic_card_view_model(
                                    module_route_base.as_str(),
                                    &item,
                                    selected_category_id.as_deref(),
                                    selected_topic_id.as_deref(),
                                    slug_label.as_str(),
                                );
                                let href = forum_storefront_topic_feed_href(
                                    &card.href,
                                    selected_category_id.as_deref(),
                                    feed_tag.as_deref(),
                                    feed_search.as_deref(),
                                    feed_tab,
                                );
                                let solution_href = item.solution_reply_id.as_deref()
                                    .and_then(|id| forum_storefront_linked_reply_href(&href, id));
                                let replies_href = (card.reply_count > 0)
                                    .then(|| format!("{href}#{FORUM_THREAD_REPLIES_ANCHOR}"));
                                let content_lang = forum_storefront_content_lang(card.effective_locale.as_str());
                                let cover_url = item.cover_url.clone();
                                let cover_failed = RwSignal::new(false);
                                let unread_label = if card.unread_count > 0 {
                                    count_message(
                                        feed_locale.as_deref(),
                                        "forum.topic.unreadCount",
                                        "{count} unread",
                                        card.unread_count,
                                    )
                                } else {
                                    updated_unread_label.clone()
                                };
                                view! {
                                    <article class=format!(
                                        "relative isolate min-w-0 rounded-[1.5rem] border p-4 transition {}",
                                        card.container_class
                                    )>
                                        <div class="flex flex-wrap items-start justify-between gap-4">
                                            <div class="min-w-0 grow basis-48 space-y-3 [overflow-wrap:anywhere]">
                                                <div class="flex flex-wrap items-center gap-2">
                                                    <span class=card.status_badge_class>
                                                        {crate::i18n::status_label(
                                                            locale.as_deref(),
                                                            &card.status,
                                                        )}
                                                    </span>
                                                    <span dir="ltr" class="rounded-full border border-border px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
                                                        {card.effective_locale.clone()}
                                                    </span>

                                                    // Solved Badge
                                                    {card.is_solved.then(|| {
                                                        let class = "inline-flex items-center gap-1 rounded-full bg-emerald-500/15 px-2.5 py-0.5 text-[11px] font-medium text-emerald-700 dark:text-emerald-300";
                                                        let badge = view! {
                                                            <Icon name=IconName::Check size=12 />
                                                            <span>{solved_label.clone()}</span>
                                                        };
                                                        match solution_href {
                                                            Some(href) => view! {
                                                                <a href=href aria-label=solution_label.clone() title=solution_label.clone()
                                                                    class=format!("{class} relative z-10 hover:underline focus-visible:outline-2 focus-visible:outline-primary")
                                                                >{badge}</a>
                                                            }.into_any(),
                                                            None => view! { <span class=class>{badge}</span> }.into_any(),
                                                        }
                                                    })}

                                                    // Unread Badge
                                                    {card.is_unread.then(|| view! {
                                                        <span class=card.unread_badge_class>
                                                            <span aria-hidden="true" class="h-1.5 w-1.5 shrink-0 rounded-full bg-current"></span>
                                                            {unread_label}
                                                        </span>
                                                    })}

                                                    // Pinned Badge
                                                    {card.is_pinned.then(|| view! {
                                                        <span class="inline-flex items-center gap-1 rounded-full bg-amber-500/15 px-2.5 py-1 text-[11px] font-medium text-amber-700 dark:text-amber-300">
                                                            <Icon name=IconName::Pin size=12 />
                                                            {pinned_label.clone()}
                                                        </span>
                                                    })}

                                                    // Locked Badge
                                                    {card.is_locked.then(|| view! {
                                                        <span class="inline-flex items-center gap-1 rounded-full bg-destructive/10 px-2.5 py-1 text-[11px] font-medium text-destructive">
                                                            <Icon name=IconName::Lock size=12 />
                                                            {locked_label.clone()}
                                                        </span>
                                                    })}

                                                    // Vote Score Badge
                                                    {(card.vote_score > 0).then(|| view! {
                                                        <span class="inline-flex items-center gap-1 rounded-full border border-border px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
                                                            <span>"▲"</span>
                                                            <span>{card.vote_score}</span>
                                                        </span>
                                                    })}
                                                </div>
                                                <div>
                                                    <h4
                                                        data-forum-target-localized=""
                                                        lang=content_lang
                                                        dir="auto"
                                                        class="text-lg font-semibold text-foreground"
                                                    >
                                                        // Stretch the topic link to the card, underneath the separate tag links.
                                                        <a href=href class="hover:underline focus-visible:underline focus-visible:outline-2 focus-visible:outline-primary after:absolute after:inset-0">
                                                            {card.title}
                                                        </a>
                                                    </h4>
                                                    <p
                                                        data-forum-route-identifier=""
                                                        dir="ltr"
                                                        class="mt-1 text-sm text-muted-foreground"
                                                    >{card.slug_label}</p>
                                                </div>
                                                {(!item.tag_terms.is_empty()).then(|| view! {
                                                    <ul lang=tag_lang class="flex flex-wrap gap-1.5">
                                                        {item.tag_terms.into_iter().map(|tag| {
                                                            let href = forum_storefront_feed_href(
                                                                &feed_href, Some(tag.id), feed_search.as_deref(), feed_tab,
                                                            );
                                                            view! {
                                                                <li class="min-w-0">
                                                                    <a
                                                                        href=href
                                                                        aria-current=(active_tag == Some(tag.id)).then_some("true")
                                                                        dir="auto"
                                                                        title=tag.name.clone()
                                                                        class="relative z-10 block max-w-40 truncate rounded-full border border-border px-2.5 py-0.5 text-xs text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-primary aria-[current=true]:border-primary aria-[current=true]:text-primary"
                                                                    >{format!("#{}", tag.name)}</a>
                                                                </li>
                                                            }
                                                        }).collect_view()}
                                                    </ul>
                                                })}
                                            </div>
                                            {move || cover_url.clone().filter(|_| !cover_failed.get()).map(|url| view! {
                                                <div class="ms-auto flex max-w-full shrink-0 flex-wrap items-start justify-end">
                                                    <img src=url alt="" loading="lazy" decoding="async"
                                                        class="h-14 w-20 shrink-0 rounded-lg object-cover 2xl:h-16 2xl:w-24"
                                                        on:error=move |_| cover_failed.set(true) />
                                                </div>
                                            })}
                                        </div>
                                        <div class="mt-3 flex min-w-0 flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-3">
                                            <ForumAuthorBadge author_id compact=true />
                                            <div class="ms-auto min-w-0">
                                            {let count = view! {
                                                <span class="font-semibold text-foreground">{card.reply_count}</span>
                                                <span class="text-muted-foreground">{replies_label.clone()}</span>
                                            };
                                            match replies_href {
                                                Some(href) => view! {
                                                    <a href=href class="relative z-10 inline-flex max-w-full flex-wrap items-center gap-1.5 rounded-full border border-border px-2.5 py-1 text-xs hover:underline focus-visible:outline-2 focus-visible:outline-primary">
                                                        {count}
                                                    </a>
                                                }.into_any(),
                                                None => view! {
                                                    <span class="inline-flex max-w-full flex-wrap items-center gap-1.5 rounded-full border border-border px-2.5 py-1 text-xs">{count}</span>
                                                }.into_any(),
                                            }}
                                            </div>
                                        </div>
                                    </article>
                                }
                                .into_any()
                            }).collect_view()}
                        </div>
                    }.into_any()
                }
            }

            // Cursor paging: the owner's `nextCursor` is the only source of "more topics exist", so
            // the control disappears on the last page and a failed page is named instead of leaving
            // the list silently short. The header count stays the owner-authored category total.
            {move || {
                let page = topics.get();
                let has_more = page.has_more();
                let loaded = u64::try_from(page.items.len()).unwrap_or(u64::MAX);
                let error = paging_error.get();
                if !has_more && error.is_none() {
                    return view! { <span class="hidden"></span> }.into_any();
                }
                let paging_locale = paging_locale.clone();
                let loaded = count_message(
                    paging_locale.as_deref(),
                    "forum.feed.loaded",
                    "{count} loaded",
                    loaded,
                );
                let load_more_label = load_more_label.clone();
                let loading_label = loading_label.clone();
                let page_error_label = page_error_label.clone();
                view! {
                    <div class="mt-4 space-y-2">
                        {error.map(|message| view! {
                            <p class="rounded-xl border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">
                                {format!("{}: {message}", page_error_label)}
                            </p>
                        })}
                        <div class="flex flex-wrap items-center justify-between gap-3">
                            <span class="text-xs text-muted-foreground">
                                {loaded}
                            </span>
                            {has_more.then(|| view! {
                                <button
                                    type="button"
                                    class="inline-flex items-center gap-1.5 rounded-xl border border-primary/30 bg-primary/5 px-4 py-2 text-sm font-semibold text-primary transition hover:bg-primary/10 disabled:cursor-not-allowed disabled:opacity-60"
                                    disabled=move || paging_busy.get()
                                    on:click=move |_| on_load_more.run(())
                                >
                                    {move || if paging_busy.get() {
                                        loading_label.clone()
                                    } else {
                                        load_more_label.clone()
                                    }}
                                </button>
                            })}
                        </div>
                    </div>
                }
                .into_any()
            }}
        </section>
    }.into_any()
}

fn reset_local_filters(selection: RwSignal<ForumTopicSelection>) {
    selection.update(|value| {
        value.search = None;
        value.set_mode(ForumTopicFeedMode::Latest);
    });
}

#[component]
fn ForumFilterReset(
    href: Memo<Option<String>>,
    label: String,
    class: &'static str,
    on_reset: Callback<()>,
) -> impl IntoView {
    move || match href.get() {
        Some(href) => view! { <a href=href class=class>{label.clone()}</a> }.into_any(),
        None => view! {
            <button type="button" class=class on:click=move |_| on_reset.run(())>
                {label.clone()}
            </button>
        }
        .into_any(),
    }
}

/// Kept outside the reloading result subtree so typing never remounts the input.
#[component]
pub fn ForumFeedControls(
    selection: RwSignal<ForumTopicSelection>,
    read_state_available: ReadSignal<bool>,
    reset_filters_href: Memo<Option<String>>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let feed_label = t(locale.as_deref(), "forum.feed.label", "Topic feed");
    let search_label = t(locale.as_deref(), "forum.feed.search", "Search discussions");
    let clear_label = t(locale.as_deref(), "forum.feed.clear", "Clear filters");
    // Mode/ranking changes must not erase text that has not been submitted.
    // Memo equality makes only an actual applied-search change reset the draft.
    let applied_search = Memo::new(move |_| selection.get().search.unwrap_or_default());
    let (search_draft, set_search_draft) = signal(applied_search.get_untracked());
    Effect::new(move |_| {
        set_search_draft.set(applied_search.get());
    });
    let modes = [
        (ForumTopicFeedMode::Latest, "forum.feed.latest", "Latest"),
        (ForumTopicFeedMode::Top, "forum.feed.top", "Top"),
        (ForumTopicFeedMode::Unread, "forum.feed.unread", "Unread"),
        (ForumTopicFeedMode::Solved, "forum.feed.solved", "Solved"),
    ];
    view! {
        <div class="flex min-w-0 flex-wrap items-center gap-3 rounded-2xl border border-border bg-card p-3">
            <div role="group" aria-label=feed_label class="grid min-w-0 flex-1 basis-80 grid-cols-[repeat(auto-fit,minmax(min(100%,7rem),1fr))] gap-1 rounded-xl bg-muted/30 p-1">
            {modes.into_iter().map(|(mode, key, fallback)| {
                let label = t(locale.as_deref(), key, fallback);
                view! {
                    <button
                        type="button"
                        class=move || if selection.get().mode() == mode {
                            "min-w-0 rounded-xl bg-primary px-2 py-2 text-sm text-primary-foreground [overflow-wrap:anywhere]"
                        } else {
                            "min-w-0 rounded-xl px-2 py-2 text-sm text-muted-foreground [overflow-wrap:anywhere] disabled:opacity-50"
                        }
                        aria-pressed=move || (selection.get().mode() == mode).to_string()
                        disabled=move || mode == ForumTopicFeedMode::Unread && !read_state_available.get()
                        on:click=move |_| selection.update(|value| value.set_mode(mode))
                    >{label}</button>
                }
            }).collect_view()}
            </div>
            <div class="flex min-w-0 flex-1 basis-72 flex-wrap items-center gap-2">
            <form
                class="flex min-w-0 grow basis-48 items-center gap-2"
                on:submit=move |ev| {
                    ev.prevent_default();
                    selection.update(|value| value.search = Some(search_draft.get_untracked()));
                }
            >
            <input
                type="search"
                aria-label=search_label.clone()
                placeholder=search_label.clone()
                prop:value=move || search_draft.get()
                on:input=move |ev| set_search_draft.set(event_target_value(&ev))
                class="w-full min-w-0 flex-1 rounded-xl border border-border bg-background px-3 py-2 text-sm"
            />
            <button type="submit" class="min-w-0 max-w-[50%] rounded-xl border border-border px-3 py-2 text-sm [overflow-wrap:anywhere]">{search_label}</button>
            </form>
            <ForumFilterReset
                href=reset_filters_href
                label=clear_label
                class="max-w-full rounded-xl border border-border px-3 py-2 text-sm [overflow-wrap:anywhere]"
                on_reset=Callback::new(move |_| {
                    set_search_draft.set(String::new());
                    reset_local_filters(selection);
                })
            />
            </div>
        </div>
    }
}

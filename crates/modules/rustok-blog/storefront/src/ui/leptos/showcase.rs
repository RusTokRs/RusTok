use super::layout_navigation::LayoutNavigation;
use super::published_posts_list::PublishedPostsList;
use super::selected_post_card::SelectedPostCard;
use super::*;
use leptos::prelude::*;
use rustok_ui_leptos::{Button, ButtonVariant, Input, Size};

#[component]
pub(super) fn BlogShowcase(
    data: StorefrontBlogData,
    comments_page: u64,
    search_total: Option<u64>,
    search_page: usize,
    recent_posts: Option<Result<Vec<BlogPostListItem>, String>>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let posts_query_writer = use_route_query_writer();
    let canonical_slug_writer = posts_query_writer.clone();
    let selected_slug_query = use_route_query_value(core::SELECTED_POST_QUERY_KEY);
    let first_page_writer = posts_query_writer.clone();
    let next_page_writer = posts_query_writer.clone();
    let search_previous_writer = posts_query_writer.clone();
    let search_next_writer = posts_query_writer;
    let posts_next_cursor = data.posts.next_cursor.clone();
    let posts_cursor_query = use_route_query_value(core::POSTS_CURSOR_QUERY_KEY);
    let first_page_label = t(
        locale.as_deref(),
        "blog.posts.firstPage",
        "Back to the first page",
    );
    let is_post_requested = selected_slug_query
        .get()
        .is_some_and(|slug| !slug.trim().is_empty());
    let is_post_selected = is_post_requested && data.selected_post.is_some();
    let layout_query = use_route_query_value(core::LAYOUT_QUERY_KEY).get();
    let layout = core::BlogLayout::from_query(layout_query.as_deref(), is_post_requested);
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let index_href = route_context.module_route_base(
        route_context
            .route_segment
            .as_deref()
            .unwrap_or(core::DEFAULT_ROUTE_SEGMENT),
    );
    let compact = layout == core::BlogLayout::Compact;
    let listing_sidebar = layout.listing_sidebar();
    let detail_sidebar = is_post_selected && layout == core::BlogLayout::Sidebar;
    let has_sidebar = listing_sidebar || detail_sidebar;
    let sidebar_class =
        if (listing_sidebar && layout != core::BlogLayout::SidebarLeft) || detail_sidebar {
            "space-y-4 lg:col-span-1 lg:order-last"
        } else if has_sidebar {
            "space-y-4 lg:col-span-1"
        } else {
            "space-y-4"
        };
    let (selected_post_slug, mut categories_map, other_posts) =
        core::showcase_posts(&data, search_total.is_some());
    if let Some(Ok(recent)) = recent_posts.as_ref() {
        for post in recent {
            if let (Some(id), Some(name)) = (&post.category_id, &post.category_name) {
                categories_map
                    .entry(id.clone())
                    .or_insert_with(|| name.clone());
            }
        }
    }
    let canonical_slug = selected_post_slug.clone();
    Effect::new(move |_| {
        let requested_slug = selected_slug_query.get();
        if let Some(intent) = core::canonical_selected_post_slug_intent(
            requested_slug.as_deref(),
            canonical_slug.as_deref(),
        ) {
            canonical_slug_writer.apply_query_intent(intent);
        }
    });

    let related_title = t(locale.as_deref(), "blog.related.title", "Related articles");
    let next_page_label = t(locale.as_deref(), "blog.posts.nextPage", "Next page");
    let previous_page_label = t(locale.as_deref(), "blog.posts.previousPage", "Previous");

    let search_query = use_route_query_value("q");
    let tag_query = use_route_query_value("tag");
    let category_query = use_route_query_value("category");
    let active_search = search_query.get().filter(|value| !value.trim().is_empty());
    let active_tag = tag_query.get().filter(|value| !value.trim().is_empty());
    let active_category = category_query
        .get()
        .filter(|value| !value.trim().is_empty());

    let selected_slug = selected_post_slug.as_deref();
    let listing_layout = if detail_sidebar {
        core::BlogLayout::SidebarRight
    } else {
        layout
    };
    let remove_category_href = core::BlogLayoutQuery {
        slug: selected_slug,
        tag: active_tag.as_deref(),
        search: active_search.as_deref(),
        ..Default::default()
    }
    .href(layout);
    let remove_tag_href = core::BlogLayoutQuery {
        slug: selected_slug,
        category: active_category.as_deref(),
        search: active_search.as_deref(),
        ..Default::default()
    }
    .href(layout);
    let remove_search_href = core::BlogLayoutQuery {
        slug: selected_slug,
        tag: active_tag.as_deref(),
        category: active_category.as_deref(),
        ..Default::default()
    }
    .href(layout);
    let clear_filters_href = core::BlogLayoutQuery {
        slug: selected_slug,
        ..Default::default()
    }
    .href(layout);
    let remove_category_label = t(
        locale.as_deref(),
        "blog.filter.removeCategory",
        "Remove category filter",
    );
    let remove_tag_label = t(
        locale.as_deref(),
        "blog.filter.removeTag",
        "Remove tag filter",
    );
    let clear_search_label = t(locale.as_deref(), "blog.filter.clearSearch", "Clear search");
    let category_href = |id: Option<&str>| {
        let href = core::BlogLayoutQuery {
            slug: if detail_sidebar { None } else { selected_slug },
            tag: active_tag.as_deref(),
            category: id,
            search: active_search.as_deref(),
            ..Default::default()
        }
        .href(listing_layout);
        if detail_sidebar {
            format!("{index_href}{href}")
        } else {
            href
        }
    };
    let all_categories_href = category_href(None);
    let tag_for_form = active_tag.clone();
    let category_for_form = active_category.clone();

    // Query results already passed full-text ranking, tenant/channel and
    // exact category/tag filters *before* Search applied the page offset.
    // Never locally filter the returned page again.

    let has_active_filter =
        active_tag.is_some() || active_category.is_some() || active_search.is_some();
    let category_pills = if !categories_map.is_empty() {
        let is_all_active = active_category.is_none();
        view! {
            <div class="flex flex-wrap items-center gap-2 pt-1">
                <a
                    href=all_categories_href
                    class=if is_all_active {
                        "rounded-full bg-primary px-3 py-1.5 text-xs font-semibold text-primary-foreground shadow-sm"
                    } else {
                        "rounded-full bg-muted/60 px-3 py-1.5 text-xs font-medium text-muted-foreground hover:bg-muted hover:text-foreground transition-colors"
                    }
                >
                    {t(locale.as_deref(), "blog.category.all", "All")}
                </a>
                {categories_map
                    .into_iter()
                    .map(|(cat_id, cat_name)| {
                        let is_active = active_category.as_deref() == Some(&cat_id)
                            || active_category.as_deref() == Some(&cat_name);
                        let cat_link = category_href(Some(cat_id.as_str()));
                        view! {
                            <a
                                href=cat_link
                                class=if is_active {
                                    "rounded-full bg-primary px-3 py-1.5 text-xs font-semibold text-primary-foreground shadow-sm"
                                } else {
                                    "rounded-full bg-muted/60 px-3 py-1.5 text-xs font-medium text-muted-foreground hover:bg-muted hover:text-foreground transition-colors"
                                }
                            >
                                {cat_name}
                            </a>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any()
    } else {
        ().into_any()
    };

    let filter_bar = if has_active_filter && !detail_sidebar {
        view! {
            <div class="flex flex-wrap items-center gap-2 rounded-2xl border border-border bg-muted/40 p-3 text-xs">
                <span class="font-medium text-muted-foreground">
                    {t(locale.as_deref(), "blog.filter.active", "Active filters:")}
                </span>
                {active_category.as_ref().map(|_| view! {
                    <span class="inline-flex items-center gap-1 rounded-full bg-secondary px-2.5 py-1 text-xs font-medium text-secondary-foreground">
                        {t(locale.as_deref(), "blog.filter.category", "Category")}
                        <a href=remove_category_href.clone() aria-label=remove_category_label.clone() title=remove_category_label.clone() class="ml-1 font-bold text-muted-foreground hover:text-foreground">{"×"}</a>
                    </span>
                })}
                {active_tag.map(|tag| view! {
                    <span class="inline-flex items-center gap-1 rounded-full bg-primary/10 px-2.5 py-1 text-xs font-medium text-primary">
                        {format!("#{tag}")}
                        <a href=remove_tag_href aria-label=remove_tag_label.clone() title=remove_tag_label.clone() class="ml-1 font-bold text-muted-foreground hover:text-foreground">{"×"}</a>
                    </span>
                })}
                {active_search.as_ref().map(|q| view! {
                    <span class="inline-flex items-center gap-1 rounded-full bg-primary/10 px-2.5 py-1 text-xs font-medium text-primary">
                        {crate::i18n::filter_search_label(locale.as_deref(), q)}
                        <a href=remove_search_href aria-label=clear_search_label.clone() title=clear_search_label.clone() class="ml-1 font-bold text-muted-foreground hover:text-foreground">{"×"}</a>
                    </span>
                })}
                <a href=clear_filters_href class="ml-auto text-xs text-muted-foreground hover:text-foreground underline">
                    {t(locale.as_deref(), "blog.filter.clear", "Clear all")}
                </a>
            </div>
        }
        .into_any()
    } else {
        ().into_any()
    };

    let search_input = RwSignal::new(active_search.clone().unwrap_or_default());
    let recent_posts_view = recent_posts.map(|result| {
        let content = match result {
            Ok(posts) if posts.is_empty() => view! {
                <p class="text-sm text-muted-foreground">
                    {t(locale.as_deref(), "blog.list.empty", "No published blog posts are available.")}
                </p>
            }.into_any(),
            Ok(posts) => view! {
                <ul class="space-y-2 text-sm">
                    {posts.into_iter().map(|post| {
                        match post.slug {
                            Some(slug) => view! {
                                <li><a href=core::module_href(&index_href, &slug) class="hover:underline">{post.title}</a></li>
                            }.into_any(),
                            None => view! { <li>{post.title}</li> }.into_any(),
                        }
                    }).collect_view()}
                </ul>
            }.into_any(),
            Err(_) => view! {
                <p class="text-sm text-muted-foreground">
                    {t(locale.as_deref(), "blog.layout.recentUnavailable", "Recent articles are temporarily unavailable.")}
                </p>
            }.into_any(),
        };
        view! {
            <section class="space-y-2 border-t border-border pt-4">
                <h3 class="text-sm font-semibold">{t(locale.as_deref(), "blog.layout.recent", "Recent articles")}</h3>
                {content}
            </section>
        }
    });
    let filter_controls = view! {
        <div class=sidebar_class>
            <div class="flex flex-col items-start gap-3">
                <form method="GET" action=index_href class="relative max-w-md w-full">
                    {listing_layout.query_value().map(|value| view! { <input type="hidden" name="layout" value=value /> })}
                    {tag_for_form.map(|tag| view! { <input type="hidden" name="tag" value=tag /> })}
                    {category_for_form.map(|category| view! { <input type="hidden" name="category" value=category /> })}
                    <label>
                        <span class="sr-only">{t(locale.as_deref(), "blog.search.placeholder", "Search articles and tags...")}</span>
                        <Input r#type="search" name="q" value=search_input.read_only() set_value=search_input.write_only()
                            placeholder=t(locale.as_deref(), "blog.search.placeholder", "Search articles and tags...") />
                    </label>
                </form>
                <a
                    href=core::feed_href(locale.as_deref())
                    target="_blank"
                    rel="noopener noreferrer"
                    class="inline-flex items-center gap-1.5 self-start sm:self-auto rounded-full border border-border bg-background px-3.5 py-2 text-xs font-medium text-muted-foreground hover:text-foreground hover:border-primary/50 transition-colors shadow-sm"
                >

                    <span>"RSS"</span>
                </a>
            </div>
            {category_pills}
            {filter_bar}
            {recent_posts_view}
        </div>
    };

    view! {
        <div class="space-y-6" id="top">
            <LayoutNavigation current=layout is_article=is_post_requested />
            <div class=if has_sidebar { "grid items-start gap-8 lg:grid-cols-4" } else { "space-y-6" }>
                {filter_controls}
                <div class=if has_sidebar { "min-w-0 space-y-6 lg:col-span-3" } else { "min-w-0 space-y-6" }>
                    {is_post_requested.then(|| view! {
                        <SelectedPostCard post=data.selected_post comments_page layout />
                    })}
                    {if is_post_selected {
                        view! {
                            <a
                                href="#top"
                                class="fixed bottom-6 right-6 z-40 flex h-10 w-10 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-lg hover:bg-primary/90 hover:scale-105 active:scale-95 transition-all duration-200"
                                aria-label=t(locale.as_deref(), "blog.scrollTop", "Scroll to top")
                                title=t(locale.as_deref(), "blog.scrollTop", "Scroll to top")
                            >

                            </a>
                        }.into_any()
                    } else {
                        ().into_any()
                    }}

                    {if is_post_selected {
                        if !other_posts.is_empty() {
                            view! {
                                <div class="mt-8 border-t border-border pt-6">
                                    <PublishedPostsList
                                        items=other_posts
                                        list_title=related_title
                                    />
                                </div>
                            }
                            .into_any()
                        } else {
                            ().into_any()
                        }
                    } else {
                        view! {
                            <PublishedPostsList items=other_posts compact=compact />
                        }
                        .into_any()
                    }}
                    {move || (!is_post_requested && search_total.is_none()).then_some(())
                        .and_then(|_| posts_cursor_query.get().filter(|value| !value.trim().is_empty())).map(|_| {
                        let writer = first_page_writer.clone();
                        let first_page_label = first_page_label.clone();
                        view! {
                            <div class="mt-6 flex justify-center">
                                <Button
                                    size=Size::Sm variant=ButtonVariant::Outline
                                    class="rounded-full border border-border bg-background px-4 py-2 text-sm font-medium text-foreground hover:border-primary/50"
                                    on:click=move |_| {
                                        writer.apply_query_intent(UiRouteQueryIntent::clear(
                                            core::POSTS_CURSOR_QUERY_KEY,
                                        ));
                                    }
                                >
                                    {first_page_label.clone()}
                                </Button>
                            </div>
                        }
                    })}
                    {posts_next_cursor.filter(|_| !is_post_requested && search_total.is_none()).map(|cursor| {
                        let writer = next_page_writer.clone();
                        let next_page_label = next_page_label.clone();
                        view! {
                            <div class="mt-6 flex justify-center">
                                <Button
                                    size=Size::Sm variant=ButtonVariant::Outline
                                    class="rounded-full border border-border bg-background px-4 py-2 text-sm font-medium text-foreground hover:border-primary/50"
                                    on:click=move |_| {
                                        writer.apply_query_intent(UiRouteQueryIntent::replace(
                                            core::POSTS_CURSOR_QUERY_KEY,
                                            cursor.clone(),
                                        ));
                                    }
                                >
                                    {next_page_label}
                                </Button>
                            </div>
                        }
                    })}
                    {search_total.filter(|_| !is_post_requested).map(|total| {
                        let page_view = core::search_page_view(search_page, total);
                        let previous_writer = search_previous_writer.clone();
                        let next_writer = search_next_writer.clone();
                        view! {
                            <nav aria-label=t(locale.as_deref(), "blog.search.pages", "Search pages") class="mt-6 flex items-center justify-center gap-4">
                                {page_view.previous.map(|intent| {
                                    let writer = previous_writer.clone();
                                    view! {
                                        <Button size=Size::Sm variant=ButtonVariant::Outline class="rounded-full border px-4 py-2 text-sm"
                                            on:click=move |_| {
                                                writer.apply_query_intent(intent.clone());
                                            }>
                                            {previous_page_label}
                                        </Button>
                                    }
                                })}
                                <span class="text-sm text-muted-foreground">
                                    {crate::i18n::search_results_message(locale.as_deref(), search_page, total)}
                                </span>
                                {page_view.next.map(|intent| {
                                    let writer = next_writer.clone();
                                    view! {
                                        <Button size=Size::Sm variant=ButtonVariant::Outline class="rounded-full border px-4 py-2 text-sm"
                                            on:click=move |_| {
                                                writer.apply_query_intent(intent.clone());
                                            }>
                                            {next_page_label}
                                        </Button>
                                    }
                                })}
                            </nav>
                        }
                    })}
                </div>
            </div>
        </div>
    }
}

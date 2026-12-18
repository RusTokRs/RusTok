use super::*;
use crate::core::{BlogLayout, BlogLayoutQuery};

#[component]
pub(super) fn LayoutNavigation(current: BlogLayout, is_article: bool) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let slug = use_route_query_value(core::SELECTED_POST_QUERY_KEY).get();
    let tag = use_route_query_value("tag").get();
    let category = use_route_query_value("category").get();
    let search = use_route_query_value("q").get();
    let cursor = use_route_query_value(core::POSTS_CURSOR_QUERY_KEY).get();
    let search_page = use_route_query_value("page").get();
    let comments_page = use_route_query_value(comments_pagination::COMMENTS_PAGE_QUERY_KEY).get();
    let is_search = search
        .as_ref()
        .is_some_and(|value| !value.trim().is_empty());
    let state = BlogLayoutQuery {
        slug: slug.as_deref(),
        tag: tag.as_deref(),
        category: category.as_deref(),
        search: search.as_deref(),
        posts_cursor: (!is_search).then_some(cursor.as_deref()).flatten(),
        search_page: is_search.then_some(search_page.as_deref()).flatten(),
        comments_page: is_article.then_some(comments_page.as_deref()).flatten(),
    };
    let options = if is_article {
        &core::ARTICLE_LAYOUTS[..]
    } else {
        &core::LIST_LAYOUTS[..]
    };
    view! {
        <nav aria-label=t(locale.as_deref(), "blog.layout.label", "Blog layout") class="flex flex-wrap gap-2">
            {options.iter().map(|&layout| {
                let (key, fallback) = layout.label();
                let href = if is_article { state.href(layout) } else { state.archive_href(layout) };
                view! {
                    <a href=href
                        aria-current=(layout == current).then_some("true")
                        class=if layout == current {
                            "rounded-full bg-primary px-3 py-1 text-xs font-medium text-primary-foreground"
                        } else {
                            "rounded-full border border-border px-3 py-1 text-xs font-medium hover:bg-muted"
                        }>
                        {t(locale.as_deref(), key, fallback)}
                    </a>
                }
            }).collect_view()}
        </nav>
    }
}

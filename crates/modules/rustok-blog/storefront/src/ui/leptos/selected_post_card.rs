use super::*;
use leptos::prelude::*;

#[component]
pub(super) fn SelectedPostCard(
    post: Option<BlogPostDetail>,
    comments_page: u64,
    layout: core::BlogLayout,
    related_posts: Vec<BlogPostListItem>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let Some(post) = post else {
        let empty_state = core::selected_post_empty_state_typed_view(
            t(
                locale.as_deref(),
                "blog.selected.emptyTitle",
                "Pick a published post",
            ),
            t(
                locale.as_deref(),
                "blog.selected.emptyBody",
                "Open a post from the list below with `?slug=` or publish one from the blog admin package.",
            ),
        );
        return view! {
            <article class="rounded-2xl border border-dashed border-border p-6">
                <h3 class="text-lg font-semibold text-card-foreground">
                    {empty_state.title}
                </h3>
                <p class="mt-2 text-sm text-muted-foreground">
                    {empty_state.body}
                </p>
            </article>
        }
        .into_any();
    };

    let post_id = post.id;
    let title_str = post.title.clone();
    let effective_locale = post.effective_locale;
    let status = post.status;
    let (slug, excerpt, published_at) = core::selected_post_fallback_fields(
        post.slug,
        &t(
            locale.as_deref(),
            "blog.selected.missingSlug",
            "missing-slug",
        ),
        post.excerpt,
        &t(
            locale.as_deref(),
            "blog.selected.noExcerpt",
            "No excerpt yet.",
        ),
        post.published_at,
        &t(
            locale.as_deref(),
            "blog.selected.unscheduled",
            "Unscheduled",
        ),
    );
    let tags = post.tags;
    let public_comments = post.public_comments;
    let content = post.content;
    let content_plain_text = core::fallback_text(
        post.content_plain_text,
        &t(
            locale.as_deref(),
            "blog.selected.noBody",
            "No body content yet.",
        ),
    );
    let selected_post_status = core::selected_post_status_view(
        status,
        t(locale.as_deref(), "blog.selected.unknownStatus", "unknown"),
    );
    let selected_post_meta = core::selected_post_meta_view(
        &t(locale.as_deref(), "blog.selected.slugLabel", "slug"),
        slug.as_str(),
        &t(locale.as_deref(), "blog.selected.localeLabel", "locale"),
        effective_locale.as_str(),
        &t(
            locale.as_deref(),
            "blog.selected.publishedLabel",
            "published",
        ),
        published_at.as_str(),
    );
    let author_profile = post.author_profile;
    let category_name = post.category_name;
    let category_id = post.category_id;
    let featured_image_url = post.featured_image_url;
    let feature = layout == core::BlogLayout::Feature;
    let with_toc = layout == core::BlogLayout::Sidebar;
    let featured_image = featured_image_url.map(|url| view! {
        <div class=if feature {
            "mt-4 aspect-[21/9] w-full overflow-hidden rounded-2xl border border-border shadow-sm"
        } else {
            "mt-4 aspect-video w-full overflow-hidden rounded-2xl border border-border shadow-sm"
        }>
            <img src=url alt=title_str.clone() loading="lazy" class="h-full w-full object-cover" />
        </div>
    });
    let (cover_image, body_image) = if feature {
        (featured_image, None)
    } else {
        (None, featured_image)
    };
    let share_slug = slug.clone();
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let index_href = use_context::<crate::BlogIndexHref>()
        .map(|index| index.0)
        .unwrap_or_else(|| {
            route_context.module_route_base(
                route_context
                    .route_segment
                    .as_deref()
                    .unwrap_or(core::DEFAULT_ROUTE_SEGMENT),
            )
        });
    let archive_href = core::editorial::archive_href(&index_href);
    let article_base = route_context.module_route_base(
        route_context
            .route_segment
            .as_deref()
            .unwrap_or(core::DEFAULT_ROUTE_SEGMENT),
    );
    let related_cards = related_posts.into_iter().filter_map(|related| {
        let href = core::module_href(&article_base, &core::percent_encode(related.slug.as_deref()?));
        Some(view! {
            <li lang=related.effective_locale class="overflow-hidden rounded-2xl border border-border bg-card">
                <a href=href class="block focus-visible:outline focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-primary">
                    {related.featured_image_url.map(|url| view! {
                        <img src=url alt="" loading="lazy" class="aspect-video w-full object-cover" />
                    })}
                    <h4 class="p-4 text-sm font-semibold hover:underline">{related.title}</h4>
                </a>
            </li>
        })
    }).collect::<Vec<_>>();
    let related_title = t(locale.as_deref(), "blog.related.title", "Related articles");
    let category_index_href = index_href.clone();
    let tag_index_href = index_href.clone();
    let index_layout = if with_toc {
        core::BlogLayout::SidebarRight
    } else {
        core::BlogLayout::Grid
    };
    let reading_minutes = core::calculate_reading_time(&content_plain_text);
    let reading_time_label = core::format_reading_time(reading_minutes, locale.as_deref());
    let selected_post_content = core::selected_post_content_view(excerpt, content_plain_text);
    let selected_post_header =
        core::selected_post_header_view(post.title, selected_post_meta, selected_post_status);
    let discussion = crate::model::BlogDiscussionProps {
        post_id: post_id.clone(),
        version: post.version,
        content_locale: effective_locale.clone(),
        ui_locale: locale.clone(),
        comments: public_comments,
        comments_page,
    };
    let serialized_discussion = serde_json::to_string(&discussion).unwrap_or_default();
    // The host mounts the interactive island in the browser. Server rendering
    // must not allocate the composer's thread-local action on a Tokio worker.
    #[cfg(feature = "ssr")]
    let discussion_view = view! {
        <crate::ui::comments_list::PublicCommentsList comments=discussion.comments comments_page />
    };
    #[cfg(not(feature = "ssr"))]
    let discussion_view = view! { <crate::ui::comment::BlogDiscussion props=discussion /> };

    view! {
        <article class="rounded-2xl border border-border bg-background p-6">
            <a class="text-xs font-medium text-muted-foreground hover:underline" href=archive_href>
                {t(locale.as_deref(), "blog.layout.back", "Back to all articles")}
            </a>
            {cover_image}
            <div class="mt-3 flex flex-wrap items-center gap-2 text-xs font-medium uppercase tracking-[0.22em] text-muted-foreground">
                {category_name.map(|name| {
                    let category_label = if let Some(cat_id) = category_id {
                        let category_filter = core::BlogLayoutQuery {
                            category: Some(&cat_id),
                            ..Default::default()
                        }.href(index_layout);
                        let category_filter_href = format!("{category_index_href}{category_filter}");
                        view! {
                            <a
                                href=category_filter_href
                                class="rounded-full bg-secondary px-2.5 py-0.5 font-semibold text-secondary-foreground text-xs normal-case tracking-normal hover:bg-secondary/80 transition-colors"
                            >
                                {name}
                            </a>
                        }.into_any()
                    } else {
                        // A display name is not a UUID accepted by the Blog owner.
                        view! {
                            <span class="rounded-full bg-secondary px-2.5 py-0.5 font-semibold text-secondary-foreground text-xs normal-case tracking-normal">
                                {name}
                            </span>
                        }.into_any()
                    };
                    view! {
                        {category_label}
                        <span>{selected_post_header.meta.separator}</span>
                    }
                })}
                {if let Some(author) = author_profile.as_ref() {
                    view! {
                        <span class="font-semibold text-foreground">{author.display_name.clone()}</span>
                        <span>{selected_post_header.meta.separator}</span>
                    }
                    .into_any()
                } else {
                    ().into_any()
                }}
                <span>{selected_post_header.meta.slug_meta}</span>
                <span>{selected_post_header.meta.separator}</span>
                <span>{selected_post_header.meta.locale_meta}</span>
                <span>{selected_post_header.meta.separator}</span>
                <span>{selected_post_header.meta.published_meta}</span>
                <span>{selected_post_header.meta.separator}</span>
                <span>{reading_time_label}</span>
            </div>
            <h3 class="mt-3 text-2xl font-semibold text-foreground">{selected_post_header.title}</h3>
            <div class="mt-3">
                <BlogStatusBadge
                    status=selected_post_header.status.status
                    unknown_label=selected_post_header.status.unknown_label
                />
            </div>
            <p class="mt-3 text-sm text-muted-foreground">{selected_post_content.excerpt}</p>
            {body_image}
            {
                let content_html = content.as_ref().map(|c| c.html.clone());
                view! {
                    <div class=if with_toc { "mt-4 lg:grid lg:grid-cols-12 lg:gap-8 items-start" } else { "mx-auto mt-4 max-w-3xl" }>
                        <div class=if with_toc { "lg:col-span-8 min-w-0" } else { "min-w-0" }>
                            {match content {
                                Some(content) => view! {
                                    <RichTextHtml
                                        view=content
                                        content_locale=effective_locale.clone()
                                        class="text-sm leading-7 text-foreground"
                                    />
                                }
                                .into_any(),
                                None => view! {
                                    <p class="whitespace-pre-line text-sm leading-7 text-muted-foreground">
                                        {selected_post_content.body}
                                    </p>
                                }
                                .into_any(),
                            }}
                        </div>
                        {with_toc.then(|| view! {
                            <aside class="hidden lg:block lg:col-span-4 min-w-0">
                                <TableOfContents
                                    html=content_html.unwrap_or_default()
                                    locale=effective_locale.clone()
                                />
                            </aside>
                        })}
                    </div>
                }
            }
            {if let Some(tags_view) = core::selected_post_tags_view(tags) {
                view! {
                    <div class="mt-5 flex flex-wrap gap-2">
                        {tags_view
                            .items
                            .into_iter()
                            .map(|tag| {
                                let tag_filter = core::BlogLayoutQuery {
                                    tag: Some(tag.as_str()),
                                    ..Default::default()
                                }.href(index_layout);
                                let tag_link = format!("{tag_index_href}{tag_filter}");
                                view! {
                                    <a
                                        href=tag_link
                                        class="inline-flex rounded-full border border-border px-3 py-1 text-xs text-muted-foreground hover:border-primary/50 hover:text-foreground transition-colors"
                                    >
                                        {format!("#{tag}")}
                                    </a>
                                }
                            })
                            .collect_view()}
                    </div>
                }
                .into_any()
            } else {
                ().into_any()
            }}
            <BlogShareButtons title=title_str slug=share_slug />
            {if let Some(author) = author_profile {
                let initial = author
                    .display_name
                    .chars()
                    .next()
                    .unwrap_or('?')
                    .to_uppercase()
                    .to_string();
                view! {
                    <div class="mt-6 flex items-center gap-3 rounded-2xl border border-border bg-card p-4">
                        <div class="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-primary text-sm font-bold text-primary-foreground">
                            {initial}
                        </div>
                        <div class="min-w-0 flex-1">
                            <div class="text-sm font-semibold text-foreground">
                                {author.display_name}
                            </div>
                            <div class="text-xs text-muted-foreground">
                                {format!("@{}", author.handle)}
                            </div>
                        </div>
                    </div>
                }
                .into_any()
            } else {
                ().into_any()
            }}
            {(!related_cards.is_empty()).then(|| view! {
                <section class="my-8 border-t border-border pt-6" aria-labelledby="blog-related-title">
                    <h3 id="blog-related-title" class="mb-4 text-lg font-semibold">{related_title}</h3>
                    <ul class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">{related_cards}</ul>
                </section>
            })}
            <div data-blog-comment-island="true" data-discussion=serialized_discussion>
                {discussion_view}
            </div>
        </article>
    }
    .into_any()
}

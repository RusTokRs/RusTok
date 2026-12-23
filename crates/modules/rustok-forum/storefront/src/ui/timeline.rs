use std::num::NonZeroUsize;

use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::core::thread_post_number;
use crate::i18n::{count_message, t};

/// Read-progress rail for a forum thread.
///
/// `loaded_posts` is how many posts the reader actually has in the document (the topic plus every
/// reply page appended so far). The loaded window is never presented as the current
/// reading position. At the end of pagination the action is a plain anchor; otherwise
/// it follows the owner cursor before scrolling.
#[component]
pub fn TimelineScroller(
    loaded_posts: u64,
    total_posts: u64,
    has_more: bool,
    paging_busy: ReadSignal<bool>,
    on_jump_to_end: Callback<()>,
    on_jump_to_post: Callback<NonZeroUsize>,
    numbered_jump: RwSignal<Option<(NonZeroUsize, bool)>>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let to_top_label = t(
        locale.as_deref(),
        "forum.timeline.toTop",
        "Jump to the first post",
    );
    let to_end_label = t(locale.as_deref(), "forum.timeline.toEnd", "Jump to end");
    let post_label = t(
        locale.as_deref(),
        "forum.timeline.postNumber",
        "Post number",
    );
    let go_label = t(locale.as_deref(), "forum.timeline.jumpToPost", "Go to post");
    let resume_label = t(
        locale.as_deref(),
        "forum.timeline.continueToPost",
        "Continue to post",
    );
    let absent_label = t(
        locale.as_deref(),
        "forum.timeline.postUnavailable",
        "That post number is not in this thread.",
    );
    let input = RwSignal::new(String::new());
    let target = Memo::new(move |_| thread_post_number(&input.get()));
    let loaded_hint = count_message(
        locale.as_deref(),
        "forum.timeline.loaded",
        "{count} posts loaded",
        loaded_posts,
    );
    let total_hint = count_message(
        locale.as_deref(),
        "forum.timeline.total",
        "{count} posts in this thread",
        total_posts,
    );
    let progress_hint = format!("{loaded_hint} \u{00b7} {total_hint}");

    let percentage = if total_posts > 0 {
        ((loaded_posts as f64 / total_posts as f64) * 100.0).clamp(0.0, 100.0) as u64
    } else {
        0
    };

    view! {
        <aside class:hidden=move || total_posts <= 1 && numbered_jump.get().is_none()
            class="sticky top-20 flex flex-col items-center gap-2 rounded-2xl border border-border bg-card/80 p-2 shadow-sm backdrop-blur"
            title=progress_hint.clone()
        >
            <a
                href="#forum-thread-top"
                class="rounded-xl p-1.5 text-xs text-muted-foreground transition hover:bg-muted hover:text-foreground"
                title=to_top_label.clone()
                aria-label=to_top_label
            >
                "\u{2191}"
            </a>

            <div class="flex flex-col items-center py-1">
                <span class="text-xs font-bold text-foreground">{loaded_posts}</span>
                <div
                    class="my-1.5 h-16 w-1 overflow-hidden rounded-full bg-muted"
                    role="progressbar"
                    aria-valuenow=percentage.to_string()
                    aria-valuemin="0"
                    aria-valuemax="100"
                    aria-label=progress_hint.clone()
                >
                    <svg
                        aria-hidden="true"
                        class="block h-full w-full"
                        preserveAspectRatio="none"
                        viewBox="0 0 4 100"
                    >
                        <rect
                            class="fill-primary transition-all duration-300"
                            x="0"
                            y="0"
                            width="4"
                            height=format!("{percentage}")
                        />
                    </svg>
                </div>
                <span class="text-[10px] text-muted-foreground">{total_posts}</span>
            </div>

            {if has_more {
                view! {
                    <Button variant=ButtonVariant::Ghost size=Size::Icon
                        loading=paging_busy aria_label=to_end_label
                        on_click=Box::new(move || on_jump_to_end.run(())) >
                        <span aria-hidden="true">"↓"</span>
                    </Button>
                }.into_any()
            } else {
                view! {
                    <a href="#forum-thread-end"
                        class="rounded-xl p-1.5 text-xs text-muted-foreground transition hover:bg-muted hover:text-foreground"
                        title=to_end_label.clone() aria-label=to_end_label>
                        "↓"
                    </a>
                }.into_any()
            }}
            <form class="flex w-full max-w-36 flex-col gap-1"
                on:submit=move |ev| {
                    ev.prevent_default();
                    if !paging_busy.get_untracked()
                        && let Some(post) = target.get_untracked()
                    {
                        on_jump_to_post.run(post);
                    }
                }>
                <input type="text" inputmode="numeric" required
                    aria-label=post_label.clone() placeholder=post_label
                    aria-invalid=move || (!input.get().is_empty() && target.get().is_none()).to_string()
                    on:input=move |event| input.set(event_target_value(&event))
                    disabled=move || paging_busy.get()
                    class="w-full min-w-0 rounded-lg border border-border bg-background px-2 py-1 text-xs disabled:opacity-60" />
                <button type="submit" disabled=move || paging_busy.get() || target.get().is_none()
                    class="rounded-lg border border-border px-2 py-1 text-xs hover:bg-muted disabled:opacity-60">
                    {go_label}
                </button>
            </form>
            {move || numbered_jump.get().map(|(post, can_continue)| {
                if can_continue {
                    view! {
                        <button type="button" disabled=move || paging_busy.get()
                            on:click=move |_| on_jump_to_post.run(post)
                            class="rounded-lg px-2 text-xs text-primary hover:underline disabled:opacity-60">{resume_label.clone()}</button>
                    }.into_any()
                } else {
                    view! { <p role="status" class="text-center text-xs text-muted-foreground">{absent_label.clone()}</p> }.into_any()
                }
            })}
        </aside>
    }
    .into_any()
}

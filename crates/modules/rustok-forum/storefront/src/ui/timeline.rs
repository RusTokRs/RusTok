use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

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
) -> impl IntoView {
    if total_posts <= 1 {
        return view! { <div class="hidden"></div> }.into_any();
    }

    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let to_top_label = t(
        locale.as_deref(),
        "forum.timeline.toTop",
        "Jump to the first post",
    );
    let to_end_label = t(locale.as_deref(), "forum.timeline.toEnd", "Jump to end");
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
        <aside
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
        </aside>
    }
    .into_any()
}

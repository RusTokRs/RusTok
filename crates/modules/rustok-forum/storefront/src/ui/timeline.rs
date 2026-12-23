use std::num::NonZeroUsize;

use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;
use rustok_ui_leptos::{Button, ButtonVariant, Size};

use crate::core::thread_post_number;
use crate::i18n::{count_message, t};
use crate::model::ForumReplyPage;

/// Track this mounted thread only. Page appends, resized posts and layout changes
/// schedule one measurement on the next frame, after the DOM is committed.
pub(crate) fn thread_reading_position(
    posts_root: NodeRef<leptos::html::Aside>,
    opening_root: NodeRef<leptos::html::Div>,
    replies_root: NodeRef<leptos::html::Div>,
    replies: RwSignal<ForumReplyPage>,
) -> ReadSignal<u64> {
    let (current, set_current) = signal(1_u64);
    #[cfg(target_arch = "wasm32")]
    {
        use crate::core::{thread_post_at_offset, thread_reading_candidate, thread_reading_line};
        use leptos::ev;
        use leptos::leptos_dom::helpers::{request_animation_frame, window_event_listener};
        use leptos::wasm_bindgen::{JsCast, closure::Closure};

        // Keep the callback alive exactly as long as its observer. The local
        // arena slot also drops this guard when the component is disposed.
        struct LayoutObservation {
            observer: web_sys::ResizeObserver,
            _callback: Closure<dyn FnMut()>,
        }
        impl Drop for LayoutObservation {
            fn drop(&mut self) {
                self.observer.disconnect();
            }
        }
        let observation = StoredValue::new_local(None::<LayoutObservation>);
        let pending = RwSignal::new(false);
        let schedule = move || {
            if pending.try_get_untracked() != Some(false) {
                return;
            }
            pending.set(true);
            request_animation_frame(move || {
                // A pending frame may outlive the mounted thread; disposed
                // signals must not be read or written.
                if pending.try_get_untracked() != Some(true) {
                    return;
                }
                pending.set(false);
                let Some(root) = posts_root.get_untracked() else {
                    return;
                };
                let Some(window) = web_sys::window() else {
                    return;
                };
                let Some(height) = window
                    .inner_height()
                    .ok()
                    .and_then(|height| height.as_f64())
                else {
                    return;
                };
                let opening = opening_root.get_untracked();
                let reply_column = replies_root.get_untracked();
                let opening_parent = opening
                    .as_ref()
                    .map(|element| element.unchecked_ref::<web_sys::Element>())
                    .unwrap_or_else(|| root.unchecked_ref::<web_sys::Element>());
                let reply_parent = reply_column
                    .as_ref()
                    .map(|element| element.unchecked_ref::<web_sys::Element>())
                    .unwrap_or_else(|| root.unchecked_ref::<web_sys::Element>());
                let margin = opening_parent
                    .query_selector(":scope > [data-thread-post-number=\"1\"]")
                    .ok()
                    .flatten()
                    .and_then(|opening| window.get_computed_style(&opening).ok().flatten())
                    .and_then(|style| style.get_property_value("scroll-margin-top").ok())
                    .and_then(|value| value.trim().strip_suffix("px")?.parse::<f64>().ok());
                let Some(line) = thread_reading_line(height, margin) else {
                    return;
                };
                let loaded = replies.with_untracked(|page| page.items.len().saturating_add(1));
                let top_at = |post| {
                    // Match only owner-rendered post roots, not arbitrary
                    // nested HTML in a user's message.
                    let selector = if post == 1 {
                        ":scope > [data-thread-post-number=\"1\"]".to_owned()
                    } else {
                        format!(
                            ":scope > [data-forum-thread-replies] > [data-forum-reply-list] > article[data-thread-post-number=\"{post}\"]"
                        )
                    };
                    let parent = if post == 1 {
                        opening_parent
                    } else {
                        reply_parent
                    };
                    parent
                        .query_selector(&selector)
                        .ok()
                        .flatten()
                        .map(|element| element.get_bounding_client_rect().top())
                };
                let position = if opening.is_some() || reply_column.is_some() {
                    let first = top_at(1).map(|top| (1, top));
                    let reply = thread_post_at_offset(
                        loaded.saturating_sub(1),
                        line,
                        |index| top_at(index + 1),
                    )
                    .and_then(|index| top_at(index + 1).map(|top| (index + 1, top)));
                    thread_reading_candidate(first, reply, line)
                } else {
                    thread_post_at_offset(loaded, line, top_at)
                };
                if let Some(post) = position {
                    let post = post as u64;
                    if current.try_get_untracked() != Some(post) {
                        let _ = set_current.try_set(post);
                    }
                }
            });
        };
        let scroll = window_event_listener(ev::scroll, move |_| schedule());
        let resize = window_event_listener(ev::resize, move |_| schedule());
        on_cleanup(move || {
            scroll.remove();
            resize.remove();
            let _ = observation.try_set_value(None);
        });
        Effect::new(move |_| {
            let root = posts_root.get();
            let opening = opening_root.get();
            let reply_column = replies_root.get();
            let layout = root.and_then(|root| {
                let callback = Closure::<dyn FnMut()>::new(move || schedule());
                let observer =
                    web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()).ok()?;
                let element = root.unchecked_ref::<web_sys::Element>();
                observer.observe(element);
                // The mobile contents disclosure is a sibling of the reading column.
                if let Some(parent) = element.parent_element() {
                    observer.observe(&parent);
                }
                for column in [opening, reply_column].into_iter().flatten() {
                    let element = column.unchecked_ref::<web_sys::Element>();
                    observer.observe(element);
                    if let Some(parent) = element.parent_element() {
                        observer.observe(&parent);
                    }
                }
                Some(LayoutObservation {
                    observer,
                    _callback: callback,
                })
            });
            observation.set_value(layout);
            schedule();
        });
        Effect::new(move |_| {
            let _ = replies.with(|page| page.items.len());
            schedule();
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (posts_root, opening_root, replies_root, replies, set_current);
    current
}

/// Read-progress rail for a forum thread.
///
/// The current position is measured in the mounted thread; the loaded count
/// remains a separate pagination hint. At the end of pagination the action is
/// a plain anchor; otherwise it follows the owner cursor before scrolling.
#[component]
pub fn TimelineScroller(
    current_post: ReadSignal<u64>,
    loaded_posts: u64,
    total_posts: u64,
    has_more: bool,
    paging_busy: ReadSignal<bool>,
    on_jump_to_end: Callback<()>,
    on_jump_to_post: Callback<NonZeroUsize>,
    numbered_jump: RwSignal<Option<(NonZeroUsize, bool)>>,
    #[prop(default = false)] compact: bool,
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

    let position = move || current_post.get().clamp(1, loaded_posts.max(1));
    let percentage = move || {
        ((position() as f64 / total_posts.max(1) as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0) as u64
    };

    view! {
        <aside class:hidden=move || total_posts <= 1 && numbered_jump.get().is_none()
            class=if compact {
                "flex min-w-0 flex-wrap items-center justify-between gap-2 rounded-2xl border border-border bg-card/80 p-2 shadow-sm backdrop-blur"
            } else {
                "sticky top-20 flex min-w-0 flex-col items-center gap-2 rounded-2xl border border-border bg-card/80 p-2 shadow-sm backdrop-blur"
            }
            aria-busy=move || paging_busy.get().to_string()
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

            <div class=if compact { "flex shrink-0 items-center gap-2 py-1" } else { "flex shrink-0 flex-col items-center py-1" }>
                <span class="text-xs font-bold text-foreground">{position}</span>
                <div
                    class=if compact { "sr-only" } else { "my-1.5 h-16 w-1 overflow-hidden rounded-full bg-muted" }
                    role="progressbar"
                    aria-valuenow=move || position().to_string()
                    aria-valuemin="1"
                    aria-valuemax=total_posts.max(1).to_string()
                    aria-label=post_label.clone()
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
                            height=move || percentage().to_string()
                        />
                    </svg>
                </div>
                {compact.then(|| view! { <span aria-hidden="true" class="text-xs text-muted-foreground">"/"</span> })}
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
            <form class=if compact {
                "grid w-full min-w-0 basis-full grid-cols-[minmax(0,1fr)_minmax(0,1fr)] gap-1"
            } else {
                "flex w-full min-w-0 max-w-36 flex-col gap-1"
            }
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
                    class="min-w-0 rounded-lg border border-border px-2 py-1 text-xs [overflow-wrap:anywhere] hover:bg-muted disabled:opacity-60">
                    {go_label}
                </button>
            </form>
            {move || numbered_jump.get().map(|(post, can_continue)| {
                if can_continue {
                    view! {
                        <button type="button" disabled=move || paging_busy.get()
                            on:click=move |_| on_jump_to_post.run(post)
                            class="w-full min-w-0 basis-full rounded-lg px-2 text-xs text-primary [overflow-wrap:anywhere] hover:underline disabled:opacity-60">{resume_label.clone()}</button>
                    }.into_any()
                } else {
                    view! { <p role="status" class="w-full min-w-0 basis-full text-center text-xs text-muted-foreground [overflow-wrap:anywhere]">{absent_label.clone()}</p> }.into_any()
                }
            })}
        </aside>
    }
    .into_any()
}

use leptos::ev::Event;
use leptos::html::Div;
use leptos::prelude::*;
#[cfg(target_arch = "wasm32")]
use leptos_use::use_intersection_observer;

use rustok_grid::{GridPagination, PaginationMode};

/// The choices offered by the "rows per page" selector when the caller does not configure any.
///
/// Re-exported from the core rather than repeated here: the picker and the state machine that
/// validates a page size must agree on the list, and only the core can guarantee that.
pub use rustok_grid::DEFAULT_PAGE_SIZE_OPTIONS;

/// Footer bar: range summary, page size, mode switch, page navigation and the
/// infinite-scroll sentinel.
#[component]
pub fn GridPaginationBar(
    pagination: Signal<GridPagination>,
    on_page_change: Callback<usize>,
    on_page_size_change: Callback<usize>,
    on_mode_change: Callback<PaginationMode>,
    on_load_more: Callback<()>,
    /// Whether the footer offers the cumulative mode and its load-more controls.
    #[prop(default = true)]
    allow_infinite_scroll: bool,
    /// Selectable page sizes. The current page size is always included so the
    /// `<select>` can never end up showing a blank value.
    #[prop(default = None)]
    page_size_options: Option<Vec<usize>>,
) -> impl IntoView {
    let messages = StoredValue::new(use_context::<rustok_grid::GridMessages>().unwrap_or_default());
    let pagination = Signal::derive(move || {
        let mut state = pagination.get();
        if !allow_infinite_scroll {
            state.mode = PaginationMode::Paged;
        }
        state
    });
    let sentinel_ref = NodeRef::<Div>::new();
    // An unset list stays empty here; the core's normalizer is what turns "unset" into the default
    // choices, exactly like every other page-size decision in the grid.
    let configured_options = StoredValue::new(page_size_options.unwrap_or_default());

    // Infinite scroll: load the next page when the sentinel becomes visible.
    #[cfg(target_arch = "wasm32")]
    let observer_on_load_more = on_load_more;
    #[cfg(target_arch = "wasm32")]
    let _observer = use_intersection_observer(sentinel_ref, move |entries, _| {
        if !entries.iter().any(|entry| entry.is_intersecting()) {
            return;
        }
        let state = pagination.get_untracked();
        if state.mode == PaginationMode::Infinite && state.has_next {
            observer_on_load_more.run(());
        }
    });

    let current_page = move || pagination.get().page;
    let total_pages = move || pagination.get().total_pages();
    let total_items = move || pagination.get().total;
    let from_item = move || pagination.get().from_index();
    let to_item = move || pagination.get().to_index();
    let page_size = move || pagination.get().page_size;
    let has_prev = move || pagination.get().has_previous();
    let has_next = move || pagination.get().has_next;
    let is_infinite = move || pagination.get().mode == PaginationMode::Infinite;

    let size_options = move || {
        GridPagination::normalize_page_size_options(&configured_options.get_value(), page_size())
    };

    view! {
        <div class="flex flex-col sm:flex-row items-center justify-between gap-3 px-4 py-3 border-t border-border/80 bg-muted/20 text-xs text-muted-foreground select-none">
            // Range summary & page size
            <div class="flex items-center gap-3">
                <div class="flex items-center gap-1.5" aria-live="polite">
                    {move || messages.get_value().range(from_item(), to_item(), total_items())}
                </div>

                <div class="h-3 w-px bg-border/60" aria-hidden="true"></div>

                <label class="flex items-center gap-1.5">
                    <span>{messages.get_value().text("grid.rowsPerPage")}</span>
                    <select
                        prop:value=move || page_size().to_string()
                        on:change=move |ev: Event| {
                            if let Ok(size) = event_target_value(&ev).parse::<usize>()
                                && size > 0
                            {
                                on_page_size_change.run(size);
                            }
                        }
                        class="text-xs rounded border border-border bg-background px-1.5 py-0.5 text-foreground focus:border-primary focus:outline-none"
                    >
                        {move || {
                            let current = page_size();
                            size_options()
                                .into_iter()
                                .map(|size| {
                                    view! {
                                        <option value=size.to_string() selected=size == current>
                                            {size.to_string()}
                                        </option>
                                    }
                                })
                                .collect_view()
                        }}
                    </select>
                </label>
            </div>

            // Mode switch & page navigation
            <nav class="flex items-center gap-2" aria-label=messages.get_value().text("grid.pagination")>
                <Show when=move || allow_infinite_scroll>
                    <button
                        type="button"
                        on:click=move |_| {
                            let next_mode = if is_infinite() {
                                PaginationMode::Paged
                            } else {
                                PaginationMode::Infinite
                            };
                            on_mode_change.run(next_mode);
                        }
                        class="text-[11px] px-2 py-1 rounded border border-border hover:bg-muted font-medium transition-colors text-foreground/80 flex items-center gap-1"
                        title=messages.get_value().text("grid.modeHint")
                    >
                        {move || if is_infinite() { messages.get_value().text("grid.modeInfinite") } else { messages.get_value().text("grid.modePaged") }}
                    </button>
                </Show>

                <Show when=move || !is_infinite()>
                    <div class="flex items-center gap-1 ml-2">
                        <button
                            type="button"
                            aria-label=messages.get_value().text("grid.previous")
                            disabled=move || !has_prev()
                            on:click=move |_| {
                                let page = current_page();
                                if page > 1 {
                                    on_page_change.run(page - 1);
                                }
                            }
                            class="px-2 py-1 rounded border border-border disabled:opacity-40 disabled:cursor-not-allowed hover:bg-muted font-medium text-foreground transition-colors"
                        >
                            {messages.get_value().text("grid.previous")}
                        </button>
                        <span class="px-2 font-medium text-foreground">
                            {move || current_page()} " / " {move || total_pages()}
                        </span>
                        <button
                            type="button"
                            aria-label=messages.get_value().text("grid.next")
                            disabled=move || !has_next()
                            on:click=move |_| {
                                if has_next() {
                                    on_page_change.run(current_page().saturating_add(1));
                                }
                            }
                            class="px-2 py-1 rounded border border-border disabled:opacity-40 disabled:cursor-not-allowed hover:bg-muted font-medium text-foreground transition-colors"
                        >
                            {messages.get_value().text("grid.next")}
                        </button>
                    </div>
                </Show>
            </nav>

            // The explicit button keeps infinite loading available to keyboard users; the
            // sentinel remains a pointer-free enhancement for observers.
            <Show when=move || is_infinite() && has_next()>
                <div class="flex items-center gap-2">
                    <button
                        type="button"
                        aria-label=messages.get_value().text("grid.loadMore")
                        on:click=move |_| {
                            if is_infinite() && has_next() {
                                on_load_more.run(());
                            }
                        }
                        class="text-[11px] px-2 py-1 rounded border border-border hover:bg-muted font-medium text-foreground transition-colors"
                    >
                        {messages.get_value().text("grid.loadMore")}
                    </button>
                    <div
                        node_ref=sentinel_ref
                        class="h-1 w-full -mt-2 opacity-0 pointer-events-none"
                        aria-hidden="true"
                    />
                </div>
            </Show>
        </div>
    }
}

/// Navigation for a server page whose absolute position and total are unknown.
#[derive(Clone, Copy)]
pub struct GridCursorPagination {
    /// Request the previous page when available.
    pub on_previous: Option<Callback<()>>,
    /// Request the next page when available.
    pub on_next: Option<Callback<()>>,
}

#[component]
pub(crate) fn GridCursorPaginationBar(navigation: GridCursorPagination) -> impl IntoView {
    let messages = use_context::<rustok_grid::GridMessages>().unwrap_or_default();
    let button =
        "rounded border border-border px-2 py-1 font-medium hover:bg-muted disabled:opacity-40";
    view! {
        <nav class="flex justify-end gap-2" aria-label=messages.text("grid.pagination")>
            <button type="button" class=button
                disabled=navigation.on_previous.is_none()
                on:click=move |_| {
                    if let Some(action) = navigation.on_previous { action.run(()); }
                }
            >{messages.text("grid.previous")}</button>
            <button type="button" class=button
                disabled=navigation.on_next.is_none()
                on:click=move |_| {
                    if let Some(action) = navigation.on_next { action.run(()); }
                }
            >{messages.text("grid.next")}</button>
        </nav>
    }
}

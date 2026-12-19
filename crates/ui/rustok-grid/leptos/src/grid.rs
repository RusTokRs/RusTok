use std::collections::HashMap;

use leptos::prelude::*;

use crate::{
    column_order::ColumnOrder,
    filter_inputs::FilterReset,
    header::GridHeader,
    layout::grid_layout,
    pagination::{GridCursorPagination, GridCursorPaginationBar, GridPaginationBar, GridScrollEnd},
    results::{GridExportColumn, GridResultScope, csv_columns, export_csv},
    row::GridRowView,
    sticky::StickyColumns,
    toolbar::GridToolbar,
    use_grid_locale,
};
use rustok_grid::{
    CellValue, ColumnFilters, ColumnWidths, FilterValue, GridColumnDef, GridMessages,
    GridPagination, PaginationMode, RowSelection, SortState, visible_column_count,
};

/// SSR-first data grid.
///
/// # Data flow
///
/// The component is **uncontrolled by default and controlled on demand**:
/// every piece of state (filters, sort, selection, pagination) can be handed
/// in as an `RwSignal` and is otherwise created locally.
///
/// Pagination follows the caller’s data contract:
///
/// * **client-side** (default): the grid owns `total` (derived
///   from `data`) and slices `data` itself.
/// * **numbered server pages** (`on_page_change` provided): the caller owns `data` and
///   must keep `pagination.total` up to date; the grid never slices and
///   reports the *clamped, effective* page number back.
/// * **cursor-backed server pages** (`cursor_pagination` provided): the grid renders
///   all received rows and invokes the provided previous/next callbacks.
///
/// # Sorting
///
/// Header sorting is only advertised when it can change the rows, so a column
/// never grows a click affordance that does nothing:
///
/// * `sort_cell` provided — the grid orders the client-side rows by the active
///   [`SortState`] before slicing, using the caller's
///   [`CellValue`] vocabulary and the core comparator;
/// * `on_sort_change` — the caller applies the requested order,
///   and the grid only reports the state;
/// * neither — headers render as plain labels.
///
/// # Locale
///
/// Grid chrome comes from [`GridMessages`]. An explicit catalog wins; otherwise
/// the ambient [`GridLocale`] provided by the host is used, so a table cannot
/// stay English-only because a call site forgot `messages`.
#[component]
pub fn DataGrid<T, K, KF>(
    /// Column definitions. Visibility is then owned by the grid (toolbar).
    columns: Vec<GridColumnDef>,
    /// Allow operators to reorder columns.
    #[prop(default = true)]
    enable_column_reordering: bool,
    /// Save column order, width and visibility under a caller-scoped browser key.
    #[prop(optional_no_strip, into)]
    layout_key: Option<String>,
    /// Keep the title and filter rows visible inside a bounded scrolling table.
    #[prop(default = false)]
    sticky_header: bool,
    /// Keep one named column at the inline start edge while scrolling.
    #[prop(optional)]
    sticky_start_column: Option<String>,
    /// Keep one named column at the inline end edge while scrolling.
    #[prop(optional)]
    sticky_end_column: Option<String>,
    data: Signal<Vec<T>>,
    /// Stable, unique row identity. Used for selection and for keyed
    /// rendering, so rows are not rebuilt on every data change.
    key_fn: KF,
    cell_renderer: Callback<(T, String), AnyView>,
    #[prop(optional)] is_loading: Option<Signal<bool>>,
    #[prop(optional)] empty_message: Option<String>,
    #[prop(optional)] on_row_click: Option<Callback<T>>,
    #[prop(optional)] pagination: Option<RwSignal<GridPagination>>,
    /// Render a server page with previous/next navigation and no assumed total.
    #[prop(optional)]
    cursor_pagination: Option<GridCursorPagination>,
    #[prop(optional)] on_page_change: Option<Callback<usize>>,
    #[prop(optional)] on_page_size_change: Option<Callback<usize>>,
    /// Selectable page sizes for the footer's "rows per page" picker. The current size is always
    /// offered, and an unset list falls back to the core's `DEFAULT_PAGE_SIZE_OPTIONS` — the same
    /// contract the Dioxus grid exposes, so either host can configure its picker.
    #[prop(optional)]
    page_size_options: Option<Vec<usize>>,
    /// Use numbered pages only for consumers that replace rows on each page.
    #[prop(default = true)]
    allow_infinite_scroll: bool,
    /// Show the navigation footer for this table.
    #[prop(default = true)]
    show_pagination: bool,
    /// Show page numbers and a direct jump for a known page count.
    #[prop(default = true)]
    show_page_numbers: bool,
    #[prop(optional)] on_load_more: Option<Callback<()>>,
    #[prop(optional)] filters: Option<RwSignal<ColumnFilters>>,
    #[prop(optional)] on_filter_change: Option<Callback<ColumnFilters>>,
    #[prop(optional)] sort_state: Option<RwSignal<SortState>>,
    #[prop(optional)] on_sort_change: Option<Callback<SortState>>,
    /// Client-side ordering key: `(row, column id) -> CellValue`.
    ///
    /// When present the grid sorts its own rows (client-side mode) with the
    /// core comparator, so ties keep their input order. Without it the grid
    /// cannot know how to compare two rows and stops advertising sorting until
    /// the caller sorts itself through `on_sort_change`.
    #[prop(optional)]
    sort_cell: Option<Callback<(T, String), CellValue>>,
    #[prop(optional)] selection: Option<RwSignal<RowSelection>>,
    #[prop(optional)] on_selection_change: Option<Callback<RowSelection>>,
    #[prop(optional)] column_widths: Option<RwSignal<ColumnWidths>>,
    #[prop(optional)] on_column_widths_change: Option<Callback<ColumnWidths>>,
    #[prop(optional)] bulk_actions: Option<Callback<usize, AnyView>>,
    /// Treat the complete, already-filtered local collection as selectable.
    #[prop(default = false)]
    enable_select_all_results: bool,
    /// Request selection of all filtered results from the owner of server pages.
    #[prop(optional)]
    on_select_all_results: Option<Callback<GridResultScope>>,
    /// Opt in to local CSV export with explicitly reportable columns.
    #[prop(optional)]
    export_columns: Option<Vec<GridExportColumn<T>>>,
    /// Request a CSV export from the owner of server pages.
    #[prop(optional)]
    on_export_results: Option<Callback<GridResultScope>>,
    /// Accessible name of the table, announced by screen readers.
    #[prop(optional)]
    aria_label: Option<String>,
    /// Catalog copy resolved from the host effective UI locale.
    #[prop(default = rustok_grid::GridMessages::default())]
    messages: rustok_grid::GridMessages,
) -> impl IntoView
where
    T: Send + Sync + Clone + 'static,
    K: std::fmt::Display + 'static,
    KF: Fn(&T) -> K + Send + Sync + Copy + 'static,
{
    // An explicit catalog wins; otherwise the host's ambient locale applies, so
    // `messages` stays an override instead of a mandatory per-call-site ritual.
    let messages = if messages.locale().is_some() {
        messages
    } else {
        GridMessages::for_locale(use_grid_locale().as_deref())
    };
    let grid_loading = messages.text("grid.loading");
    let definitions = RwSignal::new(columns);
    let order = enable_column_reordering.then(|| ColumnOrder::new(definitions));
    let local_columns: Signal<Vec<GridColumnDef>> = match order {
        Some(order) => order.columns.into(),
        None => definitions.into(),
    };
    let local_widths = column_widths.unwrap_or_else(|| RwSignal::new(ColumnWidths::new()));
    let layout_reset = grid_layout(layout_key.as_deref(), definitions, local_widths, order);
    let local_filters = filters.unwrap_or_else(|| RwSignal::new(ColumnFilters::new()));
    let filter_reset = FilterReset(RwSignal::new(0));
    let local_sort = sort_state.unwrap_or_else(|| RwSignal::new(SortState::default()));
    let local_selection = selection.unwrap_or_else(|| RwSignal::new(RowSelection::new()));
    let local_pagination = pagination.unwrap_or_else(|| RwSignal::new(GridPagination::default()));

    let empty_msg = StoredValue::new(empty_message.unwrap_or_else(|| messages.text("grid.empty")));
    let table_label = aria_label.unwrap_or_else(|| messages.text("grid.name"));
    let loading_signal = is_loading.unwrap_or_else(|| Signal::derive(|| false));
    let has_sticky_columns = sticky_start_column.is_some() || sticky_end_column.is_some();
    let sticky = StoredValue::new(StickyColumns {
        header: sticky_header,
        start: sticky_start_column,
        end: sticky_end_column,
    });
    let viewport = NodeRef::<leptos::html::Div>::new();
    let scroll_end = NodeRef::<leptos::html::Div>::new();
    let table_class = if sticky_header || has_sticky_columns {
        "w-full table-fixed border-separate border-spacing-0 text-left"
    } else {
        "w-full table-fixed border-collapse text-left"
    };

    // Without server page navigation the grid owns totals and slicing.
    let client_side = on_page_change.is_none() && cursor_pagination.is_none();

    // Pagination as it should be rendered. Deriving `total` (instead of only
    // patching it from an `Effect`) keeps the first SSR paint correct —
    // effects never run on the server.
    let effective_pagination = Signal::derive(move || {
        let mut pagination = local_pagination.get();
        if !allow_infinite_scroll {
            pagination.mode = PaginationMode::Paged;
        }
        if client_side {
            pagination.set_total(data.get().len() as u64);
        }
        pagination
    });
    let viewport_class = move || {
        if client_side
            && show_pagination
            && effective_pagination.with(|state| state.mode == PaginationMode::Infinite)
        {
            "w-full max-h-[36rem] overflow-auto relative isolate [overflow-anchor:none]"
        } else if sticky_header {
            "w-full max-h-[36rem] overflow-auto relative isolate"
        } else if has_sticky_columns {
            "w-full overflow-x-auto relative isolate"
        } else {
            "w-full overflow-x-auto relative"
        }
    };

    // Keep the caller-visible signal in sync on the client.
    if client_side {
        Effect::new(move |_| {
            let total = data.get().len() as u64;
            if local_pagination.get_untracked().total != total {
                local_pagination.update(|pagination| pagination.set_total(total));
            }
        });
    }

    // Client-side ordering. Keys are resolved once per row, so the comparator
    // itself stays allocation-free and the sort is a plain `sort_by` over the
    // core's `CellValue` semantics (stable: equal rows keep their input order).
    let sorted_items = move || {
        let items = data.get();
        if !client_side {
            return items;
        }
        let Some(cell_of) = sort_cell else {
            return items;
        };
        let sort = local_sort.get();
        let Some((column_id, _direction)) = sort.active() else {
            return items;
        };
        let column_id = column_id.to_string();
        let mut keyed: Vec<(CellValue, T)> = items
            .into_iter()
            .map(|item| (cell_of.run((item.clone(), column_id.clone())), item))
            .collect();
        sort.sort_items(&mut keyed, |entry, _column_id| entry.0.clone());
        keyed.into_iter().map(|(_, item)| item).collect()
    };

    // Rows to render: the current page (client-side) or whatever the caller
    // provided (server-side).
    let display_items = move || {
        let items = sorted_items();
        if !client_side || !show_pagination {
            return items;
        }
        let (start, end) = effective_pagination.get().slice_bounds(items.len());
        items[start..end].to_vec()
    };

    let visible_rows = visible_row_values(display_items, key_fn);
    let page_row_ids = Memo::new(move |_| visible_rows.with(|rows| rows.ids.clone()));

    // Sorting is advertised only when it can actually reorder rows: the grid
    // sorts client-side, or the caller applies the order through `on_sort_change`.
    let sort_enabled =
        Signal::derive(move || (client_side && sort_cell.is_some()) || on_sort_change.is_some());

    let visible_colspan = move || visible_column_count(&local_columns.get()).max(1);

    let notify_selection = move || {
        if let Some(on_sel) = on_selection_change {
            on_sel.run(local_selection.get_untracked());
        }
    };

    let select_local_results = client_side && enable_select_all_results;
    let select_server_results = !client_side && on_select_all_results.is_some();
    let export_server_results = !client_side && on_export_results.is_some();
    let selected_scope = StoredValue::new(None::<(RowSelection, ColumnFilters)>);
    let local_result_ids = Memo::new(move |_| {
        if select_local_results {
            data.with(|rows| rows.iter().map(|row| key_fn(row).to_string()).collect())
        } else {
            RowSelection::new()
        }
    });
    if select_local_results {
        Effect::new(move |_| {
            let ids = local_result_ids.get();
            let filters = local_filters.get();
            let stale = selected_scope.with_value(|scope| {
                scope
                    .as_ref()
                    .is_some_and(|(selected_ids, selected_filters)| {
                        *selected_ids != ids || *selected_filters != filters
                    })
            });
            if stale {
                selected_scope.set_value(None);
                if !local_selection.with_untracked(RowSelection::is_empty) {
                    local_selection.update(RowSelection::clear);
                    notify_selection();
                }
            }
        });
    }
    let result_scope = move || GridResultScope {
        filters: local_filters.get_untracked(),
        sort: local_sort.get_untracked(),
        selection: local_selection.get_untracked(),
    };
    let select_results = move |_| {
        if loading_signal.get_untracked() {
            return;
        }
        if select_local_results {
            let ids = local_result_ids.get_untracked();
            if !ids.is_empty() {
                selected_scope.set_value(Some((ids.clone(), local_filters.get_untracked())));
                local_selection.set(ids);
                notify_selection();
            }
        } else if let Some(select) = on_select_all_results {
            select.run(result_scope());
        }
    };
    let export_columns = StoredValue::new(export_columns.filter(|_| client_side));
    let local_csv_columns = Signal::derive(move || {
        export_columns.with_value(|allowed| {
            allowed.as_ref().map_or_else(Vec::new, |allowed| {
                local_columns.with(|columns| csv_columns(columns, allowed))
            })
        })
    });
    let export_failed = RwSignal::new(false);
    let export_results = move |_| {
        if loading_signal.get_untracked() {
            return;
        }
        if export_server_results {
            if let Some(export) = on_export_results {
                export.run(result_scope());
            }
            return;
        }
        let columns = local_csv_columns.get_untracked();
        if columns.is_empty() {
            return;
        }
        let selection = local_selection.get_untracked();
        let results = untrack(sorted_items);
        let mut rows = results
            .into_iter()
            .filter(|row| selection.is_empty() || selection.is_selected(&key_fn(row).to_string()))
            .peekable();
        export_failed.set(rows.peek().is_none() || export_csv(&columns, rows).is_err());
    };

    let notify_filters = move || {
        if let Some(on_change) = on_filter_change {
            on_change.run(local_filters.get_untracked());
        }
    };

    let handle_resize = Callback::new(move |(col_id, width): (String, u32)| {
        let bounds = local_columns
            .get_untracked()
            .iter()
            .find(|c| c.id.as_str() == col_id)
            .map(|c| (c.width.min, c.width.max));
        if let Some((min, max)) = bounds {
            local_widths.update(|widths| {
                widths.set_clamped(col_id, width, min, max);
            });
            if let Some(on_widths) = on_column_widths_change {
                on_widths.run(local_widths.get_untracked());
            }
        }
    });

    let handle_filter_change = Callback::new(move |(col_id, value): (String, FilterValue)| {
        let mut changed = false;
        local_filters.update(|filters| {
            changed = filters.set(col_id, value);
        });
        if changed {
            // A different result set invalidates the current page.
            local_pagination.update(|pagination| pagination.set_page(1));
            notify_filters();
        }
    });

    let handle_clear_filters = Callback::new(move |_| {
        filter_reset
            .0
            .update(|revision| *revision = revision.wrapping_add(1));
        let mut changed = false;
        local_filters.update(|filters| {
            changed = filters.clear();
        });
        if changed {
            local_pagination.update(|pagination| pagination.set_page(1));
            notify_filters();
        }
    });

    let handle_sort = Callback::new(move |col_id: String| {
        local_sort.update(|sort| sort.toggle(&col_id));
        local_pagination.update(|pagination| pagination.set_page(1));
        if let Some(on_sort) = on_sort_change {
            on_sort.run(local_sort.get_untracked());
        }
    });

    let handle_toggle_visibility = Callback::new(move |col_id: String| {
        // Removing the source grip can detach its capture-loss handler.
        if let Some(order) = order {
            order.cancel();
        }
        definitions.update(|cols| {
            for column in cols.iter_mut() {
                if column.id.as_str() == col_id {
                    column.visible = !column.visible;
                }
            }
        });
    });

    let handle_toggle_row_select = Callback::new(move |id: String| {
        local_selection.update(|selection| {
            selection.toggle(id);
        });
        notify_selection();
    });

    // "Select all" is scoped to the rows currently on screen, which is what
    // the checkbox in the header claims to do.
    let handle_toggle_all_select = Callback::new(move |check_all: bool| {
        let current_ids = page_row_ids.get();
        local_selection.update(|selection| {
            if check_all {
                selection.select_all(current_ids.clone());
            } else {
                selection.deselect_all(current_ids.iter().map(String::as_str));
            }
        });
        notify_selection();
    });

    let all_selected =
        Signal::derive(move || local_selection.get().is_all_selected(page_row_ids.get()));
    let some_selected = Signal::derive(move || {
        local_selection
            .get()
            .is_partially_selected(page_row_ids.get())
    });

    let handle_page_change = Callback::new(move |requested: usize| {
        let mut effective = requested;
        local_pagination.update(|pagination| {
            effective = pagination.go_to_page(requested);
        });
        if let Some(cb) = on_page_change {
            // Report the page the grid actually switched to, never an
            // out-of-range number a user managed to click.
            cb.run(effective);
        }
    });

    let handle_page_size_change = Callback::new(move |new_size: usize| {
        let previous_page = local_pagination.get_untracked().page;
        local_pagination.update(|pagination| pagination.set_page_size(new_size));
        let current = local_pagination.get_untracked();
        if let Some(cb) = on_page_size_change {
            cb.run(current.page_size);
        }
        // Changing the page size sends the user back to page 1; a server-side
        // consumer has to learn about that too — but only when it happened.
        if previous_page != current.page
            && let Some(cb) = on_page_change
        {
            cb.run(current.page);
        }
    });

    let handle_mode_change = Callback::new(move |mode: PaginationMode| {
        if !allow_infinite_scroll || mode == local_pagination.with_untracked(|page| page.mode) {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        let visible = if client_side {
            viewport.get_untracked().and_then(|viewport| {
                first_visible_row(&viewport).map(|(index, row)| {
                    let top = row.get_bounding_client_rect().top();
                    (viewport, index, row, top)
                })
            })
        } else {
            None
        };

        local_pagination.update(|pagination| {
            pagination.set_mode(mode);
            #[cfg(target_arch = "wasm32")]
            if mode == PaginationMode::Paged
                && let Some((_, index, _, _)) = &visible
            {
                pagination.set_page(index / pagination.page_size + 1);
            }
        });

        #[cfg(target_arch = "wasm32")]
        if let Some((viewport, _, row, top)) = visible {
            if mode == PaginationMode::Infinite {
                request_animation_frame(move || {
                    if row.is_connected()
                        && local_pagination
                            .with_untracked(|page| page.mode == PaginationMode::Infinite)
                    {
                        let shift = row.get_bounding_client_rect().top() - top;
                        viewport.set_scroll_top((f64::from(viewport.scroll_top()) + shift).round() as _);
                    }
                });
            } else {
                viewport.set_scroll_top(0);
            }
        }
    });

    let handle_load_more = Callback::new(move |_| {
        let mut next = effective_pagination.get_untracked();
        if !allow_infinite_scroll
            || next.mode != PaginationMode::Infinite
            || !next.has_next
            || loading_signal.get_untracked()
        {
            return;
        }
        next.next_page();
        local_pagination.set(next);
        if let Some(cb) = on_load_more {
            cb.run(());
        } else if let Some(cb) = on_page_change {
            cb.run(next.page);
        }
    });

    let total_count = Signal::derive(move || effective_pagination.get().total);
    let selected_count = Signal::derive(move || local_selection.get().count());
    let has_active_filters = Signal::derive(move || !local_filters.get().is_empty());
    let result_messages = StoredValue::new(messages.clone());
    let result_actions = view! {
        <Show when=move || (select_local_results || select_server_results)
            && (total_count.get() > 0 || cursor_pagination.is_some())>
            <button
                type="button"
                class="shrink-0 px-2.5 py-1 rounded border border-border bg-background hover:bg-muted text-xs"
                disabled=move || loading_signal.get()
                on:click=select_results
            >
                {move || {
                    let messages = result_messages.get_value();
                    if let Ok(total) = usize::try_from(total_count.get())
                        && cursor_pagination.is_none()
                    {
                        messages.count("grid.selectResults", total)
                    } else {
                        messages.text("grid.selectFiltered")
                    }
                }}
            </button>
            <Show when=move || { selected_count.get() > 0 }>
                <button
                    type="button"
                    class="shrink-0 px-2.5 py-1 rounded border border-border bg-background hover:bg-muted text-xs"
                    on:click=move |_| {
                        selected_scope.set_value(None);
                        local_selection.update(RowSelection::clear);
                        notify_selection();
                    }
                >{result_messages.get_value().text("grid.clearSelection")}</button>
            </Show>
        </Show>
        <Show when=move || (export_server_results || !local_csv_columns.read().is_empty())
            && (total_count.get() > 0 || cursor_pagination.is_some())>
            <button
                type="button"
                class="shrink-0 px-2.5 py-1 rounded border border-border bg-background hover:bg-muted text-xs"
                disabled=move || loading_signal.get()
                on:click=export_results
            >
                {move || {
                    let key = if selected_count.get() > 0 { "grid.exportSelectionCsv" } else { "grid.exportCsv" };
                    result_messages.get_value().text(key)
                }}
            </button>
        </Show>
        <Show when=move || export_failed.get()>
            <span role="status" class="text-destructive text-xs">
                {result_messages.get_value().text("grid.exportFailed")}
            </span>
        </Show>
    }.into_any();

    view! {
        <leptos::context::Provider value=messages>
        <leptos::context::Provider value=order>
        <leptos::context::Provider value=filter_reset>
        <leptos::context::Provider value=sticky>
        <leptos::context::Provider value=layout_reset>
        <div class="w-full rounded-xl border border-border/80 bg-card shadow-sm flex flex-col overflow-hidden">
            <GridToolbar
                total_count=total_count
                hide_total=cursor_pagination.is_some()
                selected_count=selected_count
                has_active_filters=has_active_filters
                on_clear_filters=handle_clear_filters
                columns=local_columns
                on_toggle_column_visibility=handle_toggle_visibility
                bulk_actions=bulk_actions
                result_actions=result_actions
            />

            <div class=viewport_class node_ref=viewport tabindex="0">
                // `table-fixed` makes the <colgroup> hints authoritative instead of
                // merely advisory: with auto layout a wide cell wins over the hint and
                // resizing a column appears to do nothing.
                <table class=table_class aria-label=table_label>
                    // Column geometry is a presentational hint on <col>: the
                    // `style` attribute it replaces is blocked by the host's
                    // `style-src-attr 'none'` CSP, which silently disabled
                    // widths and resizing in production.
                    <colgroup>
                        {move || {
                            local_columns
                                .get()
                                .into_iter()
                                .filter(|col| col.visible)
                                .map(|col| {
                                    let id = col.id.as_str().to_string();
                                    let width = col.width;
                                    let current = local_widths
                                        .get()
                                        .get_clamped(&id, width.current, width.min, width.max);
                                    leptos::html::col().attr("width", current.to_string())
                                })
                                .collect_view()
                        }}
                    </colgroup>
                    <GridHeader
                        columns=local_columns
                        column_widths=local_widths.into()
                        sort_state=local_sort.into()
                        sort_enabled=sort_enabled
                        filters=local_filters.into()
                        all_selected=all_selected
                        some_selected=some_selected
                        on_toggle_all=handle_toggle_all_select
                        on_sort=handle_sort
                        on_resize=handle_resize
                        on_filter_change=handle_filter_change
                        on_clear_filters=handle_clear_filters
                    />

                    <tbody class="divide-y divide-border/40 bg-background">
                        <For
                            each=move || page_row_ids.get()
                            key=|id: &String| id.clone()
                            children=move |row_id: String| {
                                let item = row_value(visible_rows, row_id.clone());
                                let is_selected = {
                                    let id = row_id.clone();
                                    Signal::derive(move || local_selection.get().is_selected(&id))
                                };
                                view! {
                                    <GridRowView
                                        item=item
                                        row_id=row_id
                                        columns=local_columns
                                        is_selected=is_selected
                                        on_toggle_select=handle_toggle_row_select
                                        on_row_click=on_row_click
                                        cell_renderer=cell_renderer
                                    />
                                }
                            }
                        />

                        {move || {
                            if !page_row_ids.with(Vec::is_empty) {
                                return ().into_any();
                            }
                            let loading = loading_signal.get();
                            view! {
                                <tr>
                                    <td
                                        colspan=visible_colspan
                                        class="py-12 text-center text-sm text-muted-foreground"
                                        aria-live="polite"
                                    >
                                        {if loading {
                                            view! {
                                                <div class="inline-flex items-center gap-2">
                                                    <div
                                                        class="h-4 w-4 animate-spin rounded-full border-2 border-primary border-t-transparent"
                                                        aria-hidden="true"
                                                    />
                                                    <span>{grid_loading.clone()}</span>
                                                </div>
                                            }
                                                .into_any()
                                        } else {
                                            view! { <p>{empty_msg.get_value()}</p> }.into_any()
                                        }}
                                    </td>
                                </tr>
                            }
                                .into_any()
                        }}
                    </tbody>
                </table>
                <For
                    each=move || {
                        let page = effective_pagination.get();
                        (show_pagination && cursor_pagination.is_none()
                            && page.mode == PaginationMode::Infinite && page.has_next)
                            .then_some(if client_side { page.page } else { 0 })
                    }
                    key=|page| *page
                    children=move |_| view! {
                        <div node_ref=scroll_end class="h-1 pointer-events-none" aria-hidden="true"></div>
                    }
                />
            </div>

            {if !show_pagination {
                ().into_any()
            } else if let Some(navigation) = cursor_pagination {
                view! { <GridCursorPaginationBar navigation=navigation /> }.into_any()
            } else {
                view! {
                    <leptos::context::Provider value=GridScrollEnd(scroll_end)>
                    <GridPaginationBar
                        pagination=effective_pagination
                        on_page_change=handle_page_change
                        on_page_size_change=(client_side || on_page_size_change.is_some()).then_some(handle_page_size_change)
                        on_mode_change=handle_mode_change
                        on_load_more=handle_load_more
                        page_size_options=page_size_options
                        allow_infinite_scroll=allow_infinite_scroll
                        show_page_numbers=show_page_numbers
                    />
                    </leptos::context::Provider>
                }.into_any()
            }}
        </div>
        </leptos::context::Provider>
        </leptos::context::Provider>
        </leptos::context::Provider>
        </leptos::context::Provider>
        </leptos::context::Provider>
    }
}

#[cfg(target_arch = "wasm32")]
fn first_visible_row(viewport: &web_sys::Element) -> Option<(usize, web_sys::Element)> {
    use web_sys::wasm_bindgen::JsCast;

    let top = viewport.get_bounding_client_rect().top();
    let top = viewport
        .query_selector(":scope > table > thead")
        .ok()
        .flatten()
        .map_or(top, |head| {
            top.max(head.get_bounding_client_rect().bottom())
        });
    let rows = viewport
        .query_selector_all(":scope > table > tbody > [data-grid-row]")
        .ok()?;
    for index in 0..rows.length() {
        let row = rows.item(index)?.dyn_into::<web_sys::Element>().ok()?;
        if row.get_bounding_client_rect().bottom() > top {
            return Some((index as usize, row));
        }
    }
    None
}

struct VisibleRows<T> {
    ids: Vec<String>,
    by_id: HashMap<String, T>,
}

fn visible_row_values<T, K>(
    rows: impl Fn() -> Vec<T> + Send + Sync + 'static,
    key: impl Fn(&T) -> K + Send + Sync + 'static,
) -> Memo<VisibleRows<T>>
where
    T: Send + Sync + 'static,
    K: std::fmt::Display,
{
    Memo::new_with_compare(
        move |_| {
            let rows = rows();
            let mut ids = Vec::with_capacity(rows.len());
            let mut by_id = HashMap::with_capacity(rows.len());
            for row in rows {
                let id = key(&row).to_string();
                ids.push(id.clone());
                by_id.insert(id, row);
            }
            VisibleRows { ids, by_id }
        },
        |_, _| true,
    )
}

// A mounted keyed row keeps its identity while reading renewed values.
fn row_value<T: Clone + Send + Sync + 'static>(
    rows: Memo<VisibleRows<T>>,
    id: String,
) -> Signal<Option<T>> {
    Signal::derive(move || rows.with(|rows| rows.by_id.get(&id).cloned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_identity_follows_replacement_reorder_and_removal() {
        let owner = Owner::new();
        owner.with(|| {
            let rows = RwSignal::new(vec![(1, "available"), (2, "issued")]);
            let visible = visible_row_values(move || rows.get(), |row| row.0);
            let first = row_value(visible, "1".into());
            assert_eq!(first.get(), Some((1, "available")));

            rows.set(vec![(2, "issued"), (1, "issued")]);
            assert_eq!(visible.with(|rows| rows.ids.clone()), ["2", "1"]);
            assert_eq!(first.get(), Some((1, "issued")));

            rows.set(vec![(2, "issued")]);
            assert_eq!(first.get(), None);
        });
        owner.cleanup();
    }
}

use std::collections::HashMap;

use leptos::prelude::*;

use crate::{
    column_order::ColumnOrder,
    header::GridHeader,
    pagination::{GridCursorPagination, GridCursorPaginationBar, GridPaginationBar},
    row::GridRowView,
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
    let order = ColumnOrder::new(definitions);
    let local_columns = order.columns;
    let local_widths = column_widths.unwrap_or_else(|| RwSignal::new(ColumnWidths::new()));
    let local_filters = filters.unwrap_or_else(|| RwSignal::new(ColumnFilters::new()));
    let local_sort = sort_state.unwrap_or_else(|| RwSignal::new(SortState::default()));
    let local_selection = selection.unwrap_or_else(|| RwSignal::new(RowSelection::new()));
    let local_pagination = pagination.unwrap_or_else(|| RwSignal::new(GridPagination::default()));

    let empty_msg = StoredValue::new(empty_message.unwrap_or_else(|| messages.text("grid.empty")));
    let table_label = aria_label.unwrap_or_else(|| messages.text("grid.name"));
    let loading_signal = is_loading.unwrap_or_else(|| Signal::derive(|| false));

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
        if !client_side {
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
        if allow_infinite_scroll {
            local_pagination.update(|pagination| pagination.set_mode(mode));
        }
    });

    let handle_load_more = Callback::new(move |_| {
        if !allow_infinite_scroll || !effective_pagination.get_untracked().has_next {
            return;
        }
        let mut next = effective_pagination.get_untracked().page.saturating_add(1);
        local_pagination.update(|pagination| {
            next = pagination.go_to_page(next);
        });
        if let Some(cb) = on_load_more {
            cb.run(());
        } else if let Some(cb) = on_page_change {
            cb.run(next);
        }
    });

    let total_count = Signal::derive(move || effective_pagination.get().total);
    let selected_count = Signal::derive(move || local_selection.get().count());
    let has_active_filters = Signal::derive(move || !local_filters.get().is_empty());

    view! {
        <leptos::context::Provider value=messages>
        <leptos::context::Provider value=order>
        <div class="w-full rounded-xl border border-border/80 bg-card shadow-sm flex flex-col overflow-hidden">
            <GridToolbar
                total_count=total_count
                hide_total=cursor_pagination.is_some()
                selected_count=selected_count
                has_active_filters=has_active_filters
                on_clear_filters=handle_clear_filters
                columns=local_columns.into()
                on_toggle_column_visibility=handle_toggle_visibility
                bulk_actions=bulk_actions
            />

            <div class="w-full overflow-x-auto relative">
                // `table-fixed` makes the <colgroup> hints authoritative instead of
                // merely advisory: with auto layout a wide cell wins over the hint and
                // resizing a column appears to do nothing.
                <table class="w-full table-fixed border-collapse text-left" aria-label=table_label>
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
                        columns=local_columns.into()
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
                                        columns=local_columns.into()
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
            </div>

            {if let Some(navigation) = cursor_pagination {
                view! { <GridCursorPaginationBar navigation=navigation /> }.into_any()
            } else {
                view! {
                    <GridPaginationBar
                        pagination=effective_pagination
                        on_page_change=handle_page_change
                        on_page_size_change=handle_page_size_change
                        on_mode_change=handle_mode_change
                        on_load_more=handle_load_more
                        page_size_options=page_size_options
                        allow_infinite_scroll=allow_infinite_scroll
                    />
                }.into_any()
            }}
        </div>
        </leptos::context::Provider>
        </leptos::context::Provider>
    }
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

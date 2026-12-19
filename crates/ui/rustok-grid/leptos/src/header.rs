use leptos::prelude::*;

use crate::{
    column_order::{ColumnOrder, column_handle},
    filter_inputs::GridFilterCell,
    resize_handle::ColumnResizeHandle,
    sticky::{StickyColumns, column_position},
};
use rustok_grid::{
    ColumnAlign, ColumnFilters, ColumnWidths, FilterValue, GridColumnDef, SortDirection, SortState,
    has_filter_row,
};

/// Table header: one row of column titles (sort + resize) and, when at least
/// one visible column declares a filter, a Magento-style filter row.
#[component]
pub fn GridHeader(
    /// Reactive column set — visibility is toggled from the toolbar.
    columns: Signal<Vec<GridColumnDef>>,
    column_widths: Signal<ColumnWidths>,
    sort_state: Signal<SortState>,
    /// Whether this grid can actually reorder rows; when it cannot, headers
    /// render as plain labels instead of buttons that do nothing.
    sort_enabled: Signal<bool>,
    filters: Signal<ColumnFilters>,
    all_selected: Signal<bool>,
    /// Some — but not all — rows of the current page are selected.
    some_selected: Signal<bool>,
    on_toggle_all: Callback<bool>,
    on_sort: Callback<String>,
    on_resize: Callback<(String, u32)>,
    on_filter_change: Callback<(String, FilterValue)>,
    on_clear_filters: Callback<()>,
) -> impl IntoView {
    let messages = StoredValue::new(use_context::<rustok_grid::GridMessages>().unwrap_or_default());
    let order = use_context::<Option<ColumnOrder>>().flatten();
    let sticky = use_context::<StoredValue<StickyColumns>>();
    let sticky_header = sticky.is_some_and(|sticky| sticky.with_value(|columns| columns.header));
    let header_class = if sticky_header {
        "sticky top-0 z-20 bg-background text-muted-foreground text-xs font-medium border-b border-border select-none"
    } else {
        "bg-muted/50 text-muted-foreground text-xs font-medium border-b border-border select-none"
    };
    let visible = move || columns.get().into_iter().filter(|column| column.visible);
    view! {
        <thead class=header_class>
            // Row 1: column titles + sort + resize handles
            <tr>
                <For
                    each=move || visible().map(move |col| (col, sort_enabled.get()))
                    key=|(col, enabled)| (col.id.clone(), *enabled)
                    children=move |(col, enabled)| {
                            let id = col.id.as_str().to_string();
                            let target_id = id.clone();
                            let is_checkbox = col.is_checkbox();
                            let sortable = col.sortable && !is_checkbox && enabled;
                            let title = col.title.clone();
                            let width = col.width;
                            let resizable = col.resizable && width.is_flexible();

                            let current_width = {
                                let id = id.clone();
                                Signal::derive(move || {
                                    column_widths
                                        .get()
                                        .get_clamped(&id, width.current, width.min, width.max)
                                })
                            };

                            let sort_dir = {
                                let id = id.clone();
                                move || sort_state.get().is_sorted_by(&id)
                            };
                            let aria_sort = {
                                let id = id.clone();
                                move || sortable.then(|| sort_state.get().aria_sort_for(&id).to_string())
                            };

                            let align_class = match col.align {
                                ColumnAlign::Left => "text-left justify-start",
                                ColumnAlign::Center => "text-center justify-center",
                                ColumnAlign::Right => "text-right justify-end",
                            };

                            let sort_id = id.clone();
                            let sort_label = title.clone();
                            let position = column_position(sticky, &id);
                            let positioning_class = if position.is_empty() {
                                "relative".to_string()
                            } else {
                                format!("{position} z-10 bg-background data-[drop-target]:bg-accent")
                            };

                            view! {
                                <th
                                    scope="col"
                                    class=format!("{positioning_class} px-3 py-2.5 font-semibold text-foreground/80 tracking-wide border-r border-border/40 last:border-r-0 group/th data-[drop-target]:bg-primary/15")
                                    data-drop-target=move || order.is_some_and(|order| {
                                        order.target.with(|target| target.as_ref() == Some(&target_id))
                                    }).then_some("")
                                    aria-sort=aria_sort
                                >
                                    <div class=format!("flex items-center gap-1 {align_class}")>
                                        {order.map(|order| column_handle(order, &col, &messages.get_value()))}
                                        {if is_checkbox {
                                            view! {
                                                <input
                                                    type="checkbox"
                                                    aria-label=messages.get_value().text("grid.selectPage")
                                                    prop:checked=move || all_selected.get()
                                                    prop:indeterminate=move || some_selected.get()
                                                    on:change=move |ev| on_toggle_all.run(event_target_checked(&ev))
                                                    class="rounded border-border text-primary focus:ring-primary/30 h-4 w-4 cursor-pointer"
                                                />
                                            }
                                                .into_any()
                                        } else if sortable {
                                            view! {
                                                // A real <button>: focusable, Enter/Space activated,
                                                // announced as a control by screen readers.
                                                <button
                                                    type="button"
                                                    class="cursor-pointer hover:text-foreground flex items-center gap-1 transition-colors focus:outline-none focus-visible:ring-1 focus-visible:ring-primary/50 rounded"
                                                    title=messages.get_value().column_label("grid.sortColumn", &sort_label)
                                                    on:click=move |_| on_sort.run(sort_id.clone())
                                                >
                                                    <span>{title.clone()}</span>
                                                    <span
                                                        class="inline-flex text-[10px] text-muted-foreground/70"
                                                        aria-hidden="true"
                                                    >
                                                        {move || match sort_dir() {
                                                            Some(SortDirection::Asc) => "▲",
                                                            Some(SortDirection::Desc) => "▼",
                                                            None => "⇅",
                                                        }}
                                                    </span>
                                                </button>
                                            }
                                                .into_any()
                                        } else {
                                            view! {
                                                <div class="flex items-center gap-1">
                                                    <span>{title.clone()}</span>
                                                </div>
                                            }
                                                .into_any()
                                        }}
                                    </div>

                                    {if resizable {
                                        view! {
                                            <ColumnResizeHandle
                                                column_id=id
                                                column_title=title
                                                current_width=current_width
                                                min_width=width.min
                                                max_width=width.max
                                                on_resize=on_resize
                                            />
                                        }
                                            .into_any()
                                    } else {
                                        ().into_any()
                                    }}
                                </th>
                            }
                    }
                />
            </tr>

            // Row 2: filter row — only rendered when a visible column actually
            // provides a filter control.
            <Show when=move || columns.with(|cols| has_filter_row(cols))>
                    <tr class="bg-muted/30 border-t border-border/40">
                        <For
                            each=visible
                            key=|col| col.id.clone()
                            children=move |col| {
                                let id = col.id.as_str().to_string();
                                let position = column_position(sticky, &id);
                                let pin = if position.is_empty() { "" } else { "z-10 bg-background" };
                                let is_checkbox = col.is_checkbox();
                                let has_filter = col.has_filter();
                                let filter_type = col.filter_type.clone();
                                let filter_value = {
                                    let id = id.clone();
                                    Signal::derive(move || filters.get().get(&id).cloned())
                                };

                                view! {
                                    <td class=format!("{position} {pin} px-2 py-1.5 border-r border-border/40 last:border-r-0 align-middle")>
                                        {if is_checkbox {
                                            view! {
                                                <button
                                                    type="button"
                                                    title=messages.get_value().text("grid.filters")
                                                    aria-label=messages.get_value().text("grid.filters")
                                                    on:click=move |_| on_clear_filters.run(())
                                                    class="text-[10px] text-muted-foreground hover:text-foreground px-1 py-0.5 rounded hover:bg-muted font-medium transition-colors"
                                                >
                                                    "✕"
                                                </button>
                                            }
                                                .into_any()
                                        } else {
                                            match filter_type.filter(|_| has_filter) {
                                                Some(filter_type) => {
                                                    view! {
                                                        <GridFilterCell
                                                            column_id=id
                                                            column_title=col.title.clone()
                                                            filter_type=filter_type
                                                            current_value=filter_value
                                                            on_change=on_filter_change
                                                        />
                                                    }
                                                        .into_any()
                                                }
                                                None => view! { <div class="h-6"></div> }.into_any(),
                                            }
                                        }}
                                    </td>
                                }
                            }
                        />
                    </tr>
            </Show>
        </thead>
    }
}

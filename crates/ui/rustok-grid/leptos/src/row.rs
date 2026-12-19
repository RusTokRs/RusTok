use leptos::prelude::*;

use crate::sticky::{StickyColumns, column_position};
use rustok_grid::{ColumnAlign, GridColumnDef};

/// A single data row. Cells are rendered reactively from the column signal so
/// toggling column visibility or resizing does not rebuild the whole table.
#[component]
pub fn GridRow<T: Send + Sync + Clone + 'static>(
    item: T,
    row_id: String,
    columns: Signal<Vec<GridColumnDef>>,
    is_selected: Signal<bool>,
    on_toggle_select: Callback<String>,
    on_row_click: Option<Callback<T>>,
    cell_renderer: Callback<(T, String), AnyView>,
) -> impl IntoView {
    let item = StoredValue::new(item);
    view! {
        <GridRowView
            item=Signal::derive(move || Some(item.get_value()))
            row_id=row_id
            columns=columns
            is_selected=is_selected
            on_toggle_select=on_toggle_select
            on_row_click=on_row_click
            cell_renderer=cell_renderer
        />
    }
}

#[component]
pub(crate) fn GridRowView<T: Send + Sync + Clone + 'static>(
    item: Signal<Option<T>>,
    row_id: String,
    columns: Signal<Vec<GridColumnDef>>,
    is_selected: Signal<bool>,
    on_toggle_select: Callback<String>,
    on_row_click: Option<Callback<T>>,
    cell_renderer: Callback<(T, String), AnyView>,
) -> impl IntoView {
    let messages = StoredValue::new(use_context::<rustok_grid::GridMessages>().unwrap_or_default());
    let sticky = use_context::<StoredValue<StickyColumns>>();
    let row_id = StoredValue::new(row_id);
    let clickable = on_row_click.is_some();

    view! {
        <tr
            data-grid-row=""
            class=move || {
                let base = "group border-b border-border/60 hover:bg-muted/40 transition-colors text-sm text-foreground";
                if is_selected.get() { format!("{base} bg-primary/5") } else { base.to_string() }
            }
            data-selected=move || if is_selected.get() { "true" } else { "false" }
        >
            <For
                each=move || columns.get().into_iter().filter(|col| col.visible)
                key=|col| col.id.clone()
                children=move |col| {
                        let col_id = col.id.as_str().to_string();
                        let position = column_position(sticky, &col_id);
                        let pin = if position.is_empty() {
                            ""
                        } else {
                            "z-10 bg-background group-hover:bg-muted group-data-[selected=true]:bg-muted"
                        };
                        let is_checkbox = col.is_checkbox();
                        let align_class = match col.align {
                            ColumnAlign::Left => "text-left",
                            ColumnAlign::Center => "text-center",
                            ColumnAlign::Right => "text-right",
                        };
                        let cell = if is_checkbox {
                            view! {
                                <input
                                    type="checkbox"
                                    aria-label=messages.get_value().text("grid.selectRow")
                                    prop:checked=move || is_selected.get()
                                    on:click=move |ev| ev.stop_propagation()
                                    on:change=move |_| on_toggle_select.run(row_id.get_value())
                                    class="rounded border-border text-primary focus:ring-primary/30 h-4 w-4 cursor-pointer"
                                />
                            }
                                .into_any()
                        } else {
                            let col_id = StoredValue::new(col_id);
                            (move || item.get().map(|value| cell_renderer.run((value, col_id.get_value()))))
                                .into_any()
                        };

                        let interactive = clickable && !is_checkbox;

                        view! {
                            <td
                                class=format!(
                                    "{position} {pin} px-3 py-2.5 border-r border-border/30 last:border-r-0 align-middle {align_class}{}",
                                    if interactive { " cursor-pointer" } else { "" },
                                )
                                on:click=move |_| {
                                    if interactive
                                        && let Some(on_click) = on_row_click
                                        && let Some(value) = item.get_untracked()
                                    {
                                        on_click.run(value);
                                    }
                                }
                            >
                                {cell}
                            </td>
                        }
                }
            />
        </tr>
    }
}

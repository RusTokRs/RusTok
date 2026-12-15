use leptos::prelude::*;
#[cfg(target_arch = "wasm32")]
use rustok_grid::{ColumnId, GridLayout, movable_column_ids};
use rustok_grid::{ColumnWidths, GridColumnDef, grid_layout_storage_key};

use crate::column_order::ColumnOrder;

#[derive(Clone, Copy)]
pub(crate) struct LayoutReset {
    pub changed: Signal<bool>,
    pub reset: Callback<()>,
}

pub(crate) fn grid_layout(
    key: Option<&str>,
    definitions: RwSignal<Vec<GridColumnDef>>,
    widths: RwSignal<ColumnWidths>,
    order: Option<ColumnOrder>,
) -> Option<LayoutReset> {
    let key = key.and_then(grid_layout_storage_key)?;
    let original_definitions = StoredValue::new(definitions.get_untracked());
    let original_widths = StoredValue::new(widths.get_untracked());

    #[cfg(target_arch = "wasm32")]
    persist_layout(key, definitions, widths, order);
    #[cfg(not(target_arch = "wasm32"))]
    drop(key);

    Some(LayoutReset {
        changed: Signal::derive(move || {
            order.is_some_and(|order| order.changed.get())
                || definitions
                    .with(|current| original_definitions.with_value(|original| current != original))
                || widths.with(|current| original_widths.with_value(|original| current != original))
        }),
        reset: Callback::new(move |()| {
            if let Some(order) = order {
                order.reset();
            }
            definitions.set(original_definitions.get_value());
            widths.set(original_widths.get_value());
        }),
    })
}

#[cfg(target_arch = "wasm32")]
fn persist_layout(
    key: String,
    definitions: RwSignal<Vec<GridColumnDef>>,
    widths: RwSignal<ColumnWidths>,
    order: Option<ColumnOrder>,
) {
    Effect::new(move |previous: Option<GridLayout>| {
        // Hydrate against the declared layout and restore the browser value
        // once afterwards. The first effect never writes a default layout.
        if previous.is_none()
            && let Ok(Some(storage)) = window().local_storage()
            && let Ok(Some(json)) = storage.get_item(&key)
            && let Ok(saved) = serde_json::from_str::<GridLayout>(&json)
        {
            restore_layout(saved, definitions, widths, order);
        }

        let columns = order.map_or_else(|| definitions.get(), |order| order.columns.get());
        let next = GridLayout {
            order: columns
                .iter()
                .map(|column| column.id.as_str().to_owned())
                .collect(),
            hidden: columns
                .iter()
                .filter(|column| !column.visible)
                .map(|column| column.id.as_str().to_owned())
                .collect(),
            widths: widths.with(|widths| {
                columns
                    .iter()
                    .filter_map(|column| {
                        let id = column.id.as_str();
                        widths.get_stored(id).map(|_| {
                            let width = column.width;
                            (
                                id.to_owned(),
                                widths.get_clamped(id, width.current, width.min, width.max),
                            )
                        })
                    })
                    .collect()
            }),
        };
        if previous.as_ref().is_some_and(|previous| previous != &next)
            && let Ok(Some(storage)) = window().local_storage()
            && let Ok(json) = serde_json::to_string(&next)
            && storage.set_item(&key, &json).is_err()
        {
            leptos::logging::warn!("Unable to save grid layout in browser storage");
        }
        next
    });
}

#[cfg(target_arch = "wasm32")]
fn restore_layout(
    saved: GridLayout,
    definitions: RwSignal<Vec<GridColumnDef>>,
    widths: RwSignal<ColumnWidths>,
    order: Option<ColumnOrder>,
) {
    use std::collections::HashSet;

    let mut columns = definitions.get_untracked();
    // Compute structural positions independently of saved visibility.
    let mut visible = columns.clone();
    for column in &mut visible {
        column.visible = true;
    }
    let movable: HashSet<_> = movable_column_ids(&visible).into_iter().collect();
    let mut ordered_ids = HashSet::new();
    let saved_order: Vec<_> = saved
        .order
        .into_iter()
        .map(ColumnId::from)
        .filter(|id| movable.contains(id) && ordered_ids.insert(id.clone()))
        .collect();
    let hidden: HashSet<_> = saved.hidden.into_iter().map(ColumnId::from).collect();
    let mut restored_widths = widths.get_untracked();
    for column in &mut columns {
        if movable.contains(&column.id)
            && (ordered_ids.contains(&column.id) || hidden.contains(&column.id))
        {
            column.visible = !hidden.contains(&column.id);
        }
        let id = column.id.as_str();
        let width = column.width;
        if column.resizable
            && width.is_flexible()
            && let Some(&saved_width) = saved.widths.get(id)
        {
            restored_widths.set_clamped(id, saved_width, width.min, width.max);
        }
    }
    restored_widths.prune_to(columns.iter().map(|column| column.id.as_str()));
    if let Some(order) = order {
        // A new column stays in its declared slot. Known columns can fill the
        // remaining slots in saved order after old IDs have been removed.
        let mut saved_order = saved_order.into_iter();
        let mut projected = Vec::with_capacity(columns.len());
        for column in &columns {
            let id = if ordered_ids.contains(&column.id) {
                saved_order.next().unwrap_or_else(|| column.id.clone())
            } else {
                column.id.clone()
            };
            projected.push(id);
        }
        order.restore(projected);
    }
    definitions.set(columns);
    widths.set(restored_widths);
}

use leptos::prelude::*;
use rustok_grid::{
    ColumnId, GridColumnDef, GridMessages, apply_column_order, movable_column_ids, move_column,
};
use rustok_ui_leptos::{Icon, IconName};
use web_sys::{KeyboardEvent, PointerEvent};

/// Per-grid bindings. Keep visibility on the original definitions so reset only clears the order.
#[derive(Clone, Copy)]
pub(crate) struct ColumnOrder {
    pub columns: Memo<Vec<GridColumnDef>>,
    pub changed: Memo<bool>,
    order: RwSignal<Vec<ColumnId>>,
    movable: Memo<Vec<ColumnId>>,
    pointer: RwSignal<Option<i32>>,
    pub target: RwSignal<Option<String>>,
}

impl ColumnOrder {
    pub fn new(definitions: RwSignal<Vec<GridColumnDef>>) -> Self {
        let order = RwSignal::new(Vec::<ColumnId>::new());
        let columns = Memo::new(move |_| {
            definitions.with(|defs| order.with(|ids| apply_column_order(defs, ids)))
        });
        let changed =
            Memo::new(move |_| definitions.with(|defs| columns.with(|cols| defs != cols)));
        let movable = Memo::new(move |_| columns.with(|cols| movable_column_ids(cols)));
        Self {
            columns,
            changed,
            order,
            movable,
            pointer: RwSignal::new(None),
            target: RwSignal::new(None),
        }
    }

    pub fn reset(self) {
        self.cancel();
        self.order.set(Vec::new());
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn restore(self, order: Vec<ColumnId>) {
        self.order.set(order);
    }

    pub fn cancel(self) {
        self.pointer.set(None);
        self.target.set(None);
    }

    fn move_to(self, source: &str, target: &str) {
        if let Some(ids) = self
            .columns
            .with_untracked(|cols| move_column(cols, source, target))
        {
            self.order.set(ids);
        }
    }
}

// Pointer capture keeps the source handle receiving events. Hit-test the actual header
// under the pointer and accept only a destination in this same header row.
fn drop_target(handle: &web_sys::Element, event: &PointerEvent) -> Option<String> {
    let row = handle.closest("tr").ok()??;
    let cell = handle
        .owner_document()?
        .element_from_point(event.client_x() as f32, event.client_y() as f32)?
        .closest("th")
        .ok()??;
    if cell.parent_element()? != row {
        return None;
    }
    cell.query_selector("[data-column-handle]")
        .ok()??
        .get_attribute("data-column-handle")
}

pub(crate) fn column_handle(
    order: ColumnOrder,
    column: &GridColumnDef,
    messages: &GridMessages,
) -> impl IntoView + use<> {
    let id = StoredValue::new(column.id.clone());
    let handle = NodeRef::<leptos::html::Span>::new();
    let title = if column.title.trim().is_empty() {
        column.id.as_str()
    } else {
        &column.title
    };
    let label = messages.column_label("grid.moveColumn", title);
    let position = move || {
        order.movable.with(|ids| {
            ids.iter()
                .position(|value| *value == id.get_value())
                .map(|index| index + 1)
        })
    };
    let on_key = move |event: KeyboardEvent| {
        if event.key() == "Escape" {
            order.cancel();
            return;
        }
        let ids = order.movable.get_untracked();
        let Some(index) = ids.iter().position(|value| *value == id.get_value()) else {
            return;
        };
        let target = match event.key().as_str() {
            "ArrowLeft" | "ArrowDown" => ids.get(index.saturating_sub(1)),
            "ArrowRight" | "ArrowUp" => ids.get(index + 1),
            "Home" => ids.first(),
            "End" => ids.last(),
            _ => return,
        };
        event.prevent_default();
        event.stop_propagation();
        if let Some(target) = target {
            order.cancel();
            order.move_to(&id.get_value(), target);
            // Moving an existing DOM node can clear focus in the browser.
            request_animation_frame(move || {
                if let Some(handle) = handle.get_untracked()
                    && handle.focus().is_err()
                {
                    leptos::logging::warn!("Could not restore column handle focus");
                }
            });
        }
    };
    let on_down = move |event: PointerEvent| {
        if !event.is_primary() || event.button() != 0 || order.pointer.get_untracked().is_some() {
            return;
        }
        if let Some(node) = handle.get_untracked()
            && node.set_pointer_capture(event.pointer_id()).is_ok()
            && node.has_pointer_capture(event.pointer_id())
        {
            order.pointer.set(Some(event.pointer_id()));
        }
    };
    let destination = move |event: &PointerEvent| {
        handle
            .get_untracked()
            .and_then(|node| drop_target(&node, event))
            .filter(|target| id.with_value(|source| source.as_str() != target))
    };
    view! {
        <Show when=move || { order.movable.with(Vec::len) > 1 && position().is_some() }>
            <span
                node_ref=handle
                role="slider" tabindex="0"
                aria-label=label.clone() title=label.clone()
                aria-valuemin="1" aria-valuemax=move || order.movable.with(Vec::len)
                aria-valuenow=position
                data-column-handle=id.get_value().into_string()
                class="-ml-2 inline-flex size-6 shrink-0 touch-none cursor-grab items-center justify-center rounded text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-primary active:cursor-grabbing"
                on:keydown=on_key
                on:pointerdown=on_down
                on:pointermove=move |event: PointerEvent| {
                    if order.pointer.get_untracked() == Some(event.pointer_id()) {
                        order.target.set(destination(&event));
                    }
                }
                on:pointerup=move |event: PointerEvent| {
                    if order.pointer.get_untracked() == Some(event.pointer_id()) {
                        order.cancel();
                        if let Some(target) = destination(&event) {
                            order.move_to(&id.get_value(), &target);
                        }
                    }
                }
                on:pointercancel=move |event: PointerEvent| {
                    if order.pointer.get_untracked() == Some(event.pointer_id()) {
                        order.cancel();
                    }
                }
                on:lostpointercapture=move |event: PointerEvent| {
                    if order.pointer.get_untracked() == Some(event.pointer_id()) {
                        order.cancel();
                    }
                }
            >
                <Icon name=IconName::GripVertical size=16 />
            </span>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_uses_current_visibility_and_is_local_to_one_grid() {
        let owner = Owner::new();
        owner.with(|| {
            let definitions = RwSignal::new(vec![
                GridColumnDef::new("name", "Name"),
                GridColumnDef::new("code", "Code"),
                GridColumnDef::new("status", "Status"),
            ]);
            let order = ColumnOrder::new(definitions);
            let other = ColumnOrder::new(definitions);
            order.move_to("name", "status");
            assert!(order.changed.get_untracked());
            assert_eq!(order.movable.get_untracked(), ["code", "status", "name"]);
            assert!(!other.changed.get_untracked());
            definitions.update(|cols| cols[1].visible = false);
            order.reset();
            assert_eq!(order.movable.get_untracked(), ["name", "status"]);
            assert_eq!(order.columns.get_untracked(), definitions.get_untracked());
            assert!(!order.changed.get_untracked());
        });
        owner.cleanup();
    }
}

use leptos::ev::KeyboardEvent;
use leptos::prelude::*;
use web_sys::PointerEvent;

use rustok_grid::{KEYBOARD_RESIZE_STEP, calculate_resized_width, step_resized_width};

/// Drag handle on a column edge.
///
/// Implements the WAI-ARIA *window splitter* pattern: it is focusable, exposes
/// `role="separator"` with `aria-valuenow`, and can be resized with the arrow
/// keys (Home/End jump to the bounds) — not only with a pointer.
#[component]
pub fn ColumnResizeHandle(
    column_id: String,
    /// Column title, used to build an accessible name for the handle.
    #[prop(optional)]
    column_title: Option<String>,
    current_width: Signal<u32>,
    min_width: u32,
    max_width: u32,
    on_resize: Callback<(String, u32)>,
) -> impl IntoView {
    let column_id = StoredValue::new(column_id);
    let handle = NodeRef::<leptos::html::Div>::new();
    let (pointer, set_pointer) = signal(None::<i32>);
    let (start_x, set_start_x) = signal(0.0_f64);
    let (initial_width, set_initial_width) = signal(current_width.get_untracked());

    let messages = use_context::<rustok_grid::GridMessages>().unwrap_or_default();
    let label = match column_title {
        Some(title) if !title.trim().is_empty() => {
            messages.column_label("grid.resizeColumn", title.as_str())
        }
        _ => messages.text("grid.resize"),
    };

    let apply = move |width: u32| {
        on_resize.run((column_id.get_value(), width));
    };

    let on_pointer_down = move |ev: PointerEvent| {
        // Only the primary button starts a drag; keep text selection and
        // native drag behaviour out of the way.
        if !ev.is_primary() || ev.button() != 0 || pointer.get_untracked().is_some() {
            return;
        }
        ev.stop_propagation();
        ev.prevent_default();
        // Pointer capture keeps move/up events coming to this element even when
        // the cursor leaves it mid-drag. A drag without the capture would lose
        // its `pointerup` as soon as the button is released elsewhere and stay
        // active, so it is not started; the keyboard path stays available.
        let captured = handle.get_untracked().is_some_and(|element| {
            element.set_pointer_capture(ev.pointer_id()).is_ok()
                && element.has_pointer_capture(ev.pointer_id())
        });
        if !captured {
            return;
        }
        set_start_x.set(ev.client_x() as f64);
        set_initial_width.set(current_width.get_untracked());
        set_pointer.set(Some(ev.pointer_id()));
    };

    let on_pointer_move = move |ev: PointerEvent| {
        if pointer.get_untracked() != Some(ev.pointer_id()) {
            return;
        }
        ev.prevent_default();
        let delta = ev.client_x() as f64 - start_x.get_untracked();
        apply(calculate_resized_width(
            initial_width.get_untracked(),
            delta,
            min_width,
            max_width,
        ));
    };

    let finish_drag = move |ev: PointerEvent| {
        if pointer.get_untracked() == Some(ev.pointer_id()) {
            set_pointer.set(None);
        }
    };

    let on_key_down = move |ev: KeyboardEvent| {
        let width = current_width.get_untracked();
        let next = match ev.key().as_str() {
            "ArrowLeft" => step_resized_width(width, -KEYBOARD_RESIZE_STEP, min_width, max_width),
            "ArrowRight" => step_resized_width(width, KEYBOARD_RESIZE_STEP, min_width, max_width),
            "Home" => min_width.min(max_width),
            "End" => min_width.max(max_width),
            _ => return,
        };
        ev.prevent_default();
        ev.stop_propagation();
        if next != width {
            apply(next);
        }
    };

    view! {
        <div
            node_ref=handle
            role="separator"
            aria-orientation="vertical"
            tabindex="0"
            aria-label=label
            aria-valuemin=min_width.min(max_width)
            aria-valuemax=min_width.max(max_width)
            aria-valuenow=move || current_width.get()
            class=move || {
                let base = "absolute right-0 top-0 bottom-0 w-2 cursor-col-resize select-none touch-none z-10 transition-colors flex justify-center items-center group focus:outline-none focus-visible:ring-1 focus-visible:ring-primary";
                if pointer.get().is_some() {
                    format!("{base} bg-primary/40")
                } else {
                    format!("{base} hover:bg-primary/20")
                }
            }
            on:pointerdown=on_pointer_down
            on:pointermove=on_pointer_move
            on:pointerup=finish_drag
            on:pointercancel=finish_drag
            on:lostpointercapture=finish_drag
            on:keydown=on_key_down
            on:click=move |ev| ev.stop_propagation()
        >
            <div class=move || {
                if pointer.get().is_some() {
                    "w-0.5 h-full bg-primary"
                } else {
                    "w-0.5 h-3 bg-border group-hover:bg-primary group-hover:h-full transition-all"
                }
            } />
        </div>
    }
}

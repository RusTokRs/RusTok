//! Browser-only guard for unsaved work in the starter editor and recovery form.

use leptos::leptos_dom::helpers::window_event_listener;
use leptos::prelude::*;
use web_sys::BeforeUnloadEvent;

pub(crate) fn warn_before_unload(dirty: Signal<bool>) {
    Effect::new(move |_| {
        // Only a dirty workspace should install a handler. In particular,
        // clean admin pages must remain eligible for the back/forward cache.
        if !dirty.get() {
            return;
        }

        let listener = window_event_listener(
            leptos::ev::Custom::<BeforeUnloadEvent>::new("beforeunload"),
            move |event| {
                // Check the latest state even if the reactive cleanup has
                // not run yet or the workspace has already been disposed.
                if dirty.try_get_untracked() == Some(true) {
                    event.prevent_default();
                    event.set_return_value(" ");
                }
            },
        );
        on_cleanup(move || listener.remove());
    });
}

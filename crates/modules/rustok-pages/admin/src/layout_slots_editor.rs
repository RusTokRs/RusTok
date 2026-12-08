use leptos::prelude::*;
use rustok_ui_core::UiRouteContext;

use crate::core::{LayoutMove, LayoutSlot, LayoutSlots};
use crate::i18n::t;
use crate::model::SiteSymbolSummary;

pub(crate) type LayoutSymbolCatalog = Option<Result<Vec<SiteSymbolSummary>, String>>;

#[component]
pub(crate) fn LayoutSlotsEditor(
    slots: RwSignal<LayoutSlots>,
    catalog: Signal<LayoutSymbolCatalog>,
    busy: RwSignal<bool>,
) -> impl IntoView {
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let title = |key, fallback| t(locale.as_deref(), key, fallback);
    let unavailable = title(
        "pages.layoutEditor.catalogUnavailable",
        "The symbol catalog could not be loaded. Saving is disabled.",
    );
    let loading = title("pages.layoutEditor.catalogLoading", "Loading symbols…");
    let missing = title(
        "pages.layoutEditor.missing",
        "Remove unavailable symbols or restore them in this locale before saving.",
    );
    let content_slot = title("pages.layoutEditor.content", "Page content (fixed)");
    let header = title("pages.layoutEditor.header", "Header");
    let footer = title("pages.layoutEditor.footer", "Footer");
    view! {
        <div class="space-y-3" data-pages-layout-slots-editor="true">
            {move || match catalog.get() {
                None => view! { <p role="status">{loading.clone()}</p> }.into_any(),
                Some(Err(_)) => view! { <p role="alert">{unavailable.clone()}</p> }.into_any(),
                Some(Ok(symbols)) => {
                    let available: Vec<_> = symbols.iter().map(|symbol| symbol.symbol_id.as_str()).collect();
                    (!slots.get().all_symbols_present(&available))
                        .then(|| view! { <p role="alert">{missing.clone()}</p> })
                        .into_any()
                }
            }}
            <SlotEditor position=LayoutSlot::Header title=header slots catalog busy />
            <div class="rounded-lg border border-dashed border-border bg-muted/40 p-3 text-center text-xs text-muted-foreground">
                {content_slot}
            </div>
            <SlotEditor position=LayoutSlot::Footer title=footer slots catalog busy />
        </div>
    }
}

#[component]
fn SlotEditor(
    position: LayoutSlot,
    title: String,
    slots: RwSignal<LayoutSlots>,
    catalog: Signal<LayoutSymbolCatalog>,
    busy: RwSignal<bool>,
) -> impl IntoView {
    let selected = RwSignal::new(String::new());
    let locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let label = |key, fallback| t(locale.as_deref(), key, fallback);
    let choose = StoredValue::new(label("pages.layoutEditor.choose", "Choose a symbol"));
    let add = label("pages.layoutEditor.add", "Add");
    let empty = label("pages.layoutEditor.empty", "No symbols in this section.");
    let up = StoredValue::new(label("pages.layoutEditor.up", "Move up"));
    let down = StoredValue::new(label("pages.layoutEditor.down", "Move down"));
    let remove = StoredValue::new(label("pages.layoutEditor.remove", "Remove"));
    let unavailable = StoredValue::new(label(
        "pages.layoutEditor.notInCatalog",
        "Unavailable in this locale",
    ));

    let can_add = move || {
        let id = selected.get();
        !busy.get()
            && !slots.get().contains(&id)
            && catalog.get().is_some_and(|result| {
                result.is_ok_and(|symbols| symbols.iter().any(|symbol| symbol.symbol_id == id))
            })
    };

    view! {
        <fieldset class="space-y-2 rounded-lg border border-border p-3" disabled=move || busy.get()>
            <legend class="px-1 text-xs font-medium">{title}</legend>
            {move || {
                let draft = slots.get();
                let ids = draft.ids(position);
                let catalog = catalog.get().and_then(Result::ok);
                if ids.is_empty() {
                    return view! { <p class="text-xs text-muted-foreground">{empty.clone()}</p> }.into_any();
                }
                let rows = ids.iter().enumerate().map(|(index, id)| {
                    let label = catalog.as_ref().and_then(|symbols| {
                        symbols.iter().find(|symbol| &symbol.symbol_id == id)
                            .map(|symbol| symbol.name.clone().unwrap_or_else(|| id.clone()))
                    });
                    let label = match (label, catalog.is_some()) {
                        (Some(label), _) => label,
                        (None, true) => format!("{id} ({})", unavailable.get_value()),
                        (None, false) => id.clone(),
                    };
                    let at_start = index == 0;
                    let at_end = index + 1 == ids.len();
                    let up_id = id.clone();
                    let down_id = id.clone();
                    let remove_id = id.clone();
                    view! {
                        <li class="flex flex-wrap items-center justify-between gap-2 rounded border border-border bg-muted/40 p-2 text-xs">
                            <span title=id.clone()>{label}</span>
                            <div class="flex gap-2">
                                <button type="button" class="rounded border border-border px-2 py-1 disabled:opacity-40"
                                    title=up.get_value() aria-label=up.get_value() disabled=at_start
                                    on:click=move |_| slots.update(|draft| { draft.shift(position, &up_id, LayoutMove::Up); })>"↑"</button>
                                <button type="button" class="rounded border border-border px-2 py-1 disabled:opacity-40"
                                    title=down.get_value() aria-label=down.get_value() disabled=at_end
                                    on:click=move |_| slots.update(|draft| { draft.shift(position, &down_id, LayoutMove::Down); })>"↓"</button>
                                <button type="button" class="rounded border border-border px-2 py-1"
                                    on:click=move |_| slots.update(|draft| draft.remove(position, &remove_id))>{remove.get_value()}</button>
                            </div>
                        </li>
                    }
                }).collect_view();
                view! { <ol class="space-y-2">{rows}</ol> }.into_any()
            }}
            <div class="flex flex-wrap gap-2">
                <select class="min-w-0 flex-1 rounded border border-input bg-background px-2 py-1 text-xs"
                    aria-label=choose.get_value()
                    disabled=move || !catalog.get().is_some_and(|result| result.is_ok())
                    prop:value=move || selected.get()
                    on:change=move |event| selected.set(event_target_value(&event))
                >
                    <option value="">{choose.get_value()}</option>
                    {move || {
                        let draft = slots.get();
                        catalog.get().and_then(Result::ok).unwrap_or_default()
                            .into_iter().map(|symbol| {
                                let disabled = draft.contains(&symbol.symbol_id);
                                let label = symbol.name.unwrap_or_else(|| symbol.symbol_id.clone());
                                view! { <option disabled=disabled value=symbol.symbol_id>{label}</option> }
                            }).collect_view()
                    }}
                </select>
                <button type="button" class="rounded border border-border px-3 py-1 text-xs disabled:opacity-40"
                    disabled=move || !can_add()
                    on:click=move |_| {
                        if can_add() {
                            let id = selected.get_untracked();
                            slots.update(|draft| { draft.add(position, id); });
                            selected.set(String::new());
                        }
                    }>{add}</button>
            </div>
        </fieldset>
    }
}

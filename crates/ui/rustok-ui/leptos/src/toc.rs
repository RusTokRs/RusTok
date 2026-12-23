/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use leptos::prelude::*;
use rustok_ui::{
    TocItem, extract_headings_from_html, toc_header_classes, toc_item_classes, toc_list_classes,
    toc_nav_classes,
};

/// Smallest local vertical scroll delta that reveals the entry. A taller
/// entry aligns its start instead of oscillating between its two edges.
#[cfg(any(test, target_arch = "wasm32"))]
fn toc_scroll_delta(
    viewport_top: f64,
    viewport_bottom: f64,
    item_top: f64,
    item_bottom: f64,
) -> f64 {
    if ![viewport_top, viewport_bottom, item_top, item_bottom]
        .iter()
        .all(|value| value.is_finite())
        || viewport_top >= viewport_bottom
        || item_top >= item_bottom
    {
        return 0.0;
    }
    if item_top < viewport_top {
        return item_top - viewport_top;
    }
    if item_bottom > viewport_bottom {
        return (item_bottom - viewport_bottom).min(item_top - viewport_top);
    }
    0.0
}

/// Reveal an owner-rendered entry inside its scrollport without moving document
/// scroll or keyboard focus. The selector should describe direct list entries.
#[cfg(target_arch = "wasm32")]
pub fn reveal_scrollport_item(list: &web_sys::Element, selector: &str) {
    if list.client_height() == 0 || list.scroll_height() <= list.client_height() {
        return;
    }
    let Some(item) = list.query_selector(selector).ok().flatten() else {
        return;
    };
    let top = list.get_bounding_client_rect().top() + f64::from(list.client_top());
    let rect = item.get_bounding_client_rect();
    let delta = toc_scroll_delta(
        top,
        top + f64::from(list.client_height()),
        rect.top(),
        rect.bottom(),
    );
    if delta != 0.0 {
        list.set_scroll_top((f64::from(list.scroll_top()) + delta).round() as i32);
    }
}

/// Universal Table of Contents component for Leptos applications.
///
/// Renders a sticky navigation block for long-form content across blog posts,
/// forum threads, long product descriptions, and documentation.
#[component]
pub fn TableOfContents(
    #[prop(default = Vec::new())] items: Vec<TocItem>,
    /// Optional owner-controlled current section, e.g. the forum timeline.
    #[prop(optional)]
    active_item_id: Option<Signal<String>>,
    /// Optional owner-held mobile disclosure. Desktop stays expanded.
    #[prop(optional)]
    mobile_open: Option<RwSignal<bool>>,
    #[prop(default = String::new())] html: String,
    #[prop(optional)] locale: Option<String>,
    #[prop(optional)] title: Option<String>,
    #[prop(default = 2)] min_headings: usize,
    #[prop(default = true)] sticky: bool,
    #[prop(default = String::new())] class: String,
) -> impl IntoView {
    let resolved_items = if !items.is_empty() {
        items
    } else if !html.is_empty() {
        extract_headings_from_html(&html)
    } else {
        Vec::new()
    };

    if resolved_items.len() < min_headings {
        return ().into_any();
    }

    let default_title = if locale.as_deref() == Some("ru") {
        "Содержание".to_string()
    } else {
        "Table of Contents".to_string()
    };
    let effective_title = title.unwrap_or(default_title);

    let custom_cls = (!class.is_empty()).then_some(class.as_str());
    let nav_class = toc_nav_classes(sticky, custom_cls);
    let header_class = if mobile_open.is_some() {
        toc_header_classes().replacen("flex ", "hidden lg:flex ", 1)
    } else {
        toc_header_classes().to_owned()
    };
    let mobile_title = effective_title.clone();
    let list_class = toc_list_classes();
    let aria_title = effective_title.clone();
    let list_ref = NodeRef::<leptos::html::Ul>::new();

    // Owner-controlled outlines follow the active entry inside their own
    // scrollport. No focus changes or document scrolling are involved.
    #[cfg(target_arch = "wasm32")]
    if let Some(active) = active_item_id {
        use leptos::ev;
        use leptos::leptos_dom::helpers::{request_animation_frame, window_event_listener};
        use leptos::wasm_bindgen::JsCast;

        let (viewport_revision, set_viewport_revision) = signal(0_u32);
        if mobile_open.is_some() {
            let resize = window_event_listener(ev::resize, move |_| {
                let _ = set_viewport_revision.try_update(|value| *value = value.wrapping_add(1));
            });
            on_cleanup(move || resize.remove());
        }
        Effect::new(move |_| {
            let _ = viewport_revision.get();
            let _ = mobile_open.map(|open| open.get());
            let selected = active.get();
            if selected.is_empty() || list_ref.get().is_none() {
                return;
            }
            request_animation_frame(move || {
                if active.try_get_untracked().as_deref() != Some(selected.as_str()) {
                    return;
                }
                let Some(list) = list_ref.try_get_untracked().flatten() else {
                    return;
                };
                reveal_scrollport_item(
                    list.unchecked_ref::<web_sys::Element>(),
                    r#":scope > li > a[aria-current="location"]"#,
                );
            });
        });
    }

    view! {
        <nav
            role="navigation"
            data-slot="toc"
            aria-label=aria_title
            class=nav_class
        >
            {mobile_open.map(|open| view! {
                <button type="button" aria-expanded=move || open.get().to_string()
                    on:click=move |_| open.update(|value| *value = !*value)
                    class="flex w-full min-w-0 items-center justify-between gap-2 text-start text-xs font-semibold uppercase tracking-wider text-muted-foreground lg:hidden">
                    <span>{mobile_title}</span>
                    <span aria-hidden="true" class="text-base leading-none">{move || if open.get() { "−" } else { "+" }}</span>
                </button>
            })}
            <div data-slot="toc-header" class=header_class>
                <svg
                    xmlns="http://www.w3.org/2000/svg"
                    width="16"
                    height="16"
                    viewBox="0 0 24 24"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    class="h-4 w-4 text-primary"
                >
                    <line x1="21" x2="3" y1="6" y2="6"></line>
                    <line x1="15" x2="3" y1="12" y2="12"></line>
                    <line x1="17" x2="3" y1="18" y2="18"></line>
                </svg>
                <span>{effective_title}</span>
            </div>
            <ul
                node_ref=list_ref
                role="list"
                data-slot="toc-list"
                class=move || {
                    if mobile_open.is_some_and(|open| !open.get()) {
                        format!("{list_class} hidden lg:block")
                    } else {
                        list_class.to_owned()
                    }
                }
            >
                {resolved_items
                    .into_iter()
                    .map(|item| {
                        let link_href = format!("#{}", item.id);
                        let level = item.level;
                        let item_id = item.id;
                        let is_active = Memo::new(move |_| {
                            active_item_id.is_some_and(|active| active.with(|id| id == &item_id))
                        });

                        view! {
                            <li>
                                <a
                                    href=link_href
                                    class=move || toc_item_classes(level, is_active.get())
                                    aria-current=move || is_active.get().then_some("location")
                                >
                                    {item.text}
                                </a>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        </nav>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::toc_scroll_delta;

    #[test]
    fn toc_active_scroll_reveals_only_entries_outside_the_viewport() {
        for (top, bottom, item_top, item_bottom, delta) in [
            (100.0, 300.0, 140.0, 160.0, 0.0),
            (100.0, 300.0, 80.0, 110.0, -20.0),
            (100.0, 300.0, 280.0, 330.0, 30.0),
            (100.0, 300.0, 180.0, 550.0, 80.0),
            (100.0, 300.0, 100.0, 450.0, 0.0),
            (100.0, 100.0, 110.0, 130.0, 0.0),
        ] {
            assert_eq!(toc_scroll_delta(top, bottom, item_top, item_bottom), delta);
        }
        assert_eq!(toc_scroll_delta(0.0, 200.0, f64::NAN, 20.0), 0.0);
    }
}

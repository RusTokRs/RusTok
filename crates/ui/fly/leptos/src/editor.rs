//! A working Leptos editor surface built on the shared Fly contracts.
//!
//! Everything semantic comes from `fly` and `fly-ui`: the document lives in a
//! [`FlyEditor`], presentation state in a [`FlyUiStateMachine`], and the palette/layer
//! view-models are the shared `fly_ui` derivations. This module only binds those to
//! Leptos signals and DOM. It renders identically on the server (SSR) and in the browser;
//! pointer geometry and drag & drop stay in `fly-web` behind the `wasm-client` feature.
//!
//! The host owns persistence: it receives every document change through `on_change` and
//! decides how to store it, exactly like the SSR intent endpoint does.

use fly::{
    AssetCatalog, AssetCommand, DesignToken, DocumentKind, EditorCommand, FlyEditor, PageCommand,
    PageLocator, PageMetadata, PagePatch, PageSelection, PageSummary, ProjectDocument, RegistrySet,
    RenderPolicy, ThemeCommand, blank_page, escape_css_attribute, render_page, validate_token_name,
    validate_token_value,
};
use fly_browser::BrowserIntentEnvelope;
use fly_ui::{
    CapabilityState, ComponentPropertyChange, ComponentPropertyKind, ComponentPropertyView,
    ContributionAssemblyResult, EditorMessages, FlyUiStateMachine, PagePropertiesUpdate,
    PaletteBlockAccess, PaletteBlockItem, Presentation, ScopedStyleChange, StyleEntry,
    ThemeTokenItem, UiIntent, builtin_responsive_breakpoints, builtin_style_properties,
    builtin_style_states, component_property_view, editor_layer_items, editor_layer_items_for_page,
    palette_block_items_with_access, preview_viewport_for_breakpoint, responsive_breakpoint,
    scoped_style_value, style_patch, theme_token_items,
};
use leptos::prelude::*;

/// Summary of a contribution assembly: how many contributions registered, how
/// many were skipped, and every assembly diagnostic with an accessible role
/// matching its severity. Rendered above the palette so provider problems are
/// visible where authors look for their blocks.
#[component]
pub fn FlyContributionSummary(
    assembly: ContributionAssemblyResult,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let template = messages.unwrap_or_default().contributions_summary;
    let headline = template
        .replace(
            "{registered}",
            &assembly.registered_contributions.to_string(),
        )
        .replace("{skipped}", &assembly.skipped_contributions.to_string());
    let registered = assembly.registered_contributions;
    let skipped = assembly.skipped_contributions;
    view! {
        <div
            class="fly-contributions"
            data-fly-contribution-registry="true"
            data-fly-contributions-registered=registered
            data-fly-contributions-skipped=skipped
        >
            <p class="fly-contributions__headline">{headline}</p>
            {assembly
                .diagnostics
                .into_iter()
                .map(|diagnostic| {
                    let role = match diagnostic.severity {
                        fly_ui::ContributionAssemblySeverity::Error => {
                            "alert"
                        }
                        _ => "status",
                    };
                    let code = diagnostic.code.clone();
                    view! {
                        <p
                            class="fly-contributions__diagnostic"
                            role=role
                            data-fly-contribution-diagnostic=code.clone()
                        >
                            <code>{code.clone()}</code>
                            {format!(": {}", diagnostic.message)}
                        </p>
                    }
                })
                .collect_view()}
        </div>
    }
}

/// Palette of insertable blocks, grouped by category in collapsible sections
/// (`landing` starts open, mirroring the host admin panels). Selecting one
/// notifies the host through `on_insert` with the registry block id; the host
/// (or [`FlyEditorWorkspace`]) turns that into an `EditorCommand::Insert`
/// against its own document. When `capabilities` denies editing, blocks render
/// disabled so capability gating lives in this one surface instead of every host.
///
/// The markup is also the producer side of the `fly-browser` SSR control contract
/// (`DECISIONS/2026-07-16-fly-ssr-first-browser-runtime.md`): a server-rendered page has no
/// Leptos event handlers, so `fly-browser.js` binds these attributes instead —
/// `data-fly-block-id` on the item (drag source and block identity),
/// `data-fly-action="insert-block"` on the insert control and
/// `data-fly-action="begin-block-drag"` on the drag control. `data-fly-can-drag="false"` tells
/// the adapter not to offer a drag the server would refuse; `data-fly-can-insert` states the
/// insert capability for browser evidence runners, which cannot see a Rust capability state.
/// Renaming or dropping any of them silently disables the palette in the default
/// `ssr + browser-js` runtime.
///
/// The drag control arms a block drag without a drag gesture: the author activates it and then
/// releases the pointer over the target in the canvas. It is the single-pointer alternative to
/// dragging, not a keyboard-only one — in the `ssr + browser-js` runtime the drop is still a
/// pointer release that the canvas reports. It renders only when the host passes
/// `on_begin_drag`, which [`FlyEditorWorkspace`] does in intent mode: a surface with no drag
/// transport must not show a control that does nothing.
#[component]
pub fn FlyPalette(
    blocks: Vec<PaletteBlockItem>,
    on_insert: Callback<String>,
    #[prop(optional_no_strip)] on_begin_drag: Option<Callback<String>>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let palette_label = messages.palette;
    let insert_label = messages.insert_block;
    let drag_label = messages.drag_block;
    let can_insert = capabilities.map(|state| state.edit).unwrap_or(true);
    let can_drag = capabilities.map(|state| state.drag_drop).unwrap_or(true);
    let mut groups = std::collections::BTreeMap::<String, Vec<PaletteBlockItem>>::new();
    for block in blocks {
        groups
            .entry(block.category.clone())
            .or_default()
            .push(block);
    }
    view! {
        <div class="fly-palette" role="group" aria-label=palette_label>
            {groups
                .into_iter()
                .map(|(category, blocks)| {
                    let start_open = category == "landing" || category == "commerce";
                    view! {
                        <details class="fly-palette__category" open=start_open>
                            <summary>{category}</summary>
                            <div role="list">
                                {blocks
                                    .into_iter()
                                    .map(|block| {
                                        let block_id = block.id.clone();
                                        let contribution_ids =
                                            block.contribution_ids.join(",");
                                        let insert_name =
                                            format!("{insert_label}: {}", block.label);
                                        let drag_control = on_begin_drag.map(|on_begin_drag| {
                                            let drag_id = block.id.clone();
                                            let drag_name =
                                                format!("{drag_label}: {}", block.label);
                                            view! {
                                                <button
                                                    type="button"
                                                    class="fly-palette__drag"
                                                    aria-label=drag_name
                                                    data-fly-action="begin-block-drag"
                                                    disabled=!can_drag
                                                    on:click=move |_| {
                                                        on_begin_drag.run(drag_id.clone())
                                                    }
                                                >
                                                    {drag_label.clone()}
                                                </button>
                                            }
                                        });
                                        view! {
                                            <div
                                                class="fly-palette__item"
                                                role="listitem"
                                                data-fly-block-id=block.id.clone()
                                                data-fly-category=block.category.clone()
                                                data-fly-contribution-ids=contribution_ids
                                                data-fly-can-insert=can_insert.to_string()
                                                data-fly-can-drag=can_drag.to_string()
                                            >
                                                <button
                                                    type="button"
                                                    class="fly-palette__block"
                                                    aria-label=insert_name
                                                    data-fly-action="insert-block"
                                                    disabled=!can_insert
                                                    on:click=move |_| {
                                                        on_insert.run(block_id.clone())
                                                    }
                                                >
                                                    {block.label.clone()}
                                                </button>
                                                {drag_control}
                                            </div>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        </details>
                    }
                })
                .collect_view()}
        </div>
    }
}

pub(crate) fn layer_indent_class(depth: usize) -> &'static str {
    match depth {
        0 => "pl-2",
        1 => "pl-[22px]",
        2 => "pl-9",
        3 => "pl-[50px]",
        4 => "pl-16",
        5 => "pl-[78px]",
        6 => "pl-[92px]",
        7 => "pl-[106px]",
        _ => "pl-[120px]",
    }
}

/// Layer tree for a document. Rows are buttons so selection works with keyboard and
/// assistive technology, not only pointer hit-testing.
///
/// A selectable row carries `data-fly-component-id` and `data-fly-action="select-component"`:
/// the producer side of the `fly-browser` SSR control contract, through which
/// `fly-browser.js` selects the component (and offers the row as a move source) on a
/// server-rendered page that has no Leptos event handlers. Rows that cannot be selected —
/// opaque components and components without an id — carry neither attribute.
#[component]
pub fn FlyLayerTree(
    document: ProjectDocument,
    selected: Option<String>,
    on_select: Callback<Option<String>>,
    #[prop(optional)] page_index: Option<usize>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let items = match page_index {
        Some(index) => editor_layer_items_for_page(&document, index),
        None => editor_layer_items(&document),
    };
    let layers_label = messages.unwrap_or_default().layers;
    view! {
        <ol class="fly-layers" aria-label=layers_label>
            {items
                .into_iter()
                .map(|item| {
                    let is_selected = !item.id.is_empty() && selected.as_deref() == Some(item.id.as_str());
                    let item_id = item.id.clone();
                    let label = item.label.clone();
                    let class = format!("fly-layers__row {}", layer_indent_class(item.depth));
                    let selectable = !item.opaque && !item_id.is_empty();
                    let browser_component_id = selectable.then(|| item_id.clone());
                    view! {
                        <li>
                            <button
                                type="button"
                                class=class
                                aria-current=is_selected.then_some("true")
                                data-fly-component-id=browser_component_id
                                data-fly-action=selectable.then_some("select-component")
                                disabled=!selectable
                                on:click=move |_| {
                                    if !item_id.is_empty() {
                                        on_select.run(Some(item_id.clone()));
                                    }
                                }
                            >
                                {label}
                            </button>
                        </li>
                    }
                })
                .collect_view()}
        </ol>
    }
}

/// Read-only design-token listing for theme panels: each token's custom property name
/// and value. Authoring tokens stays with the host (form or JSON); adapters display the
/// single validated projection from `fly-ui`.
#[component]
pub fn FlyThemeTokens(
    tokens: Vec<ThemeTokenItem>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let tokens_label = messages.theme_tokens;
    view! {
        <dl class="fly-theme-tokens" aria-label=tokens_label>
            {tokens
                .into_iter()
                .map(|token| {
                    view! {
                        <div class="fly-theme-tokens__row">
                            <dt><code>{token.css_variable.clone()}</code></dt>
                            <dd>{token.value.clone()}</dd>
                        </div>
                    }
                })
                .collect_view()}
        </dl>
    }
}

/// Editable design-token panel: lists the validated token projection, removes tokens,
/// and upserts one token by name. Input is checked with the same `fly` validators the
/// command path applies. Hydrated workspaces use callbacks; the default SSR workspace
/// exposes named `set_theme_token` and `remove_theme_token` forms for the browser host.
#[component]
pub fn FlyThemeTokenEditor(
    tokens: Vec<ThemeTokenItem>,
    on_upsert: Callback<DesignToken>,
    on_remove: Callback<String>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
    #[prop(optional)] intent_mode: bool,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let can_styles = capabilities.map(|state| state.styles).unwrap_or(true);
    let tokens_label = messages.theme_tokens.clone();
    let tokens_empty_label = messages.tokens_empty.clone();
    let empty_tokens = tokens.is_empty();
    let remove_label = messages.remove;
    let token_name_label = messages.token_name;
    let token_value_label = messages.token_value;
    let save_token_label = messages.save_token;
    let token_name = RwSignal::new(String::new());
    let token_value = RwSignal::new(String::new());
    let error = RwSignal::new(Option::<String>::None);

    view! {
        <div class="fly-theme-token-editor">
            {empty_tokens.then(|| {
                view! { <p class="fly-theme-tokens__empty">{tokens_empty_label}</p> }
            })}
            <dl class="fly-theme-tokens" aria-label=tokens_label>
                {tokens
                    .into_iter()
                    .enumerate()
                    .map(|(index, token)| {
                        let name_for_remove = token.name.clone();
                        let name_for_form = token.name.clone();
                        let remove_form_id = format!("fly-theme-remove-{index}");
                        let remove_label = remove_label.clone();
                        view! {
                            <div class="fly-theme-tokens__row">
                                <dt><code>{token.css_variable.clone()}</code></dt>
                                <dd>{token.value.clone()}</dd>
                                <dd>
                                    <form
                                        id=remove_form_id.clone()
                                        hidden=true
                                        data-fly-intent-form=intent_mode.then_some("remove_theme_token")
                                        on:submit=move |event| event.prevent_default()
                                    >
                                        <input type="hidden" name="name" value=name_for_form/>
                                    </form>
                                    <button
                                        type="submit"
                                        form=remove_form_id
                                        class="fly-theme-tokens__remove"
                                        disabled=!can_styles
                                        on:click=move |_| on_remove.run(name_for_remove.clone())
                                    >
                                        {remove_label}
                                    </button>
                                </dd>
                            </div>
                        }
                    })
                    .collect_view()}
            </dl>
            <form
                class="fly-theme-token-editor__form"
                data-fly-intent-form=intent_mode.then_some("set_theme_token")
                on:submit=move |event| event.prevent_default()
            >
                <label>
                    {token_name_label}
                    <input
                        type="text"
                        name="name"
                        disabled=!can_styles
                        placeholder="brand"
                        prop:value=move || token_name.get()
                        on:input=move |event| token_name.set(event_target_value(&event))
                    />
                </label>
                <label>
                    {token_value_label}
                    <input
                        type="text"
                        name="value"
                        disabled=!can_styles
                        placeholder="#0b5fff"
                        prop:value=move || token_value.get()
                        on:input=move |event| token_value.set(event_target_value(&event))
                    />
                </label>
                <button
                    type="submit"
                    disabled=!can_styles
                    on:click=move |event| {
                        let name = token_name.get_untracked().trim().to_string();
                        let value = token_value.get_untracked().trim().to_string();
                        match validate_token_name(&name)
                            .and_then(|_| validate_token_value(&name, &value))
                        {
                            Ok(()) => {
                                error.set(None);
                                on_upsert.run(DesignToken { name, value });
                            }
                            Err(message) => {
                                error.set(Some(message));
                                event.prevent_default();
                            }
                        }
                    }
                >
                    {save_token_label}
                </button>
                {move || {
                    error
                        .get()
                        .map(|message| {
                            view! {
                                <p class="fly-theme-token-editor__error" role="alert">{message}</p>
                            }
                        })
                }}
            </form>
        </div>
    }
}

/// Rendered authoring canvas / preview of a document page.
///
/// In preview mode (when `interactive` is false and no `on_select` is passed),
/// it produces clean, non-instrumented SSR HTML.
///
/// In interactive authoring mode (`interactive = true` or `on_select` provided):
/// - Components are instrumented with `data-fly-component-id` so the author can click any
///   block to select it;
/// - The currently selected component receives an outline highlight;
/// - Hover outlines guide the author to selectable components;
/// - Double-clicking a text component enables inline WYSIWYG editing (`contenteditable="true"`),
///   and on blur/focusout changes are emitted via `on_patch_content` so the document
///   is updated directly in place.
#[component]
pub fn FlyCanvasPreview(
    document: ProjectDocument,
    #[prop(optional_no_strip)] page_index: Option<usize>,
    #[prop(optional_no_strip)] selected: Option<String>,
    #[prop(optional_no_strip)] on_select: Option<Callback<Option<String>>>,
    #[prop(optional_no_strip)] on_patch_content: Option<Callback<(String, String)>>,
    #[prop(optional_no_strip)] interactive: Option<bool>,
    #[prop(optional_no_strip)] viewport_width: Option<u32>,
    #[prop(optional_no_strip)] messages: Option<EditorMessages>,
    /// CSP nonce of the document this canvas is rendered into.
    ///
    /// The canvas carries the project stylesheet as an inline `<style>`, and every host that
    /// serves the editor under a nonce policy (`style-src 'self' {nonce}`) drops it otherwise:
    /// the authoring canvas renders unstyled while the published page looks right, which reads
    /// as a builder bug rather than a policy rejection. A host without a nonce policy passes
    /// nothing and the attribute is omitted.
    #[prop(optional_no_strip)]
    csp_nonce: Option<String>,
) -> impl IntoView {
    let is_interactive = interactive.unwrap_or(on_select.is_some());
    let style_nonce = csp_nonce.filter(|nonce| !nonce.trim().is_empty());
    // The preview width used to be an inline `style` attribute. A host that serves the editor
    // under `style-src-attr 'none'` drops that attribute, so a narrow preview silently spanned
    // the whole pane while every other surface looked right. The width is data now
    // (`data-fly-viewport`) and the single rule that consumes it rides in the canvas
    // stylesheet, next to the rest of the canvas CSS the host already has to allow.
    let canvas_viewport = viewport_width.map(|width| width.to_string());
    let viewport_css = viewport_width
        .map(|width| {
            format!(
                ".fly-canvas[data-fly-viewport=\"{width}\"] {{ max-width: {width}px; margin-inline: auto; }}"
            )
        })
        .unwrap_or_default();
    let preview_failed_label = messages.unwrap_or_default().preview_failed;
    let selection = match page_index {
        Some(index) => PageSelection::Index(index),
        None => PageSelection::First,
    };
    let policy = if is_interactive {
        RenderPolicy {
            instrument_components: true,
            emit_style_hooks: true,
            ..RenderPolicy::default()
        }
    } else {
        RenderPolicy::default()
    };
    let rendered = render_page(&document, &selection, &policy);

    let on_canvas_click = move |event: leptos::ev::MouseEvent| {
        if !is_interactive {
            return;
        }
        #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
        {
            use wasm_bindgen::JsCast;
            if let Some(on_select) = on_select {
                let target = event
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                if let Some(target) = target
                    && let Ok(Some(element)) = target.closest("[data-fly-component-id]")
                {
                    event.prevent_default();
                    let id = element.get_attribute("data-fly-component-id");
                    on_select.run(id);
                    return;
                }
                on_select.run(None);
            }
        }
        #[cfg(not(all(target_arch = "wasm32", feature = "wasm-client")))]
        {
            let _ = event;
            if let Some(on_select) = on_select {
                on_select.run(None);
            }
        }
    };

    let on_canvas_dblclick = {
        move |event: leptos::ev::MouseEvent| {
            if !is_interactive {
                return;
            }
            #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
            {
                use wasm_bindgen::JsCast;
                let target = event
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                if let Some(target) = target
                    && let Ok(Some(element)) = target.closest("[data-fly-component-id]")
                {
                    event.prevent_default();
                    if let Some(html_element) = element.dyn_ref::<web_sys::HtmlElement>() {
                        drop(html_element.set_attribute("contenteditable", "true"));
                        drop(html_element.focus());
                    }
                }
            }
            #[cfg(not(all(target_arch = "wasm32", feature = "wasm-client")))]
            {
                let _ = event;
            }
        }
    };

    let on_canvas_focusout = move |event: leptos::ev::FocusEvent| {
        if !is_interactive {
            return;
        }
        #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
        {
            use wasm_bindgen::JsCast;
            let target = event
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
            if let Some(target) = target
                && let Ok(Some(element)) = target.closest("[data-fly-component-id]")
            {
                let is_editable =
                    element.get_attribute("contenteditable").as_deref() == Some("true");
                if is_editable {
                    drop(element.remove_attribute("contenteditable"));
                    if let Some(id) = element.get_attribute("data-fly-component-id")
                        && let Some(html_element) = element.dyn_ref::<web_sys::HtmlElement>()
                    {
                        let text = html_element.inner_text();
                        if let Some(on_patch_content) = on_patch_content {
                            on_patch_content.run((id, text));
                        }
                    }
                }
            }
        }
        #[cfg(not(all(target_arch = "wasm32", feature = "wasm-client")))]
        {
            let _ = (&event, &on_patch_content);
        }
    };

    let on_canvas_keydown = {
        move |event: leptos::ev::KeyboardEvent| {
            if !is_interactive {
                return;
            }
            #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
            {
                use wasm_bindgen::JsCast;
                if event.key() == "Escape" {
                    let target = event
                        .target()
                        .and_then(|t| t.dyn_into::<web_sys::Element>().ok());
                    if let Some(target) = target
                        && let Ok(Some(element)) = target.closest("[data-fly-component-id]")
                    {
                        drop(element.remove_attribute("contenteditable"));
                        if let Some(html_element) = element.dyn_ref::<web_sys::HtmlElement>() {
                            drop(html_element.blur());
                        }
                    }
                }
            }
            #[cfg(not(all(target_arch = "wasm32", feature = "wasm-client")))]
            {
                let _ = event;
            }
        }
    };

    let interactive_css = if is_interactive {
        // The rules below are a plain `<style>` in the host page, so each one stays under
        // `.fly-canvas--interactive`. `data-fly-component-id` is not unique to the canvas: a
        // selectable row of `FlyLayerTree` carries the id of the same component, and an
        // unscoped selection rule would outline that row as well.
        // The id is written into a selector of a `<style>` element, so it is escaped here even
        // though a valid document holds only inert ids: the selection is a property, and this
        // sink must not depend on what the caller validated.
        let selection_css = selected
            .as_deref()
            .map(|id| {
                let id = escape_css_attribute(id);
                format!(
                    ".fly-canvas--interactive [data-fly-component-id=\"{id}\"] {{ outline: 2px solid #2563eb !important; outline-offset: 2px !important; position: relative; z-index: 5; }}"
                )
            })
            .unwrap_or_default();
        format!(
            r#"
            .fly-canvas--interactive [data-fly-component-id] {{
                cursor: pointer;
                transition: outline 0.12s ease-in-out;
            }}
            .fly-canvas--interactive [data-fly-component-id]:hover {{
                outline: 1px dashed #3b82f6;
                outline-offset: 1px;
            }}
            .fly-canvas--interactive [contenteditable="true"] {{
                outline: 2px dashed #10b981 !important;
                outline-offset: 2px !important;
                cursor: text !important;
                min-width: 1ch;
            }}
            {selection_css}
            "#
        )
    } else {
        String::new()
    };

    let canvas_class = if is_interactive {
        "fly-canvas fly-canvas--interactive"
    } else {
        "fly-canvas"
    };

    match rendered {
        Ok(page) => view! {
            <div
                class=canvas_class
                data-fly-canvas="true"
                data-fly-interactive=is_interactive.to_string()
                data-fly-selected=selected.unwrap_or_default()
                data-fly-viewport=canvas_viewport.unwrap_or_default()
                on:click=on_canvas_click
                on:dblclick=on_canvas_dblclick
                on:focusout=on_canvas_focusout
                on:keydown=on_canvas_keydown
            >
                <style nonce=style_nonce.clone()>{format!(
                    "{}\n{}\n{}",
                    page.css, interactive_css, viewport_css
                )}</style>
                <div inner_html=page.html></div>
            </div>
        }
        .into_any(),
        Err(error) => view! {
            <div class="fly-canvas fly-canvas--error" role="alert">
                {format!("{preview_failed_label}: {error}")}
            </div>
        }
        .into_any(),
    }
}

/// Surfaces an editor error the workspace would otherwise swallow: every
/// `FlyEditor::apply` result is routed here so hosts see failures in one place
/// (error banner, toast, log) instead of silent no-ops.
fn report_workspace_error(
    on_error: Option<Callback<String>>,
    context: &str,
    error: &fly::FlyError,
) {
    if let Some(on_error) = on_error {
        on_error.run(format!("{context}: {error}"));
    }
}

fn report_workspace_error_raw(on_error: Option<Callback<String>>, message: &str) {
    if let Some(on_error) = on_error {
        on_error.run(message.to_string());
    }
}

fn report_ui_error(on_error: Option<Callback<String>>, context: &str, error: &fly_ui::UiError) {
    if let Some(on_error) = on_error {
        on_error.run(format!("{context}: {error}"));
    }
}

fn current_media_scope(breakpoint_id: String) -> fly::StyleRuleScope {
    responsive_breakpoint(breakpoint_id.as_str())
        .map(|breakpoint| fly::StyleRuleScope::Media {
            query: breakpoint.media_query,
        })
        .unwrap_or(fly::StyleRuleScope::Base)
}

/// Page switcher: one tab per document page, in document order. Activation is a
/// plain callback — the workspace turns it into a local page switch or, in intent
/// mode, an `activate_page` envelope.
#[component]
pub fn FlyPageTabs(
    pages: Vec<PageSummary>,
    active: usize,
    on_activate: Callback<usize>,
    #[prop(optional)] on_add: Option<Callback<String>>,
    #[prop(optional)] on_remove: Option<Callback<usize>>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let can_edit = capabilities.map(|state| state.edit).unwrap_or(true);
    let pages_label = messages.pages.clone();
    let add_page_label = messages.add_page.clone();
    let new_page_name_label = format!("{add_page_label}: {}", messages.page_name_label);
    let remove_page_label = messages.remove_page.clone();
    let new_page_name = RwSignal::new(String::new());
    let remove_disabled = pages.len() <= 1;
    view! {
        <nav class="fly-pages" aria-label=pages_label>
            {pages
                .into_iter()
                .map(|page| {
                    let is_active = page.index == active;
                    let page_index = page.index;
                    let page_name = page.name.clone();
                    let remove_label = format!("{remove_page_label}: {page_name}");
                    view! {
                        <span class="fly-pages__entry">
                            <button
                                type="button"
                                class="fly-pages__tab"
                                aria-current=is_active.then_some("page")
                                aria-pressed=is_active.to_string()
                                on:click=move |_| on_activate.run(page_index)
                            >
                                {page_name}
                            </button>
                            {on_remove.map(|on_remove| {
                                view! {
                                    <button
                                        type="button"
                                        disabled=remove_disabled || !can_edit
                                        class="fly-pages__remove"
                                        aria-label=remove_label
                                        on:click=move |_| on_remove.run(page_index)
                                    >
                                        "×"
                                    </button>
                                }
                            })}
                        </span>
                    }
                })
                .collect_view()}
            {on_add.map(|on_add| {
                view! {
                    <fieldset
                        class="contents"
                        disabled=!can_edit
                        aria-disabled=(!can_edit).to_string()
                        data-fly-capability="edit"
                    >
                        <span class="fly-pages__create">
                            <input
                                type="text"
                                class="fly-pages__new-name"
                                disabled=!can_edit
                                aria-label=new_page_name_label.clone()
                                placeholder=new_page_name_label
                                prop:value=move || new_page_name.get()
                                on:input=move |event| {
                                    new_page_name.set(event_target_value(&event))
                                }
                            />
                            <button
                                type="button"
                                class="fly-pages__add"
                                disabled=!can_edit
                                on:click=move |_| {
                                    let name = new_page_name.get_untracked();
                                    on_add.run(name);
                                    new_page_name.set(String::new());
                                }
                            >
                                {add_page_label}
                            </button>
                        </span>
                    </fieldset>
                }
            })}
        </nav>
    }
}

/// Responsive + interaction-state styles for the selected component: one CSS
/// declaration under a media-query scope (breakpoint) or a pseudo-class state
/// scope, seeded from the document's current rule for that scope. Apply writes,
/// Clear removes; the optional preview callback lets the host switch its
/// preview surface to the breakpoint's device width.
#[component]
pub fn FlyStyleRules(
    component_id: Option<String>,
    rules: fly::StyleRuleCatalog,
    on_upsert: Callback<ScopedStyleChange>,
    #[prop(optional)] on_preview_breakpoint: Option<Callback<String>>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
    #[prop(optional)] intent_mode: bool,
) -> impl IntoView {
    let messages = messages.unwrap_or_else(EditorMessages::english);
    let styles_enabled = capabilities.map(|state| state.styles).unwrap_or(true);
    let breakpoints = builtin_responsive_breakpoints();
    let states = builtin_style_states();
    let descriptors = builtin_style_properties();
    let component_id = match component_id {
        Some(component_id) => component_id,
        None if intent_mode => String::new(),
        None => {
            return view! {
                <section class="fly-style-rules">
                    <h3>{messages.responsive_styles}</h3>
                    <p class="fly-style-rules__empty">{messages.no_selection}</p>
                </section>
            }
            .into_any();
        }
    };
    let media_property = RwSignal::new("padding".to_string());
    let state_property = RwSignal::new("padding".to_string());
    let breakpoint_id = RwSignal::new(
        breakpoints
            .first()
            .map(|breakpoint| breakpoint.id.clone())
            .unwrap_or_else(|| "mobile-down".to_string()),
    );
    let state_pseudo = RwSignal::new(
        states
            .first()
            .map(|state| state.pseudo.clone())
            .unwrap_or_else(|| "hover".to_string()),
    );
    let media_scope = fly::StyleRuleScope::Media {
        query: breakpoints
            .first()
            .map(|breakpoint| breakpoint.media_query.clone())
            .unwrap_or_default(),
    };
    let rules_signal = RwSignal::new(rules);
    let media_value = RwSignal::new(scoped_style_value(
        &rules_signal.get_untracked(),
        component_id.as_str(),
        &media_scope,
        "padding",
    ));
    let state_scope = fly::StyleRuleScope::State {
        pseudo: state_pseudo.get_untracked(),
    };
    let state_value = RwSignal::new(scoped_style_value(
        &rules_signal.get_untracked(),
        component_id.as_str(),
        &state_scope,
        "padding",
    ));
    let component_for_media = component_id.clone();
    let component_for_media_property = component_id.clone();
    let component_for_apply = component_id.clone();
    let component_for_state = component_id.clone();
    let component_for_state_property = component_id.clone();
    let component_for_state_apply = component_id.clone();
    let component_for_state_clear = component_id;
    let component_for_clear = component_for_apply.clone();
    let breakpoint_label = messages.breakpoint.clone();
    let state_label = messages.interaction_state.clone();
    let property_label = messages.style_property.clone();
    let apply_label = messages.apply.clone();
    let clear_label = messages.clear.clone();
    let preview_button = on_preview_breakpoint.map(|preview| {
        view! {
            <button
                type="button"
                data-fly-ssr-only="true"
                hidden=intent_mode
                disabled=!styles_enabled
                on:click=move |_| preview.run(breakpoint_id.get_untracked())
            >
                {messages.preview_breakpoint.clone()}
            </button>
        }
    });
    view! {
        <section class="fly-style-rules">
            <h3>{messages.responsive_styles}</h3>
            <form
                class="fly-style-rules__row"
                data-fly-intent-form=intent_mode.then_some("upsert_style_rule")
                on:submit=move |event| event.prevent_default()
            >
                <input type="hidden" name="scope_kind" value="media"/>
                <label>{breakpoint_label.clone()}</label>
                <select
                    name="scope_value"
                    disabled=!styles_enabled
                    attr:aria-label=breakpoint_label
                    prop:value=move || breakpoint_id.get()
                    on:change=move |event| {
                        let next = event_target_value(&event);
                        breakpoint_id.set(next.clone());
                        let scope = current_media_scope(next);
                        let catalog = rules_signal.get_untracked();
                        media_value.set(scoped_style_value(
                            &catalog,
                            component_for_media.as_str(),
                            &scope,
                            media_property.get_untracked().as_str(),
                        ));
                    }
                >
                    {breakpoints.clone().into_iter().map(|breakpoint| view! {
                        <option value=breakpoint.id>{breakpoint.label}" · "{breakpoint.media_query}</option>
                    }).collect_view()}
                </select>
                <label>{property_label.clone()}</label>
                <select
                    name="property"
                    disabled=!styles_enabled
                    attr:aria-label=property_label.clone()
                    prop:value=move || media_property.get()
                    on:change=move |event| {
                        let next = event_target_value(&event);
                        media_property.set(next.clone());
                        let scope = current_media_scope(breakpoint_id.get_untracked());
                        let catalog = rules_signal.get_untracked();
                        media_value.set(scoped_style_value(
                            &catalog,
                            component_for_media_property.as_str(),
                            &scope,
                            next.as_str(),
                        ));
                    }
                >
                    {descriptors.iter().map(|descriptor| view! {
                        <option value=descriptor.property.clone()>{descriptor.property.clone()}</option>
                    }).collect_view()}
                </select>
                <input
                    name="value"
                    attr:aria-label=messages.style_value.clone()
                    prop:value=move || media_value.get()
                    disabled=!styles_enabled
                    on:input=move |event| media_value.set(event_target_value(&event))
                />
                <button
                    type="submit"
                    disabled=!styles_enabled
                    on:click=move |_| {
                        on_upsert.run(ScopedStyleChange {
                            component_id: component_for_apply.clone(),
                            scope: current_media_scope(breakpoint_id.get_untracked()),
                            property: media_property.get_untracked(),
                            value: media_value.get_untracked(),
                            remove: false,
                        });
                    }
                >
                    {apply_label.clone()}
                </button>
                {preview_button}
                <button
                    type="submit"
                    name="remove"
                    value="true"
                    disabled=!styles_enabled
                    on:click=move |_| {
                        on_upsert.run(ScopedStyleChange {
                            component_id: component_for_clear.clone(),
                            scope: current_media_scope(breakpoint_id.get_untracked()),
                            property: media_property.get_untracked(),
                            value: media_value.get_untracked(),
                            remove: true,
                        });
                    }
                >
                    {clear_label.clone()}
                </button>
            </form>
            <h3>{messages.interaction_states}</h3>
            <form
                class="fly-style-rules__row"
                data-fly-intent-form=intent_mode.then_some("upsert_style_rule")
                on:submit=move |event| event.prevent_default()
            >
                <input type="hidden" name="scope_kind" value="state"/>
                <label>{state_label.clone()}</label>
                <select
                    name="scope_value"
                    disabled=!styles_enabled
                    attr:aria-label=state_label
                    prop:value=move || state_pseudo.get()
                    on:change=move |event| {
                        let next = event_target_value(&event);
                        state_pseudo.set(next.clone());
                        let scope = fly::StyleRuleScope::State { pseudo: next };
                        let catalog = rules_signal.get_untracked();
                        state_value.set(scoped_style_value(
                            &catalog,
                            component_for_state.as_str(),
                            &scope,
                            state_property.get_untracked().as_str(),
                        ));
                    }
                >
                    {states.into_iter().map(|state| view! {
                        <option value=state.pseudo>{state.label}</option>
                    }).collect_view()}
                </select>
                <label>{property_label.clone()}</label>
                <select
                    name="property"
                    disabled=!styles_enabled
                    attr:aria-label=property_label
                    prop:value=move || state_property.get()
                    on:change=move |event| {
                        let next = event_target_value(&event);
                        state_property.set(next.clone());
                        let scope = fly::StyleRuleScope::State {
                            pseudo: state_pseudo.get_untracked(),
                        };
                        let catalog = rules_signal.get_untracked();
                        state_value.set(scoped_style_value(
                            &catalog,
                            component_for_state_property.as_str(),
                            &scope,
                            next.as_str(),
                        ));
                    }
                >
                    {descriptors.iter().map(|descriptor| view! {
                        <option value=descriptor.property.clone()>{descriptor.property.clone()}</option>
                    }).collect_view()}
                </select>
                <input
                    name="value"
                    attr:aria-label=messages.style_value.clone()
                    prop:value=move || state_value.get()
                    disabled=!styles_enabled
                    on:input=move |event| state_value.set(event_target_value(&event))
                />
                <button
                    type="submit"
                    disabled=!styles_enabled
                    on:click=move |_| {
                        on_upsert.run(ScopedStyleChange {
                            component_id: component_for_state_apply.clone(),
                            scope: fly::StyleRuleScope::State {
                                pseudo: state_pseudo.get_untracked(),
                            },
                            property: state_property.get_untracked(),
                            value: state_value.get_untracked(),
                            remove: false,
                        });
                    }
                >
                    {apply_label}
                </button>
                <button
                    type="submit"
                    name="remove"
                    value="true"
                    disabled=!styles_enabled
                    on:click=move |_| {
                        on_upsert.run(ScopedStyleChange {
                            component_id: component_for_state_clear.clone(),
                            scope: fly::StyleRuleScope::State {
                                pseudo: state_pseudo.get_untracked(),
                            },
                            property: state_property.get_untracked(),
                            value: state_value.get_untracked(),
                            remove: true,
                        });
                    }
                >
                    {clear_label}
                </button>
            </form>
        </section>
    }
    .into_any()
}

/// Page identity + SEO / Open Graph properties form for one page. The form owns
/// its field state and submits everything at once through `on_apply`; reordering
/// rides `on_move` with a signed delta (`-1` up, `+1` down).
#[component]
pub fn FlyPageProperties(
    summary: PageSummary,
    metadata: PageMetadata,
    page_count: usize,
    on_apply: Callback<PagePropertiesUpdate>,
    #[prop(optional)] on_move: Option<Callback<i32>>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let can_properties = capabilities.map(|state| state.properties).unwrap_or(true);
    let page_name_label = messages.page_name_label.clone();
    let page_id_label = messages.page_id_label.clone();
    let seo_title_label = messages.seo_title.clone();
    let seo_description_label = messages.seo_description.clone();
    let slug_label = messages.slug.clone();
    let canonical_label = messages.canonical_url.clone();
    let og_title_label = messages.og_title.clone();
    let og_description_label = messages.og_description.clone();
    let og_image_label = messages.og_image.clone();
    let no_index_label = messages.no_index.clone();
    let apply_label = messages.apply.clone();
    let move_up_label = messages.move_up.clone();
    let move_down_label = messages.move_down.clone();

    let page_index = summary.index;
    let can_move_up = page_index > 0;
    let can_move_down = page_index + 1 < page_count;
    let name = RwSignal::new(summary.name.clone());
    let page_id = RwSignal::new(summary.id.clone().unwrap_or_default());
    let title = RwSignal::new(metadata.title.clone().unwrap_or_default());
    let description = RwSignal::new(metadata.description.clone().unwrap_or_default());
    let slug = RwSignal::new(metadata.slug.clone().unwrap_or_default());
    let canonical_url = RwSignal::new(metadata.canonical_url.clone().unwrap_or_default());
    let open_graph_title = RwSignal::new(metadata.open_graph_title.clone().unwrap_or_default());
    let open_graph_description =
        RwSignal::new(metadata.open_graph_description.clone().unwrap_or_default());
    let open_graph_image = RwSignal::new(metadata.open_graph_image.clone().unwrap_or_default());
    let no_index = RwSignal::new(metadata.no_index);
    let summary_for_apply = summary;

    view! {
        <form
            class="fly-page-properties"
            on:submit=move |event| {
                event.prevent_default();
                let metadata = PageMetadata {
                    title: Some(title.get_untracked()),
                    description: Some(description.get_untracked()),
                    slug: Some(slug.get_untracked()),
                    canonical_url: Some(canonical_url.get_untracked()),
                    open_graph_title: Some(open_graph_title.get_untracked()),
                    open_graph_description: Some(open_graph_description.get_untracked()),
                    open_graph_image: Some(open_graph_image.get_untracked()),
                    no_index: no_index.get_untracked(),
                    ..Default::default()
                };
                on_apply.run(PagePropertiesUpdate {
                    summary: summary_for_apply.clone(),
                    name: name.get_untracked().trim().to_string(),
                    page_id: page_id.get_untracked().trim().to_string(),
                    metadata,
                });
            }
        >
            <fieldset
                class="contents"
                disabled=!can_properties
                aria-disabled=(!can_properties).to_string()
                data-fly-capability="properties"
            >
            <label class="fly-page-properties__field">
                <span>{page_name_label}</span>
                <input
                    type="text"
                    prop:value=move || name.get()
                    on:input=move |event| name.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__field">
                <span>{page_id_label}</span>
                <input
                    type="text"
                    prop:value=move || page_id.get()
                    on:input=move |event| page_id.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__field">
                <span>{seo_title_label}</span>
                <input
                    type="text"
                    prop:value=move || title.get()
                    on:input=move |event| title.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__field">
                <span>{seo_description_label}</span>
                <textarea
                    prop:value=move || description.get()
                    on:input=move |event| description.set(event_target_value(&event))
                ></textarea>
            </label>
            <label class="fly-page-properties__field">
                <span>{slug_label}</span>
                <input
                    type="text"
                    prop:value=move || slug.get()
                    on:input=move |event| slug.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__field">
                <span>{canonical_label}</span>
                <input
                    type="text"
                    prop:value=move || canonical_url.get()
                    on:input=move |event| canonical_url.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__field">
                <span>{og_title_label}</span>
                <input
                    type="text"
                    prop:value=move || open_graph_title.get()
                    on:input=move |event| open_graph_title.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__field">
                <span>{og_description_label}</span>
                <textarea
                    prop:value=move || open_graph_description.get()
                    on:input=move |event| open_graph_description.set(event_target_value(&event))
                ></textarea>
            </label>
            <label class="fly-page-properties__field">
                <span>{og_image_label}</span>
                <input
                    type="text"
                    prop:value=move || open_graph_image.get()
                    on:input=move |event| open_graph_image.set(event_target_value(&event))
                />
            </label>
            <label class="fly-page-properties__check">
                <input
                    type="checkbox"
                    prop:checked=move || no_index.get()
                    on:change=move |event| no_index.set(event_target_checked(&event))
                />
                <span>{no_index_label}</span>
            </label>
            <div class="fly-page-properties__actions">
                <button type="submit" class="fly-page-properties__apply" disabled=!can_properties>
                    {apply_label}
                </button>
                {on_move.map(|on_move| {
                    let up_label = move_up_label.clone();
                    let down_label = move_down_label.clone();
                    view! {
                        <button
                            type="button"
                            class="fly-page-properties__move"
                            disabled=!can_move_up || !can_properties
                            on:click=move |_| on_move.run(-1)
                        >
                            {up_label}
                        </button>
                        <button
                            type="button"
                            class="fly-page-properties__move"
                            disabled=!can_move_down || !can_properties
                            on:click=move |_| on_move.run(1)
                        >
                            {down_label}
                        </button>
                    }
                })}
            </div>
            </fieldset>
        </form>
    }
}

/// Property editor for the selected component: tag, text content, arbitrary
/// attributes (with per-attribute removal), and one inline style property at a
/// time from the shared builtin style catalogue. Every accepted edit leaves as
/// a [`ComponentPropertyChange`]; the workspace maps it to
/// `EditorCommand::Patch` locally or to a `patch_component_property` envelope
/// in intent mode — the same contract the SSR inspector forms use. The two
/// sections honour `CapabilityState::properties` / `styles` independently.
#[component]
pub fn FlyComponentProperties(
    view: Option<ComponentPropertyView>,
    on_patch: Callback<ComponentPropertyChange>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let properties_label = messages.properties.clone();
    let styles_label = messages.styles.clone();
    let selected_label = messages.selected_component.clone();
    let no_selection_label = messages.no_selection.clone();
    let type_label = messages.component_type.clone();
    let tag_label = messages.tag_name.clone();
    let content_label = messages.content.clone();
    let attribute_name_label = messages.attribute_name.clone();
    let attribute_value_label = messages.attribute_value.clone();
    let attributes_label = messages.attributes.clone();
    let apply_label = messages.apply.clone();
    let clear_label = messages.clear.clone();
    let clear_label_for_list = messages.clear.clone();
    let style_property_label = messages.style_property.clone();
    let style_value_label = messages.style_value.clone();
    let can_properties = capabilities.map(|state| state.properties).unwrap_or(true);
    let can_styles = capabilities.map(|state| state.styles).unwrap_or(true);

    let component_id = view.as_ref().map(|view| view.id.clone());
    let component_type = view
        .as_ref()
        .map(|view| view.component_type.clone())
        .unwrap_or_default();
    let seeded_attributes = view
        .as_ref()
        .map(|view| view.attributes.clone())
        .unwrap_or_default();
    let seeded_tag = view
        .as_ref()
        .and_then(|view| view.tag_name.clone())
        .unwrap_or_default();
    let seeded_content = view
        .as_ref()
        .and_then(|view| view.content.clone())
        .unwrap_or_default();
    let seeded_style = view
        .as_ref()
        .map(|view| view.style.clone())
        .unwrap_or_default();
    let has_selection = component_id.is_some();
    let selected_display = component_id.clone().unwrap_or(no_selection_label);
    let tag_name = RwSignal::new(seeded_tag);
    let content_value = RwSignal::new(seeded_content);
    let attribute_name = RwSignal::new(String::new());
    let attribute_value = RwSignal::new(String::new());
    let style_property = RwSignal::new("padding".to_string());
    let style_error = RwSignal::new(Option::<String>::None);
    let initial_style_value = seeded_style
        .get("padding")
        .and_then(|value| match value {
            serde_json::Value::String(value) => Some(value.clone()),
            serde_json::Value::Number(value) => Some(value.to_string()),
            serde_json::Value::Bool(value) => Some(value.to_string()),
            _ => None,
        })
        .unwrap_or_default();
    let style_value = RwSignal::new(initial_style_value);
    let style_lookup = seeded_style.clone();
    let component_for_tag = component_id.clone();
    let component_for_content = component_id.clone();
    let attribute_error_label = attribute_name_label.clone();
    let component_for_attribute = component_id.clone();
    let component_for_style = component_id.clone();
    let descriptors = builtin_style_properties();

    view! {
        <section class="fly-component-properties">
            <h2>{properties_label}</h2>
            <dl class="fly-component-properties__summary">
                <div>
                    <dt>{selected_label}</dt>
                    <dd>{selected_display}</dd>
                </div>
                <div>
                    <dt>{type_label}</dt>
                    <dd>{component_type}</dd>
                </div>
            </dl>
            <fieldset
                class="contents"
                disabled=!can_properties || !has_selection
                aria-disabled=(!can_properties).to_string()
                data-fly-capability="properties"
            >
                <label class="fly-component-properties__field">
                    <span>{tag_label.clone()}</span>
                    <input
                        type="text"
                        aria-label=tag_label
                        prop:value=move || tag_name.get()
                        on:input=move |event| tag_name.set(event_target_value(&event))
                    />
                </label>
                <button
                    type="button"
                    class="fly-component-properties__apply"
                    on:click={
                        let component_id = component_for_tag.clone();
                        move |_| {
                            if let Some(component_id) = &component_id {
                                let value = tag_name.get_untracked();
                                on_patch.run(ComponentPropertyChange {
                                    component_id: component_id.clone(),
                                    kind: ComponentPropertyKind::Field,
                                    name: "tagName".to_string(),
                                    remove: value.trim().is_empty(),
                                    value,
                                });
                            }
                        }
                    }
                >
                    {apply_label.clone()}
                </button>
                <label class="fly-component-properties__field">
                    <span>{content_label.clone()}</span>
                    <textarea
                        aria-label=content_label
                        prop:value=move || content_value.get()
                        on:input=move |event| content_value.set(event_target_value(&event))
                    ></textarea>
                </label>
                <div class="fly-component-properties__row">
                    <button
                        type="button"
                        class="fly-component-properties__apply"
                        on:click={
                            let component_id = component_for_content.clone();
                            move |_| {
                                if let Some(component_id) = &component_id {
                                    on_patch.run(ComponentPropertyChange {
                                        component_id: component_id.clone(),
                                        kind: ComponentPropertyKind::Field,
                                        name: "content".to_string(),
                                        value: content_value.get_untracked(),
                                        remove: false,
                                    });
                                }
                            }
                        }
                    >
                        {apply_label.clone()}
                    </button>
                    <button
                        type="button"
                        class="fly-component-properties__clear"
                        on:click={
                            let component_id = component_for_content;
                            move |_| {
                                if let Some(component_id) = &component_id {
                                    on_patch.run(ComponentPropertyChange {
                                        component_id: component_id.clone(),
                                        kind: ComponentPropertyKind::Field,
                                        name: "content".to_string(),
                                        value: String::new(),
                                        remove: true,
                                    });
                                }
                            }
                        }
                    >
                        {clear_label.clone()}
                    </button>
                </div>
                <div class="fly-component-properties__attributes">
                    <h3>{attributes_label}</h3>
                    <label class="fly-component-properties__field">
                        <span>{attribute_name_label.clone()}</span>
                        <input
                            type="text"
                            aria-label=attribute_name_label
                            prop:value=move || attribute_name.get()
                            on:input=move |event| attribute_name.set(event_target_value(&event))
                        />
                    </label>
                    <label class="fly-component-properties__field">
                        <span>{attribute_value_label.clone()}</span>
                        <input
                            type="text"
                            aria-label=attribute_value_label
                            prop:value=move || attribute_value.get()
                            on:input=move |event| attribute_value.set(event_target_value(&event))
                        />
                    </label>
                    <button
                        type="button"
                        class="fly-component-properties__apply"
                        on:click={
                            let attribute_error_label = attribute_error_label.clone();
                            let component_id = component_for_attribute.clone();
                            move |_| {
                                let name = attribute_name.get_untracked().trim().to_string();
                                if name.is_empty() {
                                    style_error.set(Some(format!(
                                        "{attribute_error_label} must not be empty"
                                    )));
                                    return;
                                }
                                style_error.set(None);
                                if let Some(component_id) = &component_id {
                                    on_patch.run(ComponentPropertyChange {
                                        component_id: component_id.clone(),
                                        kind: ComponentPropertyKind::Attribute,
                                        name,
                                        value: attribute_value.get_untracked(),
                                        remove: false,
                                    });
                                    attribute_name.set(String::new());
                                    attribute_value.set(String::new());
                                }
                            }
                        }
                    >
                        {apply_label.clone()}
                    </button>
                    <ul class="fly-component-properties__attribute-list">
                        {seeded_attributes
                            .into_iter()
                            .map(|(name, value)| {
                                let component_id = component_for_attribute.clone();
                                let remove_name = name.clone();
                                let clear_accessible =
                                    format!("{clear_label_for_list}: {name}");
                                view! {
                                    <li>
                                        <code>{format!("{name}={value}")}</code>
                                        <button
                                            type="button"
                                            aria-label=clear_accessible
                                            on:click=move |_| {
                                                if let Some(component_id) = &component_id {
                                                    on_patch.run(ComponentPropertyChange {
                                                        component_id: component_id.clone(),
                                                        kind: ComponentPropertyKind::Attribute,
                                                        name: remove_name.clone(),
                                                        value: String::new(),
                                                        remove: true,
                                                    });
                                                }
                                            }
                                        >
                                            {clear_label_for_list.clone()}
                                        </button>
                                    </li>
                                }
                            })
                            .collect_view()}
                    </ul>
                </div>
            </fieldset>
            <fieldset
                class="contents"
                disabled=!can_styles || !has_selection
                aria-disabled=(!can_styles).to_string()
                data-fly-capability="styles"
            >
                <h3>{styles_label}</h3>
                <label class="fly-component-properties__field">
                    <span>{style_property_label.clone()}</span>
                    <select
                        aria-label=style_property_label
                        prop:value=move || style_property.get()
                        on:change=move |event| {
                            let property = event_target_value(&event);
                            let value = style_lookup
                                .get(&property)
                                .and_then(|value| match value {
                                    serde_json::Value::String(value) => Some(value.clone()),
                                    serde_json::Value::Number(value) => {
                                        Some(value.to_string())
                                    }
                                    serde_json::Value::Bool(value) => Some(value.to_string()),
                                    _ => None,
                                })
                                .unwrap_or_default();
                            style_property.set(property);
                            style_value.set(value);
                        }
                    >
                        {descriptors
                            .into_iter()
                            .map(|descriptor| {
                                view! {
                                    <option value=descriptor.property>
                                        {format!("{:?} · {}", descriptor.group, descriptor.label)}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </label>
                <label class="fly-component-properties__field">
                    <span>{style_value_label.clone()}</span>
                    <input
                        type="text"
                        aria-label=style_value_label
                        prop:value=move || style_value.get()
                        on:input=move |event| style_value.set(event_target_value(&event))
                    />
                </label>
                <div class="fly-component-properties__row">
                    <button
                        type="button"
                        class="fly-component-properties__apply"
                        on:click={
                            let component_id = component_for_style.clone();
                            move |_| {
                                if let Some(component_id) = &component_id {
                                    let property = style_property.get_untracked();
                                    let value = style_value.get_untracked();
                                    let remove = value.trim().is_empty();
                                    match style_patch([StyleEntry {
                                        property: property.clone(),
                                        value: value.clone(),
                                    }]) {
                                        Ok(_) => {
                                            style_error.set(None);
                                            on_patch.run(ComponentPropertyChange {
                                                component_id: component_id.clone(),
                                                kind: ComponentPropertyKind::Style,
                                                name: property,
                                                value,
                                                remove,
                                            });
                                        }
                                        Err(errors) => {
                                            style_error.set(Some(
                                                errors
                                                    .into_iter()
                                                    .map(|error| {
                                                        format!(
                                                            "{}: {}",
                                                            error.property, error.message
                                                        )
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join("; "),
                                            ));
                                        }
                                    }
                                }
                            }
                        }
                    >
                        {apply_label.clone()}
                    </button>
                    <button
                        type="button"
                        class="fly-component-properties__clear"
                        on:click={
                            let component_id = component_for_style;
                            move |_| {
                                if let Some(component_id) = &component_id {
                                    on_patch.run(ComponentPropertyChange {
                                        component_id: component_id.clone(),
                                        kind: ComponentPropertyKind::Style,
                                        name: style_property.get_untracked(),
                                        value: String::new(),
                                        remove: true,
                                    });
                                }
                            }
                        }
                    >
                        {clear_label}
                    </button>
                </div>
                {move || {
                    style_error
                        .get()
                        .map(|message| {
                            view! {
                                <p class="fly-component-properties__error" role="alert">
                                    {message}
                                </p>
                            }
                        })
                }}
            </fieldset>
        </section>
    }
}

/// Document asset catalogue panel: upsert by id/URL, remove, and apply an
/// asset to the selected component's `src` attribute. Edits leave as typed
/// callbacks; the workspace turns them into `EditorCommand::Asset` locally or
/// `upsert_asset`/`remove_asset`/`select_asset` envelopes in intent mode — the
/// contracts the admin SSR asset forms use. (Host media-library provider
/// browsing stays a host panel: it needs the host's provider port, which is
/// deliberately not part of the neutral workspace.)
#[component]
pub fn FlyAssets(
    assets: Vec<(String, Option<String>, String)>,
    selected_component: Option<String>,
    on_upsert: Callback<(Option<String>, String)>,
    on_remove: Callback<String>,
    on_apply: Callback<(String, String)>,
    #[prop(optional_no_strip)] capabilities: Option<CapabilityState>,
    #[prop(optional)] messages: Option<EditorMessages>,
) -> impl IntoView {
    let messages = messages.unwrap_or_default();
    let assets_label = messages.assets.clone();
    let asset_id_label = messages.asset_id.clone();
    let asset_url_label = messages.asset_url.clone();
    let add_label = messages.add_asset.clone();
    let use_label = messages.use_asset.clone();
    let remove_label = messages.remove.clone();
    let can_assets = capabilities.map(|state| state.assets).unwrap_or(true);
    let can_apply = capabilities.map(|state| state.properties).unwrap_or(true);
    let has_selection = selected_component.is_some();
    let selected_for_apply = selected_component;
    let asset_id = RwSignal::new(String::new());
    let asset_url = RwSignal::new(String::new());

    view! {
        <section class="fly-assets">
            <h2>{assets_label}</h2>
            <fieldset
                class="contents"
                disabled=!can_assets
                aria-disabled=(!can_assets).to_string()
                data-fly-capability="assets"
            >
                <label class="fly-assets__field">
                    <span>{asset_id_label.clone()}</span>
                    <input
                        type="text"
                        aria-label=asset_id_label
                        prop:value=move || asset_id.get()
                        on:input=move |event| asset_id.set(event_target_value(&event))
                    />
                </label>
                <label class="fly-assets__field">
                    <span>{asset_url_label.clone()}</span>
                    <input
                        type="text"
                        aria-label=asset_url_label
                        prop:value=move || asset_url.get()
                        on:input=move |event| asset_url.set(event_target_value(&event))
                    />
                </label>
                <button
                    type="button"
                    class="fly-assets__add"
                    on:click=move |_| {
                        let source = asset_url.get_untracked().trim().to_string();
                        if !source.is_empty() {
                            let id = asset_id.get_untracked().trim().to_string();
                            on_upsert.run(((!id.is_empty()).then_some(id), source));
                            asset_id.set(String::new());
                            asset_url.set(String::new());
                        }
                    }
                >
                    {add_label}
                </button>
            </fieldset>
            <ul class="fly-assets__list">
                {assets
                    .into_iter()
                    .map(|(id, name, source)| {
                        let display = name.clone().unwrap_or_else(|| id.clone());
                        let remove_id = id.clone();
                        let apply_id = id.clone();
                        let selected_component = selected_for_apply.clone();
                        view! {
                            <li>
                                <div class="fly-assets__name">{display}</div>
                                <div class="fly-assets__source">{source}</div>
                                <div class="fly-assets__row">
                                    <button
                                        type="button"
                                        disabled=!can_apply || !has_selection
                                        on:click=move |_| {
                                            if let Some(component_id) = &selected_component {
                                                on_apply.run((
                                                    component_id.clone(),
                                                    apply_id.clone(),
                                                ));
                                            }
                                        }
                                    >
                                        {use_label.clone()}
                                    </button>
                                    <button
                                        type="button"
                                        class="fly-assets__remove"
                                        disabled=!can_assets
                                        on:click=move |_| on_remove.run(remove_id.clone())
                                    >
                                        {remove_label.clone()}
                                    </button>
                                </div>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        </section>
    }
}

/// Immutable identity of the controlled Page Builder snapshot that produced a workspace intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceIntentContext {
    pub page_id: String,
    pub revision: String,
    pub project_hash: String,
    pub command_sequence: u64,
}

fn bind_workspace_intent_context(
    envelope: BrowserIntentEnvelope,
    context: WorkspaceIntentContext,
) -> BrowserIntentEnvelope {
    envelope
        .with_page_context(
            Some(context.page_id),
            Some(context.revision),
            Some(context.project_hash),
        )
        .with_command_sequence(context.command_sequence)
}

/// Full editor workspace: palette, page tabs (switch, create, remove), page properties (rename, SEO, move), layer tree, canvas preview, design-token editor, and undo/redo, wired to a
/// `FlyEditor` + `FlyUiStateMachine` held in local signals.
///
/// The host passes the initial document and an `on_change` callback that fires with the
/// new document after every accepted command; persistence, permissions, and transport
/// remain the host's business (AGENTS/FFA boundary). Registries default to the builtins;
/// hosts with provider blocks pass their own through `registries`. When the host also
/// passes a `contribution_assembly`, the palette is restricted by contribution access —
/// namespaced provider blocks appear (and insert) only when an active contribution
/// declares them, the same policy the page-builder admin enforces.
///
/// Panel labels come from `messages`: the host resolves an
/// [`EditorMessages`](fly_ui::EditorMessages) from its own message catalog for the
/// current locale (English by default), keeping the adapters platform-neutral.
///
/// When the host passes `on_intent`, hydrated wasm-client builds use typed callbacks
/// against the authoritative controller. Before hydration, the default SSR workspace keeps
/// controls with a browser transport: palette/layer selection, undo/redo, and named theme/style
/// intent forms. Mode toggles and page, component-property, asset and inline-preview panels that
/// require Leptos event handlers stay hidden until hydration; the Page Builder host supplies
/// their SSR equivalents outside this workspace. The browser adapter yields mutation ownership
/// to Leptos after hydration, preventing the same action from being submitted twice.
#[component]
pub fn FlyEditorWorkspace(
    document: ProjectDocument,
    #[prop(optional)] registries: Option<RegistrySet>,
    #[prop(optional_no_strip)] contribution_assembly: Option<ContributionAssemblyResult>,
    #[prop(optional)] instance_id: Option<String>,
    #[prop(optional)] on_intent: Option<Callback<BrowserIntentEnvelope>>,
    #[prop(optional)] on_change: Option<Callback<ProjectDocument>>,
    #[prop(optional)] on_error: Option<Callback<String>>,
    #[prop(optional)] messages: Option<EditorMessages>,
    #[prop(optional)] initial_page: Option<usize>,
    #[prop(optional)] capabilities: Option<CapabilityState>,
    /// Consumer-controlled editor state. These signals are intentionally
    /// separate from standalone document props: only an intent-mode host owns
    /// authoritative changes and the local FlyEditor remains independent.
    #[prop(optional_no_strip)]
    controlled_document: Option<Signal<ProjectDocument>>,
    #[prop(optional_no_strip)] controlled_selection: Option<Signal<Option<String>>>,
    #[prop(optional_no_strip)] controlled_page: Option<Signal<usize>>,
    #[prop(optional_no_strip)] controlled_can_undo: Option<Signal<bool>>,
    #[prop(optional_no_strip)] controlled_can_redo: Option<Signal<bool>>,
    #[prop(optional_no_strip)] controlled_capabilities: Option<Signal<CapabilityState>>,
    /// Page/revision/hash identity attached to every typed intent from this controlled projection.
    #[prop(optional_no_strip)]
    intent_context: Option<Signal<WorkspaceIntentContext>>,
    /// CSP nonce for the inline styles the workspace renders; see [`FlyCanvasPreview`].
    #[prop(optional_no_strip)]
    csp_nonce: Option<String>,
) -> impl IntoView {
    let on_intent = on_intent.map(|callback| {
        Callback::new(move |envelope: BrowserIntentEnvelope| {
            let envelope = if let Some(context) = intent_context.as_ref() {
                bind_workspace_intent_context(envelope, context.get_untracked())
            } else {
                envelope
            };
            callback.run(envelope);
        })
    });
    let section_symbol = document.document_kind() == DocumentKind::SectionSymbol;
    let isolated_definition =
        section_symbol || document.document_kind() == DocumentKind::StarterPreset;
    let messages = messages.unwrap_or_default();
    let workspace_title = messages.workspace_title.clone();
    let workspace_csp_nonce = csp_nonce.filter(|nonce| !nonce.trim().is_empty());
    let toolbar_label = messages.toolbar.clone();
    let undo_label = messages.undo.clone();
    let redo_label = messages.redo.clone();
    let edit_label = messages.edit.clone();
    let preview_label = messages.preview.clone();
    let active_page = RwSignal::new(initial_page.unwrap_or(0));
    let interactive_mode = RwSignal::new(true);
    let registries = registries.unwrap_or_else(RegistrySet::with_builtins);
    let summary_assembly = contribution_assembly.clone();
    let palette_access = PaletteBlockAccess::from_optional_assembly(contribution_assembly.as_ref());
    let mut blocks = palette_block_items_with_access(&registries, &palette_access);
    if isolated_definition {
        blocks.retain(|block| block.id != "page_content_slot");
    }
    let intent_instance = instance_id.unwrap_or_else(|| "fly-workspace".to_string());
    let controlled_registries = registries.clone();
    let editor = RwSignal::new(FlyEditor::new(document, registries));
    // Page tabs must follow changes to the document, not the original prop.
    let page_summaries = Memo::new(move |_| editor.with(|ed| ed.document().page_summaries()));
    let ui = RwSignal::new(FlyUiStateMachine::new(Presentation::Full));
    let effective_capabilities = Signal::derive(move || {
        controlled_capabilities
            .map(|source| source.get())
            .or(capabilities)
            .unwrap_or_else(CapabilityState::full)
    });

    if let Some(authoritative) = controlled_document.filter(|_| on_intent.is_some()) {
        // A Page Builder host owns persistence, selection and active-page state.
        // Reconcile those signals without remounting the entire workspace:
        // remounting would lose its viewport/mode/focus on every typed intent.
        Effect::new(move |_| {
            let next_document = authoritative.get();
            let next_selection = controlled_selection.map(|signal| signal.get());
            let next_page = controlled_page.map(|signal| signal.get());
            let document_changed = editor.with_untracked(|ed| ed.document() != &next_document);
            if document_changed {
                let mut replacement = FlyEditor::new(next_document, controlled_registries.clone());
                if let Some(selection) = next_selection
                    && let Err(error) = replacement.apply(EditorCommand::Select {
                        component_id: selection,
                    })
                {
                    report_workspace_error(
                        on_error,
                        "Synchronize selected component failed",
                        &error,
                    );
                }
                editor.set(replacement);
            } else if let Some(selection) = next_selection {
                let previous = editor.with_untracked(|ed| ed.selection().map(ToString::to_string));
                if previous != selection {
                    match editor.try_update(|ed| {
                        ed.apply(EditorCommand::Select {
                            component_id: selection,
                        })
                    }) {
                        Some(Ok(_)) => {}
                        Some(Err(error)) => report_workspace_error(
                            on_error,
                            "Synchronize selected component failed",
                            &error,
                        ),
                        None => report_workspace_error_raw(
                            on_error,
                            "Synchronize selected component failed: editor signal unavailable",
                        ),
                    }
                }
            }
            if let Some(page_index) = next_page
                && active_page.get_untracked() != page_index
            {
                active_page.set(page_index);
            }
        });
    }

    // Intent mode only: the drag is completed by a `drop` intent, which needs the host's
    // intent transport and canvas geometry. A local-document workspace has neither.
    let drag_access = palette_access.clone();
    let drag_instance = intent_instance.clone();
    let on_begin_drag = on_intent.map(|on_intent| {
        Callback::new(move |block_id: String| {
            if !drag_access.allows(&block_id) {
                return;
            }
            on_intent.run(BrowserIntentEnvelope::begin_palette_drag(
                &drag_instance,
                &block_id,
            ));
        })
    });

    let palette_editor = editor;
    let palette_ui = ui;
    let insert_instance = intent_instance.clone();
    let on_insert = Callback::new(move |block_id: String| {
        if !palette_access.allows(&block_id) {
            return;
        }
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::insert_block(
                &insert_instance,
                &block_id,
            ));
            return;
        }
        let template = palette_editor.with(|editor| {
            editor
                .registries()
                .blocks
                .get(block_id.as_str())
                .map(|block| block.component.clone())
        });
        if let Some(component) = template {
            let apply_result = palette_editor.try_update(|editor| {
                editor.apply(fly::EditorCommand::Insert {
                    parent_id: None,
                    index: usize::MAX,
                    component,
                })
            });
            match apply_result {
                Some(Ok(_)) => {
                    if let Some(on_change) = on_change {
                        palette_editor.with(|editor| on_change.run(editor.document().clone()));
                    }
                    palette_ui.update(|machine| {
                        if let Err(error) =
                            machine.dispatch(UiIntent::ReplaceDiagnostics(Vec::new()))
                        {
                            report_ui_error(on_error, "Clear diagnostics failed", &error);
                        }
                    });
                }
                Some(Err(error)) => {
                    report_workspace_error(on_error, "Insert block failed", &error);
                }
                None => {
                    report_workspace_error_raw(
                        on_error,
                        "Insert block failed: editor signal unavailable",
                    );
                }
            }
        }
    });

    let activate_instance = intent_instance.clone();
    let activate_ui = ui;
    let activate_editor = editor;
    let on_activate = Callback::new(move |page_index: usize| {
        let page_id = activate_editor.with(|editor| {
            editor
                .document()
                .page_summaries()
                .into_iter()
                .find(|page| page.index == page_index)
                .and_then(|page| page.id)
        });
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::activate_page(
                &activate_instance,
                page_index,
                page_id.as_deref(),
            ));
            return;
        }
        active_page.set(page_index);
        activate_ui.update(|machine| {
            if let Err(error) = machine.dispatch(UiIntent::ActivatePage {
                page_id,
                page_index,
            }) {
                report_ui_error(on_error, "Activate page failed", &error);
            }
        });
    });

    let untitled_page_label = messages.untitled_page.clone();
    let add_editor = editor;
    let add_ui = ui;
    let add_instance = intent_instance.clone();
    let on_add_page = Callback::new(move |name: String| {
        let name = name.trim().to_string();
        let name = if name.is_empty() {
            untitled_page_label.clone()
        } else {
            name
        };
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::create_page(&add_instance, &name));
            return;
        }
        let (page_id, page_index) = add_editor.with(|editor| {
            let document = editor.document();
            (
                document.suggest_page_id(&name),
                document.project().pages.len(),
            )
        });
        let apply_result = add_editor.try_update(|editor| {
            editor.apply(EditorCommand::Page {
                command: PageCommand::Add {
                    index: page_index,
                    page: Box::new(blank_page(page_id.clone(), name.clone())),
                },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                active_page.set(page_index);
                add_ui.update(|machine| {
                    if let Err(error) = machine.dispatch(UiIntent::ActivatePage {
                        page_id: Some(page_id),
                        page_index,
                    }) {
                        report_ui_error(on_error, "Activate page failed", &error);
                    }
                });
                if let Some(on_change) = on_change {
                    add_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Add page failed", &error);
            }
            None => {
                report_workspace_error_raw(on_error, "Add page failed: editor signal unavailable");
            }
        }
    });

    let remove_editor = editor;
    let remove_instance = intent_instance.clone();
    let on_remove_page = Callback::new(move |page_index: usize| {
        if let Some(on_intent) = on_intent {
            let page_id = remove_editor.with(|editor| {
                editor
                    .document()
                    .page_summaries()
                    .into_iter()
                    .find(|page| page.index == page_index)
                    .and_then(|page| page.id)
            });
            on_intent.run(BrowserIntentEnvelope::remove_page(
                &remove_instance,
                page_index,
                page_id.as_deref(),
            ));
            return;
        }
        let apply_result = remove_editor.try_update(|editor| {
            editor.apply(EditorCommand::Page {
                command: PageCommand::Remove {
                    locator: PageLocator::by_index(page_index),
                },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                let remaining =
                    remove_editor.with(|editor| editor.document().project().pages.len());
                let current = active_page.get_untracked();
                let clamped = if remaining == 0 {
                    0
                } else if page_index < current {
                    current.saturating_sub(1)
                } else if current >= remaining {
                    remaining - 1
                } else {
                    current
                };
                active_page.set(clamped);
                if let Some(on_change) = on_change {
                    remove_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Remove page failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Remove page failed: editor signal unavailable",
                );
            }
        }
    });

    let properties_editor = editor;
    let properties_instance = intent_instance.clone();
    let on_apply_page_properties = Callback::new(move |update: PagePropertiesUpdate| {
        if let Some(on_intent) = on_intent {
            let metadata = serde_json::to_value(update.metadata.normalized())
                .unwrap_or(serde_json::Value::Null);
            on_intent.run(BrowserIntentEnvelope::page_properties(
                &properties_instance,
                update.summary.index,
                update.summary.id.as_deref(),
                &update.name,
                (!update.page_id.is_empty()).then_some(update.page_id.as_str()),
                metadata,
            ));
            return;
        }
        let mut fields = update.metadata.normalized().into_page_patch().fields;
        if !update.name.is_empty() {
            fields.insert(
                "name".to_string(),
                serde_json::Value::String(update.name.clone()),
            );
        }
        if !update.page_id.is_empty() {
            fields.insert(
                "id".to_string(),
                serde_json::Value::String(update.page_id.clone()),
            );
        }
        let apply_result = properties_editor.try_update(|editor| {
            editor.apply(EditorCommand::Page {
                command: PageCommand::Patch {
                    locator: PageLocator::by_index(update.summary.index),
                    patch: PagePatch {
                        fields,
                        ..PagePatch::default()
                    },
                },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                if let Some(on_change) = on_change {
                    properties_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Save page properties failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Save page properties failed: editor signal unavailable",
                );
            }
        }
    });

    let patch_editor = editor;
    let patch_instance = intent_instance.clone();
    let on_patch_property = Callback::new(move |change: ComponentPropertyChange| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::patch_component_property(
                &patch_instance,
                &change.component_id,
                change.kind.as_str(),
                &change.name,
                &change.value,
                change.remove,
            ));
            return;
        }
        let mut patch = fly::ComponentPatch::default();
        match change.kind {
            ComponentPropertyKind::Field => {
                if change.remove {
                    patch.remove_fields.push(change.name.clone());
                } else {
                    patch.fields.insert(
                        change.name.clone(),
                        serde_json::Value::String(change.value.clone()),
                    );
                }
            }
            ComponentPropertyKind::Attribute => {
                if change.remove {
                    patch.remove_attributes.push(change.name.clone());
                } else {
                    patch.attributes.insert(
                        change.name.clone(),
                        serde_json::Value::String(change.value.clone()),
                    );
                }
            }
            ComponentPropertyKind::Style => {
                let mut style = serde_json::Map::new();
                style.insert(
                    change.name.clone(),
                    if change.remove {
                        serde_json::Value::Null
                    } else {
                        serde_json::Value::String(change.value.clone())
                    },
                );
                patch.style = Some(serde_json::Value::Object(style));
            }
        }
        let apply_result = patch_editor.try_update(|editor| {
            editor.apply(fly::EditorCommand::Patch {
                component_id: change.component_id.clone(),
                patch,
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                if let Some(on_change) = on_change {
                    patch_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Save component property failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Save component property failed: editor signal unavailable",
                );
            }
        }
    });

    let canvas_patch_handler = on_patch_property;
    let on_canvas_patch_content = Callback::new(move |(component_id, text): (String, String)| {
        canvas_patch_handler.run(ComponentPropertyChange {
            component_id,
            kind: ComponentPropertyKind::Field,
            name: "content".to_string(),
            value: text,
            remove: false,
        });
    });

    let asset_editor = editor;
    let asset_instance = intent_instance.clone();
    let asset_remove_instance = intent_instance.clone();
    let asset_apply_instance = intent_instance.clone();
    let preview_ui = ui;
    let preview_width = RwSignal::new(None::<u32>);
    let on_preview_breakpoint = Callback::new(move |breakpoint_id: String| {
        preview_ui.update(|machine| {
            let current = machine.state.viewport;
            if let Some(next) = preview_viewport_for_breakpoint(&breakpoint_id, current) {
                if let Err(error) = machine.dispatch(UiIntent::SetViewport(next)) {
                    report_ui_error(on_error, "Set viewport failed", &error);
                }
                preview_width.set(Some(machine.state.viewport.width));
            }
        });
    });
    let on_upsert_style = Callback::new({
        let intent_instance = intent_instance.clone();
        let apply_editor = editor;
        move |change: ScopedStyleChange| {
            if change.component_id.trim().is_empty() {
                return;
            }
            if let Some(on_intent) = on_intent {
                let (scope_kind, scope_value) = match &change.scope {
                    fly::StyleRuleScope::Media { query } => ("media", query.clone()),
                    fly::StyleRuleScope::State { pseudo } => ("state", pseudo.clone()),
                    _ => return,
                };
                on_intent.run(BrowserIntentEnvelope::upsert_style_rule(
                    intent_instance.clone(),
                    change.component_id.as_str(),
                    scope_kind,
                    scope_value.as_str(),
                    change.property.as_str(),
                    change.value.as_str(),
                    change.remove,
                ));
                return;
            }
            let entry = fly_ui::StyleEntry {
                property: change.property.clone(),
                value: if change.remove {
                    String::new()
                } else {
                    change.value.clone()
                },
            };
            let Ok(patch) = style_patch([entry]) else {
                report_workspace_error_raw(on_error, "Scoped style validation failed");
                return;
            };
            let mut declarations = patch
                .style
                .and_then(|style| style.as_object().cloned())
                .unwrap_or_default();
            if change.remove {
                declarations.remove(change.property.as_str());
            }
            let apply_result = apply_editor.try_update(|editor| {
                editor.apply(fly::EditorCommand::StyleRule {
                    command: fly::StyleRuleCommand::UpsertComponentRule {
                        component_id: change.component_id.clone(),
                        scope: change.scope.clone(),
                        declarations,
                        remove_properties: patch.remove_style_properties,
                    },
                })
            });
            match apply_result {
                Some(Ok(_)) => {
                    if let (Some(on_change), Some(document)) = (
                        on_change,
                        apply_editor.try_with(|editor| editor.document().clone()),
                    ) {
                        on_change.run(document);
                    }
                }
                Some(Err(error)) => {
                    report_workspace_error(on_error, "Save scoped style failed", &error);
                }
                None => {
                    report_workspace_error_raw(
                        on_error,
                        "Save scoped style failed: editor signal unavailable",
                    );
                }
            }
        }
    });
    let on_upsert_asset = Callback::new(move |(asset_id, source): (Option<String>, String)| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::upsert_asset(
                &asset_instance,
                asset_id.as_deref(),
                &source,
                None,
            ));
            return;
        }
        let asset = match &asset_id {
            Some(asset_id) => serde_json::json!({ "id": asset_id, "src": source }),
            None => serde_json::json!({ "src": source }),
        };
        let apply_result = asset_editor.try_update(|editor| {
            editor.apply(EditorCommand::Asset {
                command: AssetCommand::Upsert { asset },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                if let Some(on_change) = on_change {
                    asset_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Save asset failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Save asset failed: editor signal unavailable",
                );
            }
        }
    });
    let on_remove_asset = Callback::new(move |asset_id: String| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::remove_asset(
                &asset_remove_instance,
                &asset_id,
            ));
            return;
        }
        let apply_result = asset_editor.try_update(|editor| {
            editor.apply(EditorCommand::Asset {
                command: AssetCommand::Remove { asset_id },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                if let Some(on_change) = on_change {
                    asset_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Remove asset failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Remove asset failed: editor signal unavailable",
                );
            }
        }
    });
    let on_apply_asset = Callback::new(move |(component_id, asset_id): (String, String)| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::select_asset(
                &asset_apply_instance,
                &component_id,
                &asset_id,
                "src",
            ));
            return;
        }
        let source = asset_editor.with(|editor| {
            AssetCatalog::from_document(editor.document())
                .assets
                .into_iter()
                .find(|asset| asset.id == asset_id)
                .map(|asset| asset.source)
        });
        if let Some(source) = source {
            let apply_result = asset_editor.try_update(|editor| {
                editor.apply(fly::EditorCommand::Patch {
                    component_id: component_id.clone(),
                    patch: fly::ComponentPatch {
                        attributes: serde_json::Map::from_iter([(
                            "src".to_string(),
                            serde_json::Value::String(source),
                        )]),
                        ..fly::ComponentPatch::default()
                    },
                })
            });
            match apply_result {
                Some(Ok(_)) => {
                    if let Some(on_change) = on_change {
                        asset_editor.with(|editor| on_change.run(editor.document().clone()));
                    }
                }
                Some(Err(error)) => {
                    report_workspace_error(on_error, "Apply asset failed", &error);
                }
                None => {
                    report_workspace_error_raw(
                        on_error,
                        "Apply asset failed: editor signal unavailable",
                    );
                }
            }
        }
    });

    let move_editor = editor;
    let move_instance = intent_instance.clone();
    let on_move_page = Callback::new(move |delta: i32| {
        let current = active_page.get_untracked();
        let (page_id, target) = move_editor.with(|editor| {
            let summaries = editor.document().page_summaries();
            let page_id = summaries.get(current).and_then(|page| page.id.clone());
            let target = if delta < 0 {
                current.saturating_sub(1)
            } else {
                (current + 2).min(summaries.len())
            };
            (page_id, target)
        });
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::move_page(
                &move_instance,
                current,
                page_id.as_deref(),
                target,
            ));
            return;
        }
        let apply_result = move_editor.try_update(|editor| {
            editor.apply(EditorCommand::Page {
                command: PageCommand::Move {
                    locator: PageLocator::by_index(current),
                    index: target,
                },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                let new_active = if delta < 0 {
                    current.saturating_sub(1)
                } else {
                    current + 1
                };
                active_page.set(new_active);
                if let Some(on_change) = on_change {
                    move_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Move page failed", &error);
            }
            None => {
                report_workspace_error_raw(on_error, "Move page failed: editor signal unavailable");
            }
        }
    });

    let theme_editor = editor;
    let theme_upsert_instance = intent_instance.clone();
    let on_token_upsert = Callback::new(move |token: DesignToken| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::set_theme_token(
                &theme_upsert_instance,
                &token.name,
                &token.value,
            ));
            return;
        }
        let apply_result = theme_editor.try_update(|editor| {
            editor.apply(EditorCommand::Theme {
                command: ThemeCommand::Upsert { token },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                if let Some(on_change) = on_change {
                    theme_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Save design token failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Save design token failed: editor signal unavailable",
                );
            }
        }
    });
    let theme_remove_editor = editor;
    let theme_remove_instance = intent_instance.clone();
    let on_token_remove = Callback::new(move |name: String| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::remove_theme_token(
                &theme_remove_instance,
                &name,
            ));
            return;
        }
        let apply_result = theme_remove_editor.try_update(|editor| {
            editor.apply(EditorCommand::Theme {
                command: ThemeCommand::Remove { name },
            })
        });
        match apply_result {
            Some(Ok(_)) => {
                if let Some(on_change) = on_change {
                    theme_remove_editor.with(|editor| on_change.run(editor.document().clone()));
                }
            }
            Some(Err(error)) => {
                report_workspace_error(on_error, "Remove design token failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Remove design token failed: editor signal unavailable",
                );
            }
        }
    });

    let layers_editor = editor;
    let select_instance = intent_instance.clone();
    let on_select = Callback::new(move |component_id: Option<String>| {
        if let Some(on_intent) = on_intent {
            on_intent.run(BrowserIntentEnvelope::select(
                &select_instance,
                component_id.as_deref(),
            ));
            return;
        }
        let apply_result = layers_editor
            .try_update(|editor| editor.apply(fly::EditorCommand::Select { component_id }));
        match apply_result {
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                report_workspace_error(on_error, "Select component failed", &error);
            }
            None => {
                report_workspace_error_raw(
                    on_error,
                    "Select component failed: editor signal unavailable",
                );
            }
        }
    });

    // The properties form is fed through a memo so it is only re-created when
    // the *page itself* (summary or metadata) actually changes: unrelated
    // document mutations publish nothing new, and unsubmitted form edits are
    // never clobbered by an insert/undo elsewhere in the workspace.
    let properties_snapshot = Memo::new(move |_| {
        let active = active_page.get();
        editor.with(|editor| {
            let summaries = editor.document().page_summaries();
            let summary = summaries
                .get(active)
                .cloned()
                .or_else(|| summaries.first().cloned());
            let metadata = summary
                .as_ref()
                .and_then(|summary| editor.document().project().pages.get(summary.index))
                .map(PageMetadata::from_page)
                .unwrap_or_default();
            (summary, metadata, summaries.len())
        })
    });

    let asset_snapshot = Memo::new(move |_| {
        editor.with(|editor| {
            AssetCatalog::from_document(editor.document())
                .assets
                .into_iter()
                .map(|asset| (asset.id, asset.name, asset.source))
                .collect::<Vec<_>>()
        })
    });
    let selection_snapshot = Memo::new(move |_| {
        editor.with(|editor| {
            selected_workspace_component(editor, section_symbol)
                .and_then(|selected| component_property_view(editor.document(), selected))
        })
    });

    let theme_messages = messages.clone();
    let tabs_messages = messages.clone();
    let properties_messages = messages.clone();
    let component_messages = messages.clone();
    let asset_messages = messages.clone();
    let panel_messages = messages;
    let undo_editor = editor;
    let redo_editor = editor;
    let undo_instance = intent_instance.clone();
    let redo_instance = intent_instance.clone();
    let shortcut_editor = editor;
    let shortcut_instance = intent_instance;

    let on_workspace_keydown = move |event: leptos::ev::KeyboardEvent| {
        #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
        {
            use fly_web::{prevent_editor_shortcut_default, shortcut_from_event};
            if let Some(shortcut) = shortcut_from_event(&event) {
                prevent_editor_shortcut_default(&event, shortcut);
                match shortcut {
                    fly_ui::EditorShortcut::Undo => {
                        if let Some(on_intent) = on_intent {
                            on_intent.run(BrowserIntentEnvelope::undo(&shortcut_instance));
                        } else {
                            let undo_result = shortcut_editor.try_update(|e| e.undo().map(|_| ()));
                            match undo_result {
                                Some(Ok(())) => {
                                    if let Some(on_change) = on_change {
                                        shortcut_editor
                                            .with(|e| on_change.run(e.document().clone()));
                                    }
                                }
                                Some(Err(error)) => {
                                    report_workspace_error(on_error, "Undo failed", &error);
                                }
                                None => {
                                    report_workspace_error_raw(
                                        on_error,
                                        "Undo failed: editor signal unavailable",
                                    );
                                }
                            }
                        }
                    }
                    fly_ui::EditorShortcut::Redo => {
                        if let Some(on_intent) = on_intent {
                            on_intent.run(BrowserIntentEnvelope::redo(&shortcut_instance));
                        } else {
                            let redo_result = shortcut_editor.try_update(|e| e.redo().map(|_| ()));
                            match redo_result {
                                Some(Ok(())) => {
                                    if let Some(on_change) = on_change {
                                        shortcut_editor
                                            .with(|e| on_change.run(e.document().clone()));
                                    }
                                }
                                Some(Err(error)) => {
                                    report_workspace_error(on_error, "Redo failed", &error);
                                }
                                None => {
                                    report_workspace_error_raw(
                                        on_error,
                                        "Redo failed: editor signal unavailable",
                                    );
                                }
                            }
                        }
                    }
                    fly_ui::EditorShortcut::DeleteSelection => {
                        if let Some(component_id) = shortcut_editor.with(|e| {
                            selected_workspace_component(e, section_symbol).map(str::to_owned)
                        }) {
                            if let Some(on_intent) = on_intent {
                                on_intent.run(BrowserIntentEnvelope::remove_selected(
                                    &shortcut_instance,
                                ));
                            } else {
                                let apply_result = shortcut_editor.try_update(|e| {
                                    e.apply(fly::EditorCommand::Remove { component_id })
                                });
                                match apply_result {
                                    Some(Ok(_)) => {
                                        if let Some(on_change) = on_change {
                                            shortcut_editor
                                                .with(|e| on_change.run(e.document().clone()));
                                        }
                                    }
                                    Some(Err(error)) => {
                                        report_workspace_error(
                                            on_error,
                                            "Delete component failed",
                                            &error,
                                        );
                                    }
                                    None => {
                                        report_workspace_error_raw(
                                            on_error,
                                            "Delete component failed: editor signal unavailable",
                                        );
                                    }
                                }
                            }
                        }
                    }
                    fly_ui::EditorShortcut::Cancel => {
                        on_select.run(None);
                    }
                    fly_ui::EditorShortcut::Duplicate => {
                        if let Some(component_id) = shortcut_editor.with(|e| {
                            selected_workspace_component(e, section_symbol).map(str::to_owned)
                        }) {
                            if let Some(on_intent) = on_intent {
                                on_intent.run(BrowserIntentEnvelope::duplicate(&shortcut_instance));
                            } else {
                                let apply_result = shortcut_editor.try_update(|e| {
                                    e.duplicate_component_as_sibling(&component_id)
                                });
                                match apply_result {
                                    Some(Ok(_)) => {
                                        if let Some(on_change) = on_change {
                                            shortcut_editor
                                                .with(|e| on_change.run(e.document().clone()));
                                        }
                                    }
                                    Some(Err(error)) => {
                                        report_workspace_error(
                                            on_error,
                                            "Duplicate component failed",
                                            &error,
                                        );
                                    }
                                    None => {
                                        report_workspace_error_raw(
                                            on_error,
                                            "Duplicate component failed: editor signal unavailable",
                                        );
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        #[cfg(not(all(target_arch = "wasm32", feature = "wasm-client")))]
        {
            let _ = (&event, &shortcut_editor, &shortcut_instance);
        }
    };

    let palette_messages = theme_messages.clone();
    let has_intent_transport = on_intent.is_some();
    let wasm_hydrated = RwSignal::new(false);
    #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
    Effect::new(move |_| wasm_hydrated.set(true));

    view! {
        <section
            class="fly-editor fly-editor--full"
            role="application"
            aria-label=workspace_title
            tabindex="0"
            data-fly-wasm-hydrated=move || if wasm_hydrated.get() { "true" } else { "false" }
            on:keydown=on_workspace_keydown
        >
            <div
                class="fly-editor__toolbar"
                data-fly-ssr-only="true"
                hidden=move || !wasm_hydrated.get() && !has_intent_transport
                role="toolbar"
                aria-label=toolbar_label
            >
                <button
                    type="button"
                    data-fly-action=has_intent_transport.then_some("intent:undo")
                    disabled=move || {
                        !effective_capabilities.get().history
                            || if on_intent.is_some() {
                                controlled_can_undo.is_some_and(|signal| !signal.get())
                            } else {
                                !undo_editor.with(|editor| editor.history().can_undo())
                            }
                    }
                    on:click=move |_| {
                        if let Some(on_intent) = on_intent {
                            on_intent.run(BrowserIntentEnvelope::undo(&undo_instance));
                            return;
                        }
                        let undo_result = undo_editor.try_update(|editor| editor.undo().map(|_| ()));
                        match undo_result {
                            Some(Ok(())) => {
                                if let Some(on_change) = on_change {
                                    undo_editor.with(|editor| on_change.run(editor.document().clone()));
                                }
                            }
                            Some(Err(error)) => {
                                report_workspace_error(on_error, "Undo failed", &error);
                            }
                            None => {
                                report_workspace_error_raw(
                                    on_error,
                                    "Undo failed: editor signal unavailable",
                                );
                            }
                        }
                    }
                >
                    {undo_label}
                </button>
                <button
                    type="button"
                    data-fly-action=has_intent_transport.then_some("intent:redo")
                    disabled=move || {
                        !effective_capabilities.get().history
                            || if on_intent.is_some() {
                                controlled_can_redo.is_some_and(|signal| !signal.get())
                            } else {
                                !redo_editor.with(|editor| editor.history().can_redo())
                            }
                    }
                    on:click=move |_| {
                        if let Some(on_intent) = on_intent {
                            on_intent.run(BrowserIntentEnvelope::redo(&redo_instance));
                            return;
                        }
                        let redo_result = redo_editor.try_update(|editor| editor.redo().map(|_| ()));
                        match redo_result {
                            Some(Ok(())) => {
                                if let Some(on_change) = on_change {
                                    redo_editor.with(|editor| on_change.run(editor.document().clone()));
                                }
                            }
                            Some(Err(error)) => {
                                report_workspace_error(on_error, "Redo failed", &error);
                            }
                            None => {
                                report_workspace_error_raw(
                                    on_error,
                                    "Redo failed: editor signal unavailable",
                                );
                            }
                        }
                    }
                >
                    {redo_label}
                </button>
                <div
                    class="fly-editor__toolbar-group"
                    role="group"
                    hidden=move || section_symbol || !wasm_hydrated.get()
                >
                    <button
                        type="button"
                        class=move || {
                            if interactive_mode.get() {
                                "fly-editor__mode-btn fly-editor__mode-btn--active"
                            } else {
                                "fly-editor__mode-btn"
                            }
                        }
                        aria-pressed=move || if interactive_mode.get() { "true" } else { "false" }
                        on:click=move |_| interactive_mode.set(true)
                    >
                        {edit_label.clone()}
                    </button>
                    <button
                        type="button"
                        class=move || {
                            if !interactive_mode.get() {
                                "fly-editor__mode-btn fly-editor__mode-btn--active"
                            } else {
                                "fly-editor__mode-btn"
                            }
                        }
                        aria-pressed=move || if !interactive_mode.get() { "true" } else { "false" }
                        on:click=move |_| interactive_mode.set(false)
                    >
                        {preview_label.clone()}
                    </button>
                </div>
            </div>
            <div data-fly-ssr-only="true" hidden=move || section_symbol || !wasm_hydrated.get()>
                {move || {
                    let active = active_page.get();
                    view! {
                        <FlyPageTabs
                            pages=page_summaries.get()
                            active=active
                            on_activate=on_activate
                            on_add=on_add_page
                            on_remove=on_remove_page
                            capabilities=Some(effective_capabilities.get())
                            messages=tabs_messages.clone()
                        />
                    }
                }}
            </div>
            <div class="fly-editor__body">
                {summary_assembly.map(|assembly| {
                    view! {
                        <FlyContributionSummary
                            assembly=assembly
                            messages=theme_messages.clone()
                        />
                    }
                })}
                {move || view! {
                    <FlyPalette
                        blocks=blocks.clone()
                        on_insert=on_insert
                        on_begin_drag=on_begin_drag
                        capabilities=Some(effective_capabilities.get())
                        messages=palette_messages.clone()
                    />
                }}
                {move || (!section_symbol).then(|| {
                    let tokens = editor.with(|editor| theme_token_items(editor.document()));
                    view! {
                        <FlyThemeTokenEditor
                            tokens=tokens
                            on_upsert=on_token_upsert
                            on_remove=on_token_remove
                            capabilities=Some(effective_capabilities.get())
                            messages=theme_messages.clone()
                            intent_mode=on_intent.is_some()
                        />
                    }
                })}
                <div data-fly-ssr-only="true" hidden=move || section_symbol || !wasm_hydrated.get()>
                    {move || {
                        let snapshot = properties_snapshot.get();
                        match snapshot {
                            (Some(summary), metadata, page_count) => view! {
                                <FlyPageProperties
                                    summary=summary
                                    metadata=metadata
                                    page_count=page_count
                                    on_apply=on_apply_page_properties
                                    on_move=on_move_page
                                    capabilities=Some(effective_capabilities.get())
                                    messages=properties_messages.clone()
                                />
                            }
                            .into_any(),
                            _ => view! { <div class="fly-page-properties fly-page-properties--empty"></div> }
                                .into_any(),
                        }
                    }}
                </div>
                {move || {
                    let document = editor.with(|editor| editor.document().clone());
                    let selected = editor.with(|editor| editor.selection().map(ToString::to_string));
                    let page_index = active_page.get();
                    view! {
                        <FlyLayerTree
                            document=document.clone()
                            selected=selected.clone()
                            on_select=on_select
                            page_index=page_index
                            messages=panel_messages.clone()
                        />
                        <div data-fly-ssr-only="true" hidden=move || !wasm_hydrated.get()>
                            {if isolated_definition {
                                let title = panel_messages.preview.clone();
                                match render_isolated_definition_preview(
                                    &document, &PageSelection::Index(page_index), workspace_csp_nonce.as_deref()
                                ) {
                                    Ok(srcdoc) => view! {
                                        <iframe class="block min-h-60 w-full rounded border"
                                            title=title sandbox="" referrerpolicy="no-referrer"
                                            tabindex="-1" inert=true srcdoc=srcdoc />
                                    }.into_any(),
                                    Err(error) => view! {
                                        <p role="alert">{format!("{}: {error}", panel_messages.preview_failed)}</p>
                                    }.into_any(),
                                }
                            } else {
                                view! {
                                    <FlyCanvasPreview
                                        document=document
                                        page_index=Some(page_index)
                                        selected=selected
                                        on_select=Some(on_select)
                                        on_patch_content=Some(on_canvas_patch_content)
                                        interactive=Some(interactive_mode.get())
                                        viewport_width=preview_width.get()
                                        messages=Some(panel_messages.clone())
                                        csp_nonce=workspace_csp_nonce.clone()
                                    />
                                }.into_any()
                            }}
                        </div>
                    }
                }}
                <div data-fly-ssr-only="true" hidden=move || !wasm_hydrated.get()>
                    {
                        let component_messages = component_messages.clone();
                        move || {
                            let view = selection_snapshot.get();
                            view! {
                                <FlyComponentProperties
                                    view=view
                                    on_patch=on_patch_property
                                    capabilities=Some(effective_capabilities.get())
                                    messages=component_messages.clone()
                                />
                            }
                        }
                    }
                </div>
                {
                    let component_messages = component_messages.clone();
                    move || {
                        let document = editor.with(|editor| editor.document().clone());
                        let component_id =
                            editor.with(|editor| selected_workspace_component(editor, section_symbol).map(str::to_owned));
                        let catalog = fly::StyleRuleCatalog::from_document(&document);
                        view! {
                            <FlyStyleRules
                                component_id=component_id
                                rules=catalog
                                on_upsert=on_upsert_style
                                on_preview_breakpoint=on_preview_breakpoint
                                capabilities=Some(effective_capabilities.get())
                                messages=component_messages.clone()
                                intent_mode=on_intent.is_some()
                            />
                        }
                    }
                }
                <div data-fly-ssr-only="true" hidden=move || !wasm_hydrated.get()>
                    {move || {
                        let assets = asset_snapshot.get();
                        let selected_component =
                            editor.with(|editor| selected_workspace_component(editor, section_symbol).map(str::to_owned));
                        view! {
                            <FlyAssets
                                assets=assets
                                selected_component=selected_component
                                on_upsert=on_upsert_asset
                                on_remove=on_remove_asset
                                on_apply=on_apply_asset
                                capabilities=Some(effective_capabilities.get())
                                messages=asset_messages.clone()
                            />
                        }
                    }}
                </div>
            </div>
        </section>
    }
}

fn selected_workspace_component(editor: &FlyEditor, section_symbol: bool) -> Option<&str> {
    let selected = editor.selection()?;
    let root = editor
        .document()
        .project()
        .pages
        .first()
        .and_then(|page| page.component.as_ref());
    (!section_symbol || root.and_then(|component| component.id()) != Some(selected))
        .then_some(selected)
}

/// A reusable definition may supply broad styles or form controls. Never mount
/// its markup or CSS in the authoring document. Layer selection stays outside
/// this inert, opaque-origin preview.
pub fn render_section_preview(
    document: &ProjectDocument,
    nonce: Option<&str>,
) -> fly::FlyResult<String> {
    render_isolated_definition_preview(document, &PageSelection::First, nonce)
}

fn render_isolated_definition_preview(
    document: &ProjectDocument,
    selection: &PageSelection,
    nonce: Option<&str>,
) -> fly::FlyResult<String> {
    let html = render_isolated_definition_document(document, selection)?;
    let html = nonce
        .and_then(|nonce| fly::document_html_with_style_nonce(&html, nonce))
        .unwrap_or(html);
    let images = if document.document_kind() == DocumentKind::StarterPreset {
        "data:"
    } else {
        "data: https: http:"
    };
    Ok(html.replacen(
        "<head>",
        &format!(
            "<head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src {images}; form-action 'none'; base-uri 'none'\">"
        ),
        1,
    ))
}

/// Render the canonical section document for a host that supplies its own
/// isolation and content security policy in the HTTP response.
pub fn render_section_preview_document(document: &ProjectDocument) -> fly::FlyResult<String> {
    render_isolated_definition_document(document, &PageSelection::First)
}

fn render_isolated_definition_document(
    document: &ProjectDocument,
    selection: &PageSelection,
) -> fly::FlyResult<String> {
    let resolved = fly::resolve_symbol_instances(document)?;
    let policy = RenderPolicy {
        allow_relative_urls: false,
        ..RenderPolicy::default()
    };
    let frame = render_page(&resolved, selection, &policy)?;
    Ok(fly::compose_document_html(
        &fly::PageHead::default(),
        &frame.css,
        &frame.html,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starter_preview_isolates_the_active_page_without_remote_images() {
        let doc = fly::GrapesJsCodec::decode_value(serde_json::json!({
            "flyDocumentKind": "starter_preset",
            "pages": [
                {"id": "first", "component": {"id": "first-root", "type": "text", "content": "First starter part"}},
                {"id": "second", "component": {"id": "second-root", "type": "text", "content": "Second starter part"}}
            ]
        })).unwrap();
        let html = render_isolated_definition_preview(
            &doc,
            &PageSelection::Index(1),
            Some("preview-nonce"),
        )
        .unwrap();
        assert!(html.contains("Second starter part"));
        assert!(!html.contains("First starter part"));
        assert!(html.contains("img-src data:;"));
        assert!(html.contains("form-action 'none'"));
        assert!(!html.contains("<script"));
    }

    #[test]
    fn section_preview_expands_content_in_a_restricted_document() {
        let doc = fly::GrapesJsCodec::decode_value(serde_json::json!({
            "flyDocumentKind": "section_symbol",
            "pages": [{"component": {"id": "root", "type": "wrapper", "components": [
                {"id": "slot", "type": "symbol", "symbolId": "brand"}
            ]}}],
            "flySymbols": [{"id": "brand", "components": [
                {"id": "brand-copy", "type": "text", "content": "Brand in preview"}
            ]}]
        }))
        .unwrap();
        let html = render_section_preview(&doc, Some("preview-nonce")).unwrap();
        assert!(html.contains("Brand in preview"));
        assert!(html.contains("default-src 'none'"));
        assert!(html.contains("form-action 'none'"));
        assert!(html.contains("<style nonce=\"preview-nonce\">"));
        assert!(!html.contains("<script"));
    }

    #[test]
    fn workspace_intent_context_binds_page_revision_and_project_hash() {
        let envelope = BrowserIntentEnvelope::undo("canvas");
        let bound = bind_workspace_intent_context(
            envelope,
            WorkspaceIntentContext {
                page_id: "page-a".to_string(),
                revision: "revision-2".to_string(),
                project_hash: "hash-2".to_string(),
                command_sequence: 42,
            },
        );

        assert_eq!(bound.page_id.as_deref(), Some("page-a"));
        assert_eq!(bound.revision.as_deref(), Some("revision-2"));
        assert_eq!(bound.project_hash.as_deref(), Some("hash-2"));
        assert_eq!(bound.command_sequence, Some(42));
    }

    #[test]
    fn layer_indent_uses_a_bounded_class_scale() {
        assert_eq!(layer_indent_class(0), "pl-2");
        assert_eq!(layer_indent_class(3), "pl-[50px]");
        assert_eq!(layer_indent_class(8), "pl-[120px]");
        assert_eq!(layer_indent_class(usize::MAX), "pl-[120px]");
    }

    fn palette_block(id: &str, label: &str, category: &str) -> PaletteBlockItem {
        PaletteBlockItem {
            id: id.to_string(),
            label: label.to_string(),
            category: category.to_string(),
            contribution_ids: Vec::new(),
        }
    }

    fn position(html: &str, marker: &str) -> usize {
        html.find(marker)
            .unwrap_or_else(|| panic!("`{marker}` is not rendered in: {html}"))
    }

    /// Text of the first element that carries `marker`, from its opening `<` to the first
    /// `>` after the marker. Enough to assert which attributes sit on one element without
    /// depending on attribute order.
    fn opening_tag<'a>(html: &'a str, marker: &str) -> &'a str {
        let at = position(html, marker);
        let start = html[..at].rfind('<').expect("opening tag start");
        let end = at + html[at..].find('>').expect("opening tag end");
        &html[start..=end]
    }

    // The three palette tests and the layer test pin the producer side of the `fly-browser`
    // SSR control contract. `fly-browser.js` (`bindSsrControls`) reads exactly these
    // attributes; a server-rendered page has no other way to insert, drag or select.
    #[test]
    fn palette_renders_the_ssr_insert_and_drag_controls_the_browser_adapter_binds() {
        let html = view! {
            <FlyPalette
                blocks=vec![palette_block("forum.topic_list", "Topic list", "forum")]
                on_insert=Callback::new(|_: String| ())
                on_begin_drag=Some(Callback::new(|_: String| ()))
                capabilities=Some(CapabilityState::full())
            />
        }
        .to_html();

        let item = opening_tag(&html, "data-fly-block-id=\"forum.topic_list\"");
        assert!(item.contains("data-fly-can-insert=\"true\""), "{item}");
        assert!(item.contains("data-fly-can-drag=\"true\""), "{item}");
        assert!(item.contains("data-fly-category=\"forum\""), "{item}");

        let insert = opening_tag(&html, "data-fly-action=\"insert-block\"");
        assert!(insert.starts_with("<button"), "{insert}");
        assert!(
            insert.contains("aria-label=\"Add: Topic list\""),
            "{insert}"
        );
        assert!(!insert.contains("disabled"), "{insert}");

        let drag = opening_tag(&html, "data-fly-action=\"begin-block-drag\"");
        assert!(drag.starts_with("<button"), "{drag}");
        assert!(drag.contains("aria-label=\"Drag: Topic list\""), "{drag}");
        assert!(!drag.contains("disabled"), "{drag}");

        // Both controls live inside the item: the adapter resolves the block through
        // `closest("[data-fly-block-id]")`.
        let item_at = position(&html, "data-fly-block-id=");
        let insert_at = position(&html, "data-fly-action=\"insert-block\"");
        let drag_at = position(&html, "data-fly-action=\"begin-block-drag\"");
        let item_end = item_at + position(&html[item_at..], "</details>");
        assert!(item_at < insert_at && insert_at < drag_at && drag_at < item_end);
    }

    #[test]
    fn palette_disables_each_ssr_control_by_its_own_capability() {
        let read_only = CapabilityState {
            edit: false,
            drag_drop: false,
            ..CapabilityState::full()
        };
        let html = view! {
            <FlyPalette
                blocks=vec![palette_block("text", "Text", "basic")]
                on_insert=Callback::new(|_: String| ())
                on_begin_drag=Some(Callback::new(|_: String| ()))
                capabilities=Some(read_only)
            />
        }
        .to_html();
        let item = opening_tag(&html, "data-fly-block-id=\"text\"");
        assert!(item.contains("data-fly-can-insert=\"false\""), "{item}");
        assert!(item.contains("data-fly-can-drag=\"false\""), "{item}");
        let insert = opening_tag(&html, "data-fly-action=\"insert-block\"");
        assert!(insert.contains("disabled"), "{insert}");
        let drag = opening_tag(&html, "data-fly-action=\"begin-block-drag\"");
        assert!(drag.contains("disabled"), "{drag}");

        let insert_only = CapabilityState {
            drag_drop: false,
            ..CapabilityState::full()
        };
        let html = view! {
            <FlyPalette
                blocks=vec![palette_block("text", "Text", "basic")]
                on_insert=Callback::new(|_: String| ())
                on_begin_drag=Some(Callback::new(|_: String| ()))
                capabilities=Some(insert_only)
            />
        }
        .to_html();
        let item = opening_tag(&html, "data-fly-block-id=\"text\"");
        assert!(item.contains("data-fly-can-insert=\"true\""), "{item}");
        assert!(item.contains("data-fly-can-drag=\"false\""), "{item}");
        let insert = opening_tag(&html, "data-fly-action=\"insert-block\"");
        assert!(!insert.contains("disabled"), "{insert}");
        let drag = opening_tag(&html, "data-fly-action=\"begin-block-drag\"");
        assert!(drag.contains("disabled"), "{drag}");
    }

    #[test]
    fn palette_without_a_drag_transport_renders_no_drag_control() {
        let html = view! {
            <FlyPalette
                blocks=vec![palette_block("text", "Text", "basic")]
                on_insert=Callback::new(|_: String| ())
                on_begin_drag=None
                capabilities=None
            />
        }
        .to_html();
        assert!(html.contains("data-fly-block-id=\"text\""));
        assert!(html.contains("data-fly-action=\"insert-block\""));
        assert!(!html.contains("begin-block-drag"));
    }

    #[test]
    fn layer_tree_renders_the_ssr_select_control_only_on_selectable_rows() {
        // The second child is not a component object, so the model preserves it as an
        // opaque node: a row the editor lists but cannot select.
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "home",
                    "name": "Home",
                    "component": {
                        "type": "wrapper",
                        "id": "root",
                        "components": [
                            { "id": "hero-title", "tagName": "h1", "content": "Welcome" },
                            "preserved opaque payload"
                        ]
                    }
                }]
            }
        }))
        .expect("document");
        let rows = editor_layer_items(&document);
        let selectable = rows
            .iter()
            .filter(|row| !row.opaque && !row.id.is_empty())
            .count();
        assert!(
            rows.iter().any(|row| row.id == "hero-title"),
            "fixture must contain a selectable row: {rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.opaque),
            "fixture must contain an unselectable row: {rows:?}"
        );

        let html = view! {
            <FlyLayerTree
                document=document
                selected=Some("hero-title".to_string())
                on_select=Callback::new(|_: Option<String>| ())
            />
        }
        .to_html();

        let row = opening_tag(&html, "data-fly-component-id=\"hero-title\"");
        assert!(row.starts_with("<button"), "{row}");
        assert!(
            row.contains("data-fly-action=\"select-component\""),
            "{row}"
        );
        assert!(row.contains("aria-current=\"true\""), "{row}");
        assert!(!row.contains("disabled"), "{row}");
        // One select control per selectable row and none on the rest: the adapter would
        // otherwise select, or offer to move, a component the editor refuses to select.
        assert_eq!(html.matches("<button").count(), rows.len());
        assert_eq!(html.matches("data-fly-component-id=").count(), selectable);
        assert_eq!(
            html.matches("data-fly-action=\"select-component\"").count(),
            selectable
        );
    }

    #[test]
    fn workspace_offers_the_drag_control_only_in_intent_mode() {
        let document = || -> ProjectDocument {
            serde_json::from_value(serde_json::json!({
                "project": {
                    "pages": [{
                        "id": "page-1",
                        "name": "Page One",
                        "component": { "type": "wrapper", "id": "root", "components": [] }
                    }]
                }
            }))
            .expect("document")
        };

        let local = view! {
            <FlyEditorWorkspace
                document=document()
                instance_id="test-workspace".to_string()
                initial_page=0
            />
        }
        .to_html();
        assert!(local.contains("data-fly-action=\"insert-block\""));
        assert!(!local.contains("begin-block-drag"));

        let intent = view! {
            <FlyEditorWorkspace
                document=document()
                instance_id="test-workspace".to_string()
                on_intent=Callback::new(|_: BrowserIntentEnvelope| ())
                initial_page=0
            />
        }
        .to_html();
        assert!(intent.contains("data-fly-action=\"insert-block\""));
        assert!(intent.contains("data-fly-action=\"begin-block-drag\""));
        assert!(intent.contains("data-fly-action=\"select-component\""));
    }

    #[test]
    fn ssr_workspace_exposes_browser_history_actions_but_hides_wasm_only_modes() {
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "page-1",
                    "name": "Page One",
                    "component": { "type": "wrapper", "id": "root", "components": [] }
                }]
            }
        }))
        .expect("document");
        let html = view! {
            <FlyEditorWorkspace
                document=document
                initial_page=0
                on_intent=Callback::new(|_: BrowserIntentEnvelope| {})
            />
        }
        .to_html();

        assert!(html.contains("data-fly-wasm-hydrated=\"false\""));
        assert!(html.contains("data-fly-ssr-only=\"true\""));
        let toolbar = opening_tag(&html, "data-fly-ssr-only=\"true\"");
        assert!(!toolbar.contains("hidden"), "{toolbar}");

        let undo = opening_tag(&html, "data-fly-action=\"intent:undo\"");
        assert!(undo.starts_with("<button"), "{undo}");
        let redo = opening_tag(&html, "data-fly-action=\"intent:redo\"");
        assert!(redo.starts_with("<button"), "{redo}");

        let mode_group = opening_tag(&html, "fly-editor__toolbar-group");
        assert!(mode_group.contains("hidden"), "{mode_group}");
    }

    #[test]
    fn theme_token_editor_exposes_named_ssr_intent_forms() {
        let html = view! {
            <FlyThemeTokenEditor
                tokens=vec![]
                on_upsert=Callback::new(|_: DesignToken| {})
                on_remove=Callback::new(|_: String| {})
                intent_mode=true
            />
        }
        .to_html();

        assert!(html.contains("data-fly-intent-form=\"set_theme_token\""));
        assert!(html.contains("name=\"name\""));
        assert!(html.contains("name=\"value\""));
    }

    #[test]
    fn style_rules_expose_named_ssr_intent_forms_even_before_selection() {
        let html = view! {
            <FlyStyleRules
                component_id=None
                rules=fly::StyleRuleCatalog::default()
                on_upsert=Callback::new(|_: ScopedStyleChange| {})
                intent_mode=true
            />
        }
        .to_html();

        assert!(html.contains("data-fly-intent-form=\"upsert_style_rule\""));
        assert!(html.contains("name=\"scope_kind\""));
        assert!(html.contains("name=\"scope_value\""));
        assert!(html.contains("name=\"property\""));
        assert!(html.contains("name=\"value\""));
        assert!(html.contains("name=\"remove\""));
    }

    #[test]
    fn fly_canvas_preview_renders_in_preview_and_interactive_modes() {
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "home",
                    "name": "Home",
                    "component": {
                        "type": "wrapper",
                        "id": "root",
                        "components": [{
                            "id": "hero-title",
                            "tagName": "h1",
                            "content": "Welcome to RusToK"
                        }]
                    }
                }]
            }
        }))
        .expect("document");

        // Preview mode (clean HTML, non-instrumented)
        let preview_html = view! {
            <FlyCanvasPreview
                document=document.clone()
                page_index=Some(0)
                interactive=Some(false)
                viewport_width=Some(1024)
            />
        }
        .to_html();
        assert!(preview_html.contains("data-fly-interactive=\"false\""));
        assert!(!preview_html.contains("data-fly-component-id=\"hero-title\""));
        assert!(preview_html.contains("Welcome to RusToK"));

        // Interactive authoring mode (instrumented components, outline styles, selection)
        let interactive_html = view! {
            <FlyCanvasPreview
                document=document.clone()
                page_index=Some(0)
                selected=Some("hero-title".to_string())
                on_select=Some(Callback::new(|_| ()))
                interactive=Some(true)
                viewport_width=Some(1024)
            />
        }
        .to_html();
        assert!(interactive_html.contains("data-fly-interactive=\"true\""));
        assert!(interactive_html.contains("data-fly-component-id=\"hero-title\""));
        assert!(interactive_html.contains("data-fly-selected=\"hero-title\""));
        assert!(interactive_html.contains(".fly-canvas--interactive [data-fly-component-id]"));
        assert!(interactive_html.contains(concat!(
            ".fly-canvas--interactive [data-fly-component-id=\"hero-title\"] ",
            "{ outline: 2px solid #2563eb !important;"
        )));
        assert!(interactive_html.contains(".fly-canvas--interactive [contenteditable=\"true\"]"));
    }

    /// Under a nonce policy the browser drops an inline `<style>` that carries no nonce, and the
    /// authoring canvas then renders unstyled while the published page looks right — which reads
    /// as a builder defect rather than a policy rejection. The attribute must appear only when a
    /// host supplied a nonce.
    #[test]
    fn canvas_stylesheet_carries_the_host_nonce_only_when_asked() {
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "home",
                    "name": "Home",
                    "component": { "type": "wrapper", "id": "root" }
                }]
            }
        }))
        .expect("document");

        let without_nonce = view! {
            <FlyCanvasPreview
                document=document.clone()
                page_index=Some(0)
                interactive=Some(true)
            />
        }
        .to_html();
        assert!(without_nonce.contains("<style"));
        assert!(
            !without_nonce.contains("nonce="),
            "a host without a nonce policy must not receive an empty nonce attribute"
        );

        let with_nonce = view! {
            <FlyCanvasPreview
                document=document
                page_index=Some(0)
                interactive=Some(true)
                csp_nonce=Some("0f3a9c".to_string())
            />
        }
        .to_html();
        assert!(
            with_nonce.contains("nonce=\"0f3a9c\""),
            "the stylesheet must carry the nonce of the document it is rendered into"
        );

        // A blank nonce is the same as none: the policy would reject the element anyway.
        let blank_nonce = view! {
            <FlyCanvasPreview
                document=serde_json::from_value(serde_json::json!({
                    "project": { "pages": [{ "id": "home", "name": "Home",
                        "component": { "type": "wrapper", "id": "root" } }] }
                }))
                .expect("document")
                page_index=Some(0)
                interactive=Some(true)
                csp_nonce=Some("   ".to_string())
            />
        }
        .to_html();
        assert!(!blank_nonce.contains("nonce="));
    }

    #[test]
    fn canvas_preview_width_is_data_not_an_inline_style() {
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": { "pages": [{ "id": "home", "name": "Home",
                "component": { "type": "wrapper", "id": "root" } }] }
        }))
        .expect("document");

        let html = view! {
            <FlyCanvasPreview
                document=document
                page_index=Some(0)
                interactive=Some(false)
                viewport_width=Some(1024)
            />
        }
        .to_html();

        // A host that serves the editor with `style-src-attr 'none'` drops every attribute
        // style, which used to take the preview width with it and leave the narrow preview
        // spanning the whole pane. The width is data now; the rule lives in the stylesheet.
        assert!(
            !html.contains(" style=\""),
            "the canvas must not carry an inline style attribute: {html}"
        );
        assert!(html.contains("data-fly-viewport=\"1024\""));
        assert!(
            html.contains(".fly-canvas[data-fly-viewport=\"1024\"] { max-width: 1024px; margin-inline: auto; }"),
            "the preview width must be enforced by a real stylesheet rule: {html}"
        );
    }

    #[test]
    fn canvas_selection_rule_escapes_the_selected_id() {
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "home",
                    "name": "Home",
                    "component": { "type": "wrapper", "id": "root" }
                }]
            }
        }))
        .expect("document");
        // Not an id a valid document can hold; the property accepts any string.
        let hostile = "x\"] {} body { display: none } [y=\"";
        let html = view! {
            <FlyCanvasPreview
                document=document
                page_index=Some(0)
                selected=Some(hostile.to_string())
                on_select=Some(Callback::new(|_| ()))
                interactive=Some(true)
                viewport_width=Some(1024)
            />
        }
        .to_html();

        // `data-fly-selected` carries the same value as an attribute, where the quote is an HTML
        // entity. A raw quote followed by the rest of the id can only come from the style rule.
        assert!(
            !html.contains("x\"] {} body"),
            "the selected id must not close the selector and open a rule of its own"
        );
        assert!(
            html.contains(".fly-canvas--interactive [data-fly-component-id=\"x\\22 \\5d "),
            "the quote and the bracket of the id must be CSS escapes inside the selector string"
        );
    }

    #[test]
    fn canvas_styles_keyed_on_the_component_id_stay_inside_the_canvas() {
        // `FlyLayerTree` renders `data-fly-component-id` on the row of the same component, next
        // to the canvas in `FlyEditorWorkspace`. The canvas styles are global, so a rule keyed
        // on that attribute outside `.fly-canvas--interactive` restyles the layer row too.
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "home",
                    "name": "Home",
                    "component": {
                        "type": "wrapper",
                        "id": "root",
                        "components": [{ "id": "hero-title", "tagName": "h1", "content": "Hi" }]
                    }
                }]
            }
        }))
        .expect("document");
        let html = view! {
            <FlyCanvasPreview
                document=document
                page_index=Some(0)
                selected=Some("hero-title".to_string())
                on_select=Some(Callback::new(|_| ()))
                interactive=Some(true)
                viewport_width=Some(1024)
            />
        }
        .to_html();

        let style_start = position(&html, "<style");
        let style_end = style_start + position(&html[style_start..], "</style>");
        let style = &html[style_start..style_end];
        let scope = ".fly-canvas--interactive ";
        let rules: Vec<usize> = style
            .match_indices("[data-fly-component-id")
            .map(|(at, _)| at)
            .collect();
        // Two rules for every component and one for the selected one.
        assert_eq!(rules.len(), 3, "{style}");
        for at in rules {
            assert!(
                style[..at].ends_with(scope),
                "a canvas rule keyed on the component id is not scoped to the canvas: {}",
                &style[at..]
            );
        }
    }

    #[test]
    fn fly_editor_workspace_instantiates_with_toolbar_modes_and_canvas() {
        let document: ProjectDocument = serde_json::from_value(serde_json::json!({
            "project": {
                "pages": [{
                    "id": "page-1",
                    "name": "Page One",
                    "component": {
                        "type": "wrapper",
                        "id": "root",
                        "components": []
                    }
                }]
            }
        }))
        .expect("document");

        let html = view! {
            <FlyEditorWorkspace
                document=document
                instance_id="test-workspace".to_string()
                initial_page=0
            />
        }
        .to_html();
        assert!(html.contains("fly-editor fly-editor--full"));
        assert!(html.contains("fly-editor__toolbar-group"));
        assert!(html.contains("data-fly-canvas=\"true\""));
        assert!(html.contains("data-fly-interactive=\"true\""));
    }
}

#[cfg(not(target_arch = "wasm32"))]
use crate::AdminCanvasController;
use crate::editor::AdminEditorRuntime;

#[cfg(not(target_arch = "wasm32"))]
use crate::i18n::t;
#[cfg(not(target_arch = "wasm32"))]
use fly::PageMetadata;
#[cfg(not(target_arch = "wasm32"))]
use fly::ProjectPage;
#[cfg(not(target_arch = "wasm32"))]
use fly_ui::EditorCapability;
use leptos::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use rustok_ui_core::UiRouteContext;

/// Optional consumer-owned forms inside the classic inspector. Use the
/// supplied property capability and normal browser intent/draft contract.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub struct SsrInspectorPropertySection(
    pub std::sync::Arc<dyn Fn(&AdminCanvasController, bool, Option<&str>) -> AnyView + Send + Sync>,
);

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
struct SsrComponentOption {
    id: String,
    label: String,
    depth: usize,
}

#[component]
pub fn SsrInspectorPanel(runtime: AdminEditorRuntime) -> impl IntoView {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Each form renders disabled when the intent endpoint would refuse it.
        let set_runtime_context_enabled = runtime.form_enabled("set_runtime_context");
        let patch_page_metadata_enabled = runtime.form_enabled("patch_page_metadata");
        let create_page_enabled = runtime.form_enabled("create_page");
        let rename_page_enabled = runtime.form_enabled("rename_page");
        let remove_page_enabled = runtime.form_enabled("remove_page");
        let activate_page_enabled = runtime.form_enabled("activate_page");
        let move_page_enabled = runtime.form_enabled("move_page");
        // The page the editor is on is kept in the draft session, and the host keeps a session
        // for a caller that may edit only. For anyone else the choice would be gone with the
        // next request, so the form is absent: a control is not rendered without its transport.
        let page_navigation_available = runtime.capability_enabled(EditorCapability::Edit);
        // A component patch needs the style capability for an inline style and the property
        // capability for a field or an attribute, so the form offers the kinds it may post.
        let property_kind_enabled = runtime.form_enabled_with(
            "patch_component_property",
            &serde_json::json!({ "kind": "field" }),
        );
        let style_kind_enabled = runtime.form_enabled_with(
            "patch_component_property",
            &serde_json::json!({ "kind": "style" }),
        );
        let patch_component_property_enabled = property_kind_enabled || style_kind_enabled;
        let route_context = use_context::<UiRouteContext>().unwrap_or_default();
        let locale = route_context.locale;
        let inspector_title = t(
            locale.as_deref(),
            "page_builder.ssrInspector.title",
            "Classic SSR inspector",
        );
        let inspector_description = t(
            locale.as_deref(),
            "page_builder.ssrInspector.description",
            "These forms submit directly to the consumer-owned Fly intent endpoint. No hydration or WASM is required.",
        );
        let runtime_context_title = t(
            locale.as_deref(),
            "page_builder.ssrInspector.runtimeContext",
            "Runtime preview context",
        );
        let runtime_context_aria = t(
            locale.as_deref(),
            "page_builder.ssrInspector.runtimeContextAria",
            "Runtime preview context JSON",
        );
        let runtime_context_help = t(
            locale.as_deref(),
            "page_builder.ssrInspector.runtimeContextHelp",
            "The context is stored in the server draft only. It is not written into the canonical page project.",
        );
        let apply_runtime_context = t(
            locale.as_deref(),
            "page_builder.ssrInspector.applyRuntimeContext",
            "Apply preview context",
        );
        let canvas_component = t(
            locale.as_deref(),
            "page_builder.ssrInspector.canvasComponent",
            "Canvas component",
        );
        let component_property = t(
            locale.as_deref(),
            "page_builder.ssrInspector.componentProperty",
            "Component property",
        );
        let field_kind = t(
            locale.as_deref(),
            "page_builder.ssrInspector.fieldKind",
            "Field",
        );
        let attribute_kind = t(
            locale.as_deref(),
            "page_builder.ssrInspector.attributeKind",
            "Attribute",
        );
        let inline_style_kind = t(
            locale.as_deref(),
            "page_builder.ssrInspector.inlineStyleKind",
            "Inline style",
        );
        let property_name_placeholder = t(
            locale.as_deref(),
            "page_builder.ssrInspector.propertyNamePlaceholder",
            "content, href, aria-label, color...",
        );
        let value_placeholder = t(
            locale.as_deref(),
            "page_builder.ssrInspector.valuePlaceholder",
            "Value",
        );
        let remove_property = t(
            locale.as_deref(),
            "page_builder.ssrInspector.removeProperty",
            "Remove this property instead of setting it",
        );
        let apply_component_patch = t(
            locale.as_deref(),
            "page_builder.ssrInspector.applyComponentPatch",
            "Apply component patch",
        );
        let page_metadata = t(
            locale.as_deref(),
            "page_builder.ssrInspector.pageMetadata",
            "Page metadata and SEO",
        );
        let save_page_metadata = t(
            locale.as_deref(),
            "page_builder.ssrInspector.savePageMetadata",
            "Save page metadata",
        );
        let page_lifecycle = t(
            locale.as_deref(),
            "page_builder.ssrInspector.pageLifecycle",
            "Page lifecycle",
        );
        let open_page = t(
            locale.as_deref(),
            "page_builder.ssrInspector.openPage",
            "Open page",
        );
        let add_page = t(
            locale.as_deref(),
            "page_builder.ssrInspector.addPage",
            "Add page",
        );
        let rename_page = t(
            locale.as_deref(),
            "page_builder.ssrInspector.renamePage",
            "Rename page",
        );
        let remove_page = t(
            locale.as_deref(),
            "page_builder.ssrInspector.removePage",
            "Remove page",
        );
        let move_page_up = t(
            locale.as_deref(),
            "page_builder.ssrInspector.movePageUp",
            "Move page up",
        );
        let move_page_down = t(
            locale.as_deref(),
            "page_builder.ssrInspector.movePageDown",
            "Move page down",
        );
        let page_id_placeholder = t(
            locale.as_deref(),
            "page_builder.ssrInspector.pageIdPlaceholder",
            "page-id",
        );
        let new_page_id_placeholder = t(
            locale.as_deref(),
            "page_builder.ssrInspector.newPageIdPlaceholder",
            "new-page-id",
        );
        let page_name_placeholder = t(
            locale.as_deref(),
            "page_builder.ssrInspector.pageNamePlaceholder",
            "Page name",
        );
        let new_page_name_placeholder = t(
            locale.as_deref(),
            "page_builder.ssrInspector.newPageNamePlaceholder",
            "New page name",
        );
        let page_fallback = t(
            locale.as_deref(),
            "page_builder.ssrInspector.pageFallback",
            "Page",
        );
        let seo_title = t(
            locale.as_deref(),
            "page_builder.field.seoTitle",
            "SEO title",
        );
        let slug = t(locale.as_deref(), "page_builder.field.slug", "Slug");
        let seo_description = t(
            locale.as_deref(),
            "page_builder.field.seoDescription",
            "SEO description",
        );
        let canonical_url = t(
            locale.as_deref(),
            "page_builder.field.canonicalUrl",
            "Canonical URL",
        );
        let open_graph_title = t(
            locale.as_deref(),
            "page_builder.field.openGraphTitle",
            "Open Graph title",
        );
        let open_graph_description = t(
            locale.as_deref(),
            "page_builder.field.openGraphDescription",
            "Open Graph description",
        );
        let open_graph_image = t(
            locale.as_deref(),
            "page_builder.field.openGraphImage",
            "Open Graph image",
        );
        let no_index = t(
            locale.as_deref(),
            "page_builder.field.noIndex",
            "Prevent search indexing",
        );

        let (components, pages, active_page_index) = runtime.controller.with(|controller| {
            let components = controller
                .layer_items()
                .iter()
                .flat_map(flatten_layer)
                .collect::<Vec<_>>();
            let pages = controller.editor().document().project().pages.clone();
            (components, pages, controller.active_page_index())
        });
        let consumer_property_section =
            use_context::<SsrInspectorPropertySection>().map(|section| {
                runtime.controller.with(|controller| {
                    (section.0)(controller, property_kind_enabled, locale.as_deref())
                })
            });
        let page_count = pages.len();
        let default_component = components.first().map(|component| component.id.clone());
        let runtime_context_json =
            serde_json::to_string_pretty(&runtime.runtime_context.get_untracked())
                .unwrap_or_else(|_| "{}".to_string());
        let metadata_page_fallback = page_fallback.clone();
        // The page tabs of the workspace act through hydration only. This form is how an author
        // changes the page in the default runtime, so it stays outside the collapsed sections.
        let open_page_form = page_navigation_available.then(|| {
            let pages = pages.clone();
            let page_fallback = page_fallback.clone();
            view! {
                <form class="grid gap-2" data-fly-intent-form="activate_page">
                    <fieldset class="contents" disabled=!activate_page_enabled>
                    <strong class="text-xs">{open_page.clone()}</strong>
                    <PageSelect
                        pages=pages
                        name="page_id"
                        page_fallback=page_fallback
                        active_page_index=active_page_index
                    />
                    <button
                        type="submit"
                        class="w-fit rounded border border-border px-2 py-1 text-xs"
                    >
                        {open_page}
                    </button>
                    </fieldset>
                </form>
            }
        });

        view! {
            <section
                class="space-y-4 rounded-xl border border-border bg-card p-3"
                data-fly-ssr-inspector="true"
            >
                <div>
                    <h2 class="font-semibold">{inspector_title}</h2>
                    <p class="text-xs text-muted-foreground">
                        {inspector_description}
                    </p>
                </div>

                {open_page_form}
                {consumer_property_section}

                <details class="rounded border border-border p-2" open>
                    <summary class="cursor-pointer text-xs font-semibold">{runtime_context_title}</summary>
                    <form
                        class="mt-3 grid gap-2"
                        data-fly-intent-form="set_runtime_context"
                    >
                        <fieldset class="contents" disabled=!set_runtime_context_enabled>
                        <textarea
                            name="context_json"
                            required
                            spellcheck="false"
                            class="min-h-52 rounded border border-input bg-background px-2 py-1 font-mono text-xs"
                            aria-label=runtime_context_aria
                        >{runtime_context_json}</textarea>
                        <p class="text-xs text-muted-foreground">
                            {runtime_context_help}
                        </p>
                        <button
                            type="submit"
                            class="w-fit rounded border border-primary/40 px-2 py-1 text-xs text-primary"
                        >
                            {apply_runtime_context}
                        </button>
                        </fieldset>
                    </form>
                </details>

                <label class="grid gap-1 text-xs">
                    <span class="font-medium">{canvas_component}</span>
                    <select
                        class="rounded border border-input bg-background px-2 py-1"
                        data-fly-component-picker="true"
                    >
                        {components.iter().map(|component| {
                            let value = component.id.clone();
                            let label = format!("{}{} ({})", "  ".repeat(component.depth), component.label, component.id);
                            view! { <option value=value>{label}</option> }
                        }).collect_view()}
                    </select>
                </label>

                <form
                    class="grid gap-2 rounded border border-border p-2"
                    data-fly-intent-form="patch_component_property"
                >
                    <fieldset class="contents" disabled=!patch_component_property_enabled>
                    <strong class="text-xs">{component_property}</strong>
                    <input
                        type="hidden"
                        name="component_id"
                        data-fly-selected-component-input="true"
                        value=default_component.clone().unwrap_or_default()
                    />
                    <div class="grid grid-cols-2 gap-2">
                        <select name="kind" class="rounded border border-input bg-background px-2 py-1 text-xs">
                            <option value="field" disabled=!property_kind_enabled>
                                {field_kind}
                            </option>
                            <option value="attribute" disabled=!property_kind_enabled>
                                {attribute_kind}
                            </option>
                            <option value="style" disabled=!style_kind_enabled>
                                {inline_style_kind}
                            </option>
                        </select>
                        <input
                            name="name"
                            required
                            class="rounded border border-input bg-background px-2 py-1 text-xs"
                            placeholder=property_name_placeholder
                        />
                    </div>
                    <textarea
                        name="value"
                        class="min-h-16 rounded border border-input bg-background px-2 py-1 text-xs"
                        placeholder=value_placeholder
                    ></textarea>
                    <label class="flex items-center gap-2 text-xs">
                        <input type="checkbox" name="remove" value="true"/>
                        <span>{remove_property}</span>
                    </label>
                    <button type="submit" class="w-fit rounded border border-primary/40 px-2 py-1 text-xs text-primary">
                        {apply_component_patch}
                    </button>
                    </fieldset>
                </form>

                <details class="rounded border border-border p-2">
                    <summary class="cursor-pointer text-xs font-semibold">{page_metadata}</summary>
                    <div class="mt-3 space-y-3">
                        {pages.iter().enumerate().map(|(index, page)| {
                            let page_id = page.id.clone().unwrap_or_else(|| format!("page-{index}"));
                            let metadata = PageMetadata::from_page(page);
                            view! {
                                <form
                                    class="grid gap-2 rounded bg-muted/30 p-2"
                                    data-fly-intent-form="patch_page_metadata"
                                >
                                    <fieldset
                                        class="contents"
                                        disabled=!patch_page_metadata_enabled
                                    >
                                    <strong class="text-xs">{page_label(page, index, &metadata_page_fallback)}</strong>
                                    <input type="hidden" name="page_id" value=page_id/>
                                    <input class="rounded border border-input bg-background px-2 py-1 text-xs" name="title" placeholder=seo_title.clone() value=metadata.title.unwrap_or_default()/>
                                    <input class="rounded border border-input bg-background px-2 py-1 text-xs" name="slug" placeholder=slug.clone() value=metadata.slug.unwrap_or_default()/>
                                    <textarea class="min-h-16 rounded border border-input bg-background px-2 py-1 text-xs" name="description" placeholder=seo_description.clone()>{metadata.description.unwrap_or_default()}</textarea>
                                    <input class="rounded border border-input bg-background px-2 py-1 text-xs" name="canonical_url" placeholder=canonical_url.clone() value=metadata.canonical_url.unwrap_or_default()/>
                                    <input class="rounded border border-input bg-background px-2 py-1 text-xs" name="og_title" placeholder=open_graph_title.clone() value=metadata.open_graph_title.unwrap_or_default()/>
                                    <textarea class="min-h-14 rounded border border-input bg-background px-2 py-1 text-xs" name="og_description" placeholder=open_graph_description.clone()>{metadata.open_graph_description.unwrap_or_default()}</textarea>
                                    <input class="rounded border border-input bg-background px-2 py-1 text-xs" name="og_image" placeholder=open_graph_image.clone() value=metadata.open_graph_image.unwrap_or_default()/>
                                    <label class="flex items-center gap-2 text-xs">
                                        <input type="checkbox" name="no_index" value="true" checked=metadata.no_index/>
                                        <span>{no_index.clone()}</span>
                                    </label>
                                    <button type="submit" class="w-fit rounded border border-primary/40 px-2 py-1 text-xs text-primary">{save_page_metadata.clone()}</button>
                                    </fieldset>
                                </form>
                            }
                        }).collect_view()}
                    </div>
                </details>

                <details class="rounded border border-border p-2">
                    <summary class="cursor-pointer text-xs font-semibold">{page_lifecycle}</summary>
                    <div class="mt-3 grid gap-3">
                        <form class="grid gap-2" data-fly-intent-form="create_page">
                            <fieldset class="contents" disabled=!create_page_enabled>
                            <strong class="text-xs">{add_page.clone()}</strong>
                            <input required name="page_id" class="rounded border border-input bg-background px-2 py-1 text-xs" placeholder=page_id_placeholder/>
                            <input name="name" class="rounded border border-input bg-background px-2 py-1 text-xs" placeholder=page_name_placeholder/>
                            <button type="submit" class="w-fit rounded border border-border px-2 py-1 text-xs">{add_page}</button>
                            </fieldset>
                        </form>
                        <form class="grid gap-2 border-t border-border pt-3" data-fly-intent-form="rename_page">
                            <fieldset class="contents" disabled=!rename_page_enabled>
                            <strong class="text-xs">{rename_page.clone()}</strong>
                            <PageSelect
                                pages=pages.clone()
                                name="page_id"
                                page_fallback=page_fallback.clone()
                                active_page_index=active_page_index
                            />
                            <input required name="new_page_id" class="rounded border border-input bg-background px-2 py-1 text-xs" placeholder=new_page_id_placeholder/>
                            <input name="name" class="rounded border border-input bg-background px-2 py-1 text-xs" placeholder=new_page_name_placeholder/>
                            <button type="submit" class="w-fit rounded border border-border px-2 py-1 text-xs">{rename_page}</button>
                            </fieldset>
                        </form>
                        <form class="grid gap-2 border-t border-border pt-3" data-fly-intent-form="remove_page">
                            <fieldset class="contents" disabled=!remove_page_enabled>
                            <strong class="text-xs text-destructive">{remove_page.clone()}</strong>
                            <PageSelect
                                pages=pages
                                name="page_id"
                                page_fallback=page_fallback
                                active_page_index=active_page_index
                            />
                            <button type="submit" class="w-fit rounded border border-destructive/40 px-2 py-1 text-xs text-destructive">{remove_page}</button>
                            </fieldset>
                        </form>
                        {(page_count > 1).then(|| {
                            let up_target = active_page_index.saturating_sub(1);
                            let down_target = active_page_index.saturating_add(2).min(page_count);
                            let can_move_up = active_page_index > 0;
                            let can_move_down = active_page_index + 1 < page_count;
                            view! {
                                <div class="grid grid-cols-2 gap-2 border-t border-border pt-3">
                                    <form class="grid gap-2" data-fly-intent-form="move_page">
                                        <fieldset class="contents" disabled=!(move_page_enabled && can_move_up)>
                                            <input type="number" name="page_index" value=active_page_index hidden=true/>
                                            <input type="number" name="target_index" value=up_target hidden=true/>
                                            <button type="submit" class="w-fit rounded border border-border px-2 py-1 text-xs">
                                                {move_page_up.clone()}
                                            </button>
                                        </fieldset>
                                    </form>
                                    <form class="grid gap-2" data-fly-intent-form="move_page">
                                        <fieldset class="contents" disabled=!(move_page_enabled && can_move_down)>
                                            <input type="number" name="page_index" value=active_page_index hidden=true/>
                                            <input type="number" name="target_index" value=down_target hidden=true/>
                                            <button type="submit" class="w-fit rounded border border-border px-2 py-1 text-xs">
                                                {move_page_down.clone()}
                                            </button>
                                        </fieldset>
                                    </form>
                                </div>
                            }
                        })}
                    </div>
                </details>
            </section>
        }
        .into_any()
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = runtime;
        view! { <span hidden data-fly-ssr-inspector="disabled"></span> }.into_any()
    }
}

/// Page picker of a page form. It opens on the page the editor is on, so that a form names the
/// page in front of the author unless another one is chosen.
#[cfg(not(target_arch = "wasm32"))]
#[component]
fn PageSelect(
    pages: Vec<ProjectPage>,
    name: &'static str,
    page_fallback: String,
    active_page_index: usize,
) -> impl IntoView {
    view! {
        <select name=name class="rounded border border-input bg-background px-2 py-1 text-xs">
            {pages.into_iter().enumerate().map(move |(index, page)| {
                let value = page.id.clone().unwrap_or_else(|| format!("page-{index}"));
                let selected = index == active_page_index;
                let label = page_label(&page, index, &page_fallback);
                view! { <option value=value selected=selected>{label}</option> }
            }).collect_view()}
        </select>
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn flatten_layer(layer: &crate::editor::LayerItemView) -> Vec<SsrComponentOption> {
    vec![SsrComponentOption {
        id: layer.id.clone(),
        label: layer.component_type.clone(),
        depth: layer.depth,
    }]
}

#[cfg(not(target_arch = "wasm32"))]
fn page_label(page: &ProjectPage, index: usize, page_fallback: &str) -> String {
    page.extensions
        .get("name")
        .and_then(serde_json::Value::as_str)
        .or(page.id.as_deref())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{page_fallback} {}", index + 1))
}

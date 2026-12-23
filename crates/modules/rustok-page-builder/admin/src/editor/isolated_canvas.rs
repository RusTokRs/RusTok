// Leptos-only iframe subscription. The Dioxus wasm host uses ui::dioxus_canvas;
// keep this bridge behind the Leptos wasm-client feature instead of target_arch alone.
#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
use crate::editor::decode_canvas_message;
use crate::editor::{
    AdminEditorRuntime, CanvasResourceLimit, ResizeHandles, render_canvas_srcdoc_with_context,
};
#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
use crate::editor::{CanvasBridgeMessage, CanvasComponentGeometry, dispatch_shortcut};
use fly_ui::{CanvasRect, ViewportState};
#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
use fly_ui::{UiIntent, resolve_editor_shortcut};
#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
use fly_web::BrowserPoint;
use leptos::prelude::*;
use rustok_ui_core::{UiCspNonce, UiRouteContext};
#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
struct ViewportSvgGeometry {
    source_width: u32,
    source_height: u32,
    rendered_width: f64,
    rendered_height: f64,
    view_box: String,
}

#[component]
pub fn IsolatedAuthoringCanvas(runtime: AdminEditorRuntime) -> impl IntoView {
    let instance_id = Memo::new({
        let runtime = runtime.clone();
        move |_| {
            runtime.controller.with(|controller| {
                canvas_instance_id(
                    controller.page_id(),
                    controller.active_page_index(),
                    controller.revision_id(),
                    &controller.editor().revision().project_hash.hex(),
                    controller.editor().revision().command_sequence,
                )
            })
        }
    });
    let iframe_id = Memo::new(move |_| format!("{}-frame", instance_id.get()));
    #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
    let geometry = RwSignal::new(BTreeMap::<String, CanvasComponentGeometry>::new());
    let geometry_limit = RwSignal::new(None::<CanvasResourceLimit>);
    let ready = RwSignal::new(false);
    let pointer = RwSignal::new(None::<String>);

    let csp_nonce = use_context::<UiCspNonce>();
    let ui_locale = use_context::<UiRouteContext>().unwrap_or_default().locale;
    let canvas_srcdoc = Memo::new({
        let runtime = runtime.clone();
        move |_| {
            let instance_id = instance_id.get();
            let context = runtime.runtime_context.get();
            runtime.controller.with(|controller| {
                let mut active_document = controller.editor().document().clone();
                let active_page = controller
                    .editor()
                    .document()
                    .project()
                    .pages
                    .get(controller.active_page_index())
                    .cloned()
                    .into_iter()
                    .collect();
                active_document.project_mut().pages = active_page;
                render_canvas_srcdoc_with_context(
                    &active_document,
                    &instance_id,
                    &context,
                    csp_nonce.as_ref().map(|nonce| nonce.as_str()),
                    ui_locale.as_deref(),
                )
            })
        }
    });

    let iframe_node = NodeRef::<leptos::html::Iframe>::new();
    #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
    let bridge_subscription = StoredValue::new_local(None::<fly_leptos::IframeJsonSubscription>);
    #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
    let outbound = StoredValue::new_local(None::<(String, fly_web::IframeMessagePort)>);

    let bind_canvas = {
        let runtime = runtime.clone();
        let expected_instance_id = instance_id;
        move || {
            let iframe_id = iframe_id.get_untracked();
            #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
            let identity_runtime = runtime.clone();
            let expected_instance_id = expected_instance_id.get_untracked();
            ready.set(false);
            pointer.set(None);
            geometry_limit.set(None);
            #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
            {
                geometry.set(BTreeMap::new());
                runtime.dispatch(UiIntent::SetSelectedOverlay(None));
                runtime.dispatch(UiIntent::SetHoveredOverlay(None));
                if runtime
                    .controller
                    .with(|controller| controller.ui().state.drag.is_some())
                {
                    runtime.dispatch(UiIntent::CancelDrag);
                }
                bridge_subscription.set_value(None);
                let identity_runtime = identity_runtime.clone();
                let decoder_instance = expected_instance_id.clone();
                let message_runtime = runtime.clone();
                // The sandboxed srcdoc has an opaque origin; both directions use the same
                // configured bridge contract.
                let origin = crate::ui::browser_adapter::PAGE_BUILDER_CANVAS_EXPECTED_ORIGIN;
                match fly_leptos::IframeJsonSubscription::subscribe_by_element_id(
                    &iframe_id,
                    origin,
                    move |payload, last_sequence| {
                        let current_instance = identity_runtime.controller.with(|controller| {
                            canvas_instance_id(
                                controller.page_id(),
                                controller.active_page_index(),
                                controller.revision_id(),
                                &controller.editor().revision().project_hash.hex(),
                                controller.editor().revision().command_sequence,
                            )
                        });
                        if current_instance != decoder_instance {
                            return None;
                        }
                        decode_canvas_message(payload, &decoder_instance, last_sequence)
                    },
                    move |message| {
                        handle_canvas_message(
                            &message_runtime,
                            geometry,
                            geometry_limit,
                            ready,
                            pointer,
                            message,
                        )
                    },
                ) {
                    Ok(subscription) => {
                        bridge_subscription.set_value(Some(subscription));
                        // Mount and load can both bind the same document. Keep the outbound
                        // sequence across those binds so the child accepts the newer request.
                        let posted = outbound.try_update_value(|current| {
                            let port = match current {
                                Some((instance, port)) if instance == &expected_instance_id => port,
                                _ => {
                                    let port = fly_web::IframeMessagePort::new(
                                        &expected_instance_id,
                                        origin,
                                    )?;
                                    &mut current.insert((expected_instance_id, port)).1
                                }
                            };
                            port.post_by_element_id(
                                iframe_id,
                                fly_web::IframeBridgeMessage::RequestSnapshot,
                            )
                        });
                        if let Some(Err(error)) = posted {
                            runtime.fail(error.to_string());
                        }
                    }
                    Err(error) => runtime.fail(error.to_string()),
                }
            }
            #[cfg(not(all(target_arch = "wasm32", feature = "wasm-client")))]
            {
                let _ = (&iframe_id, &expected_instance_id, &runtime);
            }
        }
    };

    #[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
    {
        let bind_on_mount = bind_canvas.clone();
        Effect::new(move |_| {
            // Hydration can miss the iframe's initial announcement. Track only attachment:
            // a bridge message can write to the controller and must not trigger another bind.
            if iframe_node.get().is_some() {
                untrack(&bind_on_mount);
            }
        });
    }
    let on_iframe_load = move |_| bind_canvas();

    let viewport_runtime = runtime.clone();
    let viewport_geometry = Memo::new(move |_| {
        viewport_runtime
            .controller
            .with(|controller| viewport_svg_geometry(controller.ui().state.viewport))
    });
    let hovered_runtime = runtime.clone();
    let selected_runtime = runtime.clone();
    let insertion_runtime = runtime.clone();
    let resize_runtime = runtime;

    view! {
        <main class="relative min-w-0 overflow-auto rounded-xl border border-border bg-muted/40 p-4" aria-label="Isolated page canvas">
            <div class="mb-2 flex items-center justify-between text-xs text-muted-foreground">
                <span>{move || if ready.get() { "Canvas connected" } else { "Connecting canvas" }}</span>
                <span>{move || pointer.get().unwrap_or_default()}</span>
            </div>
            {move || geometry_limit.get().map(|limit| {
                let message = format!(
                    "Canvas geometry limit reached: {} components observed, limit {}. Selection and drag/drop overlays are unavailable until the page is simplified.",
                    limit.observed,
                    limit.limit,
                );
                view! {
                    <p class="mb-3 rounded-md border border-amber-500/40 bg-amber-500/10 p-3 text-sm" role="alert">
                        {message}
                    </p>
                }
            })}
            <div class="relative mx-auto w-fit overflow-hidden bg-white shadow-lg">
                <svg
                    class="block overflow-visible"
                    width=move || viewport_geometry.get().rendered_width
                    height=move || viewport_geometry.get().rendered_height
                    viewBox=move || viewport_geometry.get().view_box
                    preserveAspectRatio="none"
                    data-fly-svg-viewport="true"
                >
                    <foreignObject
                        x="0"
                        y="0"
                        width=move || viewport_geometry.get().source_width
                        height=move || viewport_geometry.get().source_height
                    >
                        <div class="h-full w-full overflow-hidden bg-white">
                            <iframe
                                id=move || iframe_id.get()
                                node_ref=iframe_node
                                title="Fly page canvas"
                                // `allow-scripts` without `allow-same-origin` gives the srcdoc
                                // document an opaque origin, which is why the browser adapter is
                                // configured with the matching
                                // `PAGE_BUILDER_CANVAS_EXPECTED_ORIGIN` value. Changing one
                                // without the other breaks canvas messages.
                                sandbox="allow-scripts"
                                srcdoc=move || canvas_srcdoc.get()
                                data-fly-iframe-canvas="true"
                                width=move || viewport_geometry.get().source_width
                                height=move || viewport_geometry.get().source_height
                                class="block border-0 bg-white"
                                on:load=on_iframe_load
                            ></iframe>
                        </div>
                    </foreignObject>
                </svg>
                <OverlayLayer runtime=hovered_runtime kind=OverlayKind::Hovered />
                <OverlayLayer runtime=selected_runtime kind=OverlayKind::Selected />
                <OverlayLayer runtime=insertion_runtime kind=OverlayKind::Insertion />
                <ResizeHandles runtime=resize_runtime />
            </div>
        </main>
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayKind {
    Hovered,
    Selected,
    Insertion,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct OverlayGeometry {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[component]
fn OverlayLayer(runtime: AdminEditorRuntime, kind: OverlayKind) -> impl IntoView {
    let geometry = Memo::new(move |_| {
        runtime.controller.with(|controller| {
            let rect = match kind {
                OverlayKind::Hovered => controller.ui().state.overlays.hovered,
                OverlayKind::Selected => controller.ui().state.overlays.selected,
                OverlayKind::Insertion => controller.ui().state.overlays.insertion,
            };
            overlay_geometry(rect, controller.ui().state.viewport)
        })
    });
    let rect_class = match kind {
        OverlayKind::Hovered => "fill-transparent stroke-blue-400 stroke-1 [stroke-dasharray:4_4]",
        OverlayKind::Selected => {
            "fill-transparent stroke-blue-600 stroke-2 drop-shadow-[0_0_1px_rgba(255,255,255,.8)]"
        }
        OverlayKind::Insertion => "fill-green-600/10 stroke-green-600 stroke-[3]",
    };

    view! {
        <svg
            aria-hidden="true"
            class="pointer-events-none absolute inset-0 h-full w-full overflow-visible"
            class:hidden=move || geometry.get().is_none()
        >
            <rect
                class=rect_class
                x=move || geometry.get().map(|value| value.x).unwrap_or_default()
                y=move || geometry.get().map(|value| value.y).unwrap_or_default()
                width=move || geometry.get().map(|value| value.width).unwrap_or_default()
                height=move || geometry.get().map(|value| value.height).unwrap_or_default()
            ></rect>
        </svg>
    }
}

#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
fn handle_canvas_message(
    runtime: &AdminEditorRuntime,
    geometry: RwSignal<BTreeMap<String, CanvasComponentGeometry>>,
    geometry_limit: RwSignal<Option<CanvasResourceLimit>>,
    ready: RwSignal<bool>,
    pointer: RwSignal<Option<String>>,
    message: CanvasBridgeMessage,
) {
    match message {
        CanvasBridgeMessage::Ready => ready.set(true),
        CanvasBridgeMessage::ViewportChanged {
            width: _,
            height: _,
            scroll_x,
            scroll_y,
            zoom: _,
        } => {
            let current = runtime
                .controller
                .with(|controller| controller.ui().state.viewport);
            runtime.dispatch(UiIntent::SetViewport(ViewportState {
                width: current.width,
                height: current.height,
                zoom: current.zoom,
                scroll_x,
                scroll_y,
            }));
            synchronize_overlays(runtime, geometry);
        }
        CanvasBridgeMessage::GeometrySnapshot {
            components,
            resource_limit,
        } => {
            let exceeded_limit = resource_limit.is_some();
            geometry_limit.set(resource_limit);
            if exceeded_limit {
                // Never hit-test a truncated component list: missing geometry could
                // otherwise leave a stale or incorrect drop target active.
                geometry.set(BTreeMap::new());
                runtime.dispatch(UiIntent::SetSelectedOverlay(None));
                runtime.dispatch(UiIntent::SetHoveredOverlay(None));
                if runtime
                    .controller
                    .with(|controller| controller.ui().state.drag.is_some())
                {
                    runtime.dispatch(UiIntent::CancelDrag);
                }
            } else {
                geometry.set(
                    components
                        .into_iter()
                        .map(|component| (component.component_id.clone(), component))
                        .collect(),
                );
                synchronize_overlays(runtime, geometry);
            }
        }
        CanvasBridgeMessage::PointerMoved { sample } => {
            pointer.set(Some(format!(
                "{:.0}, {:.0}",
                sample.position.x, sample.position.y
            )));
            update_drag_candidates(runtime, geometry, sample.position);
        }
        CanvasBridgeMessage::DragMoved { position } => {
            update_drag_candidates(runtime, geometry, position)
        }
        CanvasBridgeMessage::DropRequested { position } => {
            if !ready.with(|ready| *ready)
                || geometry.with(|items| items.is_empty())
                || geometry_limit.with(|limit| limit.is_some())
            {
                if runtime
                    .controller
                    .with(|controller| controller.ui().state.drag.is_some())
                {
                    runtime.dispatch(UiIntent::CancelDrag);
                }
                return;
            }
            if runtime
                .controller
                .with(|controller| controller.ui().state.drag.is_some())
            {
                update_drag_candidates(runtime, geometry, position);
                let has_legal_candidate = runtime.controller.with(|controller| {
                    controller
                        .ui()
                        .state
                        .drag
                        .as_ref()
                        .and_then(|drag| drag.active_candidate())
                        .is_some_and(|candidate| candidate.legal)
                });
                if has_legal_candidate {
                    runtime.dispatch(UiIntent::Drop);
                } else {
                    // Pointer-up is terminal; do not leave an active drag with no pointer.
                    runtime.dispatch(UiIntent::CancelDrag);
                }
            }
        }
        CanvasBridgeMessage::KeyStroke { stroke } => {
            if let Some(shortcut) = resolve_editor_shortcut(&stroke) {
                dispatch_shortcut(runtime, shortcut);
            }
        }
        CanvasBridgeMessage::CancelDragRequested => {
            if runtime
                .controller
                .with(|controller| controller.ui().state.drag.is_some())
            {
                runtime.dispatch(UiIntent::CancelDrag);
            }
        }
        CanvasBridgeMessage::FocusRequested { component_id } => {
            if geometry_limit.with(|limit| limit.is_none())
                && runtime
                    .controller
                    .with(|controller| controller.ui().state.drag.is_none())
            {
                runtime.dispatch(UiIntent::Select(component_id));
                synchronize_overlays(runtime, geometry);
            }
        }
        CanvasBridgeMessage::HoverRequested { component_id } => {
            if geometry_limit.with(|limit| limit.is_none()) {
                runtime.dispatch(UiIntent::Hover(component_id));
                synchronize_overlays(runtime, geometry);
            } else {
                runtime.dispatch(UiIntent::SetHoveredOverlay(None));
            }
        }
        CanvasBridgeMessage::Teardown => {
            ready.set(false);
            pointer.set(None);
            geometry_limit.set(None);
            geometry.set(BTreeMap::new());
            runtime.dispatch(UiIntent::SetSelectedOverlay(None));
            runtime.dispatch(UiIntent::SetHoveredOverlay(None));
            if runtime
                .controller
                .with(|controller| controller.ui().state.drag.is_some())
            {
                runtime.dispatch(UiIntent::CancelDrag);
            }
        }
    }
}

#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
fn update_drag_candidates(
    runtime: &AdminEditorRuntime,
    geometry: RwSignal<BTreeMap<String, CanvasComponentGeometry>>,
    position: BrowserPoint,
) {
    if runtime
        .controller
        .with(|controller| controller.ui().state.drag.is_none())
    {
        return;
    }
    let geometries = geometry.with(|geometry| geometry.values().cloned().collect::<Vec<_>>());
    let candidates = runtime
        .controller
        .with(|controller| controller.hit_candidates(position, geometries));
    runtime.dispatch(UiIntent::UpdateHitTest(candidates));
}

#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
fn synchronize_overlays(
    runtime: &AdminEditorRuntime,
    geometry: RwSignal<BTreeMap<String, CanvasComponentGeometry>>,
) {
    let (selected, hovered) = runtime.controller.with(|controller| {
        (
            controller.ui().state.selection.component_id.clone(),
            controller.ui().state.selection.hovered_component_id.clone(),
        )
    });
    let selected = selected.and_then(|id| {
        geometry
            .with(|geometry| geometry.get(&id).map(|item| item.rect))
            .map(canvas_rect)
    });
    let hovered = hovered.and_then(|id| {
        geometry
            .with(|geometry| geometry.get(&id).map(|item| item.rect))
            .map(canvas_rect)
    });
    runtime.dispatch(UiIntent::SetSelectedOverlay(selected));
    runtime.dispatch(UiIntent::SetHoveredOverlay(hovered));
}

#[cfg(all(target_arch = "wasm32", feature = "wasm-client"))]
fn canvas_rect(rect: fly_web::BrowserRect) -> CanvasRect {
    CanvasRect {
        x: rect.left,
        y: rect.top,
        width: rect.width,
        height: rect.height,
    }
}

fn viewport_svg_geometry(viewport: ViewportState) -> ViewportSvgGeometry {
    let zoom = f64::from(viewport.zoom.max(0.01));
    ViewportSvgGeometry {
        source_width: viewport.width,
        source_height: viewport.height,
        rendered_width: f64::from(viewport.width) * zoom,
        rendered_height: f64::from(viewport.height) * zoom,
        view_box: format!("0 0 {} {}", viewport.width, viewport.height),
    }
}

fn overlay_geometry(rect: Option<CanvasRect>, viewport: ViewportState) -> Option<OverlayGeometry> {
    let rect = rect?;
    let zoom = f64::from(viewport.zoom.max(0.01));
    Some(OverlayGeometry {
        x: rect.x * zoom,
        y: rect.y * zoom,
        width: rect.width * zoom,
        height: rect.height * zoom,
    })
}

/// Changes after every document command, including undo/redo to a previous content hash.
fn canvas_instance_id(
    page_id: &str,
    active_page_index: usize,
    revision_id: &str,
    project_hash: &str,
    command_sequence: u64,
) -> String {
    fn hex(value: &str) -> String {
        let mut encoded = String::with_capacity(value.len() * 2);
        for byte in value.as_bytes() {
            encoded.push_str(&format!("{byte:02x}"));
        }
        encoded
    }

    format!(
        "fly-canvas-{}-{}-{}-{}-{}",
        hex(page_id),
        active_page_index,
        hex(revision_id),
        project_hash,
        command_sequence
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_identity_tracks_active_page_and_document_snapshot() {
        let first = canvas_instance_id("home", 0, "rev-1", "hash-1", 7);
        assert_ne!(first, canvas_instance_id("home", 1, "rev-1", "hash-1", 7));
        assert_ne!(first, canvas_instance_id("home", 0, "rev-2", "hash-1", 7));
        assert_ne!(first, canvas_instance_id("home", 0, "rev-1", "hash-2", 7));
        assert_ne!(first, canvas_instance_id("about", 0, "rev-1", "hash-1", 7));
        assert_ne!(first, canvas_instance_id("home", 0, "rev-1", "hash-1", 8));
    }

    #[test]
    fn viewport_geometry_preserves_source_dimensions_and_applies_zoom() {
        let geometry = viewport_svg_geometry(ViewportState {
            width: 390,
            height: 844,
            zoom: 0.8,
            ..ViewportState::default()
        });

        assert_eq!(geometry.source_width, 390);
        assert_eq!(geometry.source_height, 844);
        assert!((geometry.rendered_width - 312.0).abs() < 0.000_1);
        assert!((geometry.rendered_height - 675.2).abs() < 0.000_1);
        assert_eq!(geometry.view_box, "0 0 390 844");
    }

    #[test]
    fn overlay_geometry_uses_svg_coordinates_without_css_text() {
        let geometry = overlay_geometry(
            Some(CanvasRect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0,
            }),
            ViewportState {
                zoom: 0.5,
                ..ViewportState::default()
            },
        )
        .expect("geometry");

        assert_eq!(geometry.x, 5.0);
        assert_eq!(geometry.y, 10.0);
        assert_eq!(geometry.width, 15.0);
        assert_eq!(geometry.height, 20.0);
        assert!(overlay_geometry(None, ViewportState::default()).is_none());
    }
}

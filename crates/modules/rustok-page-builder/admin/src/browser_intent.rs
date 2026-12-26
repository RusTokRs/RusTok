use crate::editor::{
    SsrDropRequest, SsrInternalPageLinkRemoveRequest, SsrInternalPageLinkRequest,
    SsrLocalePolicyRequest, SsrLocalizedPageMetadataRequest,
};
use crate::{AdminCanvasController, AdminCanvasEffect, AdminCanvasError};
use fly::{
    ComponentPatch, DesignToken, EditorCommand, GrapesJsCodec, PageCommand, PageLocator,
    PageMetadata, PagePatch, ProjectHash, StyleRuleCommand, StyleRuleScope, ThemeCommand,
    blank_page,
};
use fly_browser::{BrowserIntentEnvelope, BrowserIntentError};
use fly_ui::{
    EditorShortcut, KeyStroke, StyleEntry, UiIntent, resolve_editor_shortcut, style_patch,
};
use rustok_page_builder_ports::dto::{
    PageBuilderCapabilityRequest, PageBuilderPreviewRuntime, PreviewPageBuilderInput,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BrowserIntentDispatchResult {
    pub page_id: String,
    pub revision_id: String,
    pub project_hash: String,
    pub command_sequence: u64,
    pub dirty: bool,
    pub selected_component_id: Option<String>,
    /// Full project document, serialized only for mutating intents
    /// (audit §5.1). Non-mutating intents such as `select`/`hover` answer
    /// with a lightweight snapshot: no consumer of the browser-intent
    /// response reads `project_data` — server-side canvases re-render from
    /// their own controller state and the browser client reloads the page
    /// after mutations — so shipping megabytes of unchanged JSON on every
    /// click was pure overhead. Absent in serialized form when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_data: Option<Value>,
    #[serde(default)]
    pub effects: Vec<BrowserIntentEffect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrowserIntentEffect {
    Request {
        request: PageBuilderCapabilityRequest,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_hash: Option<String>,
        command_sequence: u64,
    },
    Announce {
        message: String,
    },
}

pub fn dispatch_browser_intent(
    controller: &mut AdminCanvasController,
    envelope: BrowserIntentEnvelope,
) -> Result<BrowserIntentDispatchResult, BrowserIntentDispatchError> {
    let envelope = envelope.normalized()?;
    if let Some(request_page_id) = envelope.page_id.as_deref()
        && request_page_id != controller.page_id()
    {
        return Err(BrowserIntentDispatchError::PageScopeConflict {
            expected: controller.page_id().to_string(),
            actual: request_page_id.to_string(),
        });
    }
    validate_revision(controller, &envelope)?;
    let mutating = is_mutating_intent(&envelope);
    // An intent is one user gesture even when it internally performs several
    // controller operations (selection hint + insert, create/move page + activate). A later failure must not commit only the
    // first steps. Read-only hot paths without hints keep their clone-free path.
    let applies_selection_hint = envelope.payload.get("selected_component_id").is_some()
        && !intent_skips_selection_hint(&envelope.intent);
    let snapshot = (mutating || applies_selection_hint).then(|| controller.clone());
    let dispatched = (|| {
        if applies_selection_hint {
            apply_selection_hint(
                controller,
                &envelope.payload,
                !intent_requires_selection_context(&envelope.intent),
            )?;
        }
        let effects = dispatch_named_intent(controller, &envelope.intent, &envelope.payload)?;
        // Read-only intents return lightweight snapshots; mutating ones include
        // the full document for the consumer's current response contract.
        result(controller, effects, mutating)
    })();
    if dispatched.is_err()
        && let Some(snapshot) = snapshot
    {
        *controller = snapshot;
    }
    dispatched
}

fn dispatch_named_intent(
    controller: &mut AdminCanvasController,
    intent: &str,
    payload: &Value,
) -> Result<Vec<AdminCanvasEffect>, BrowserIntentDispatchError> {
    let effects = match intent {
        "select" | "focus_requested" => {
            controller.dispatch(UiIntent::Select(optional_component_id(payload)))?
        }
        "hover" | "hover_requested" => {
            controller.dispatch(UiIntent::Hover(optional_component_id(payload)))?
        }
        "insert_block" => {
            let block_id = required_string(payload, "block_id")?;
            let intent = controller
                .insert_palette_block_intent(block_id)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "drop" => {
            let request = serde_json::from_value::<SsrDropRequest>(payload.clone())
                .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let intent = controller
                .ssr_drop_intent(request)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            let effects = controller.dispatch(intent)?;
            controller.dispatch(UiIntent::CancelDrag)?;
            effects
        }
        "patch_selected" => {
            let patch = serde_json::from_value::<ComponentPatch>(
                payload
                    .get("patch")
                    .cloned()
                    .unwrap_or_else(|| payload.clone()),
            )
            .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let expected_component_id = payload.get("component_id").and_then(Value::as_str);
            let intent = controller
                .ssr_selected_style_patch_intent(expected_component_id, patch)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "set_locale_policy" => {
            let request = serde_json::from_value::<SsrLocalePolicyRequest>(payload.clone())
                .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let intent = controller
                .ssr_locale_policy_intent(request)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "clear_locale_policy" => match controller.ssr_clear_locale_policy_intent() {
            Some(intent) => controller.dispatch(intent)?,
            None => Vec::new(),
        },
        "upsert_localized_page_metadata" => {
            let request =
                serde_json::from_value::<SsrLocalizedPageMetadataRequest>(payload.clone())
                    .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let intent = controller
                .ssr_localized_page_metadata_intent(request)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "set_internal_page_link" => {
            let request = serde_json::from_value::<SsrInternalPageLinkRequest>(payload.clone())
                .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let intent = controller
                .ssr_internal_page_link_intent(request)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "remove_internal_page_link" => {
            let request =
                serde_json::from_value::<SsrInternalPageLinkRemoveRequest>(payload.clone())
                    .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let intent = controller
                .ssr_remove_internal_page_link_intent(request)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "begin_palette_drag" => {
            let block_id = required_string(payload, "block_id")?;
            let intent = controller
                .begin_palette_drag_intent(block_id)
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "begin_selected_move" => {
            if payload.get("selected_component_id").is_some() {
                let component_id = required_string(payload, "selected_component_id")?;
                let before = controller.clone();
                let result = (|| {
                    controller.dispatch(UiIntent::Select(Some(component_id.to_string())))?;
                    let intent = controller
                        .begin_selected_move_intent()
                        .map_err(BrowserIntentDispatchError::Authoring)?;
                    Ok::<_, BrowserIntentDispatchError>(controller.dispatch(intent)?)
                })();
                match result {
                    Ok(effects) => effects,
                    Err(error) => {
                        *controller = before;
                        return Err(error);
                    }
                }
            } else {
                // Leptos and the classic browser adapter select the layer before arming a move.
                // Keep their existing two-step contract while Dioxus uses the atomic payload.
                let intent = controller
                    .begin_selected_move_intent()
                    .map_err(BrowserIntentDispatchError::Authoring)?;
                controller.dispatch(intent)?
            }
        }
        "remove_selected" => {
            let intent = controller
                .remove_selected_intent()
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "move_selected_up" => {
            let intent = controller
                .move_selected_up_intent()
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "move_selected_down" => {
            let intent = controller
                .move_selected_down_intent()
                .map_err(BrowserIntentDispatchError::Authoring)?;
            controller.dispatch(intent)?
        }
        "undo" => controller.dispatch(UiIntent::Undo)?,
        "redo" => controller.dispatch(UiIntent::Redo)?,
        "copy" => controller.dispatch(UiIntent::CopySelection)?,
        "cut" => controller.dispatch(UiIntent::CutSelection)?,
        "paste" => controller.dispatch(UiIntent::PasteClipboard)?,
        "duplicate" => controller.dispatch(UiIntent::DuplicateSelection)?,
        "cancel_drag" | "cancel_drag_requested" => controller.dispatch(UiIntent::CancelDrag)?,
        "set_theme_token" => {
            let name = required_string(payload, "name")?;
            let value = required_string(payload, "value")?;
            controller.dispatch(UiIntent::execute(EditorCommand::Theme {
                command: ThemeCommand::Upsert {
                    token: DesignToken {
                        name: name.to_string(),
                        value: value.to_string(),
                    },
                },
            }))?
        }
        "remove_theme_token" => {
            let name = required_string(payload, "name")?;
            controller.dispatch(UiIntent::execute(EditorCommand::Theme {
                command: ThemeCommand::Remove {
                    name: name.to_string(),
                },
            }))?
        }
        "save" => controller.dispatch(UiIntent::RequestSave)?,
        "render_server_preview" => preview_request(controller, payload)?,
        "create_page" if is_ssr_page_form(payload) => {
            let effects = dispatch_ssr_form(controller, intent, payload)?;
            open_created_page(controller, effects)?
        }
        "activate_page" | "remove_page" | "rename_page" | "patch_page_metadata"
            if is_ssr_page_form(payload) =>
        {
            dispatch_ssr_form(controller, intent, payload)?
        }
        "activate_page" => {
            let page_index = index_field(payload, "page_index")?;
            let page_id = payload
                .get("page_id")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            controller.dispatch(UiIntent::ActivatePage {
                page_id,
                page_index,
            })?
        }
        "create_page" => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("Untitled page")
                .to_string();
            let document = controller.editor().document();
            let id = document.suggest_page_id(&name);
            let index = document.project().pages.len();
            let effects = controller.dispatch(UiIntent::execute(EditorCommand::Page {
                command: PageCommand::Add {
                    index,
                    page: Box::new(blank_page(id, name)),
                },
            }))?;
            open_created_page(controller, effects)?
        }
        "remove_page" => {
            let page_index = index_field(payload, "page_index")?;
            let page_id = payload
                .get("page_id")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let locator = match page_id {
                Some(page_id) => PageLocator::by_id(page_id),
                None => PageLocator::by_index(page_index),
            };
            controller.dispatch(UiIntent::execute(EditorCommand::Page {
                command: PageCommand::Remove { locator },
            }))?
        }
        "rename_page" => {
            let locator = page_locator_from_payload(payload)?;
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    BrowserIntentDispatchError::Payload("rename_page requires a name".to_string())
                })?;
            let mut fields = serde_json::Map::new();
            fields.insert("name".to_string(), Value::String(name.to_string()));
            if let Some(new_page_id) = payload
                .get("new_page_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|new_page_id| !new_page_id.is_empty())
            {
                fields.insert("id".to_string(), Value::String(new_page_id.to_string()));
            }
            if let Some(metadata_value) = payload.get("metadata") {
                let metadata: PageMetadata = serde_json::from_value(metadata_value.clone())
                    .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
                for (field, value) in metadata.normalized().into_page_patch().fields {
                    fields.insert(field, value);
                }
            }
            controller.dispatch(UiIntent::execute(EditorCommand::Page {
                command: PageCommand::Patch {
                    locator,
                    patch: PagePatch {
                        fields,
                        ..PagePatch::default()
                    },
                },
            }))?
        }
        "patch_page_metadata" => {
            let locator = page_locator_from_payload(payload)?;
            let metadata_value = payload.get("metadata").cloned().ok_or_else(|| {
                BrowserIntentDispatchError::Payload(
                    "patch_page_metadata requires metadata".to_string(),
                )
            })?;
            let metadata: PageMetadata = serde_json::from_value(metadata_value)
                .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            controller.dispatch(UiIntent::execute(EditorCommand::Page {
                command: PageCommand::Patch {
                    locator,
                    patch: metadata.normalized().into_page_patch(),
                },
            }))?
        }
        "move_page" => {
            let locator = page_locator_from_payload(payload)?;
            let target_index = index_field(payload, "target_index")?;
            let source_index = locator
                .resolve(controller.editor().document())
                .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            let mut effects = controller.dispatch(UiIntent::execute(EditorCommand::Page {
                command: PageCommand::Move {
                    locator: locator.clone(),
                    index: target_index,
                },
            }))?;
            let landed_index = if source_index < target_index {
                target_index.saturating_sub(1)
            } else {
                target_index
            };
            let page_id = controller
                .page_summaries()
                .into_iter()
                .find(|page| page.index == landed_index)
                .and_then(|page| page.id);
            effects.extend(controller.dispatch(UiIntent::ActivatePage {
                page_id,
                page_index: landed_index,
            })?);
            effects
        }
        "upsert_style_rule" => {
            let component_id = required_string(payload, "component_id")?;
            let scope_kind = required_string(payload, "scope_kind")?;
            let scope_value = required_string(payload, "scope_value")?;
            let property = required_string(payload, "property")?;
            let value = payload
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let remove = payload
                .get("remove")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let scope = style_rule_scope_from_payload(scope_kind, scope_value)?;
            let entry = StyleEntry {
                property: property.to_string(),
                value: if remove { String::new() } else { value },
            };
            let patch = style_patch([entry]).map_err(|errors| {
                BrowserIntentDispatchError::Payload(
                    errors
                        .into_iter()
                        .map(|error| format!("{}: {}", error.property, error.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })?;
            let mut declarations = patch
                .style
                .and_then(|style| style.as_object().cloned())
                .unwrap_or_default();
            if remove {
                declarations.remove(property);
            }
            controller.dispatch(UiIntent::execute(EditorCommand::StyleRule {
                command: StyleRuleCommand::UpsertComponentRule {
                    component_id: component_id.to_string(),
                    scope,
                    declarations,
                    remove_properties: patch.remove_style_properties,
                },
            }))?
        }
        "key_stroke" => {
            let stroke_value = payload
                .get("stroke")
                .cloned()
                .unwrap_or_else(|| payload.clone());
            let stroke = serde_json::from_value::<KeyStroke>(stroke_value)
                .map_err(|error| BrowserIntentDispatchError::Payload(error.to_string()))?;
            dispatch_shortcut(controller, stroke)?
        }
        "drop_requested" | "drag_moved" => {
            return Err(BrowserIntentDispatchError::GeometryRequired(
                intent.to_string(),
            ));
        }
        other => dispatch_ssr_form(controller, other, payload)?,
    };
    Ok(effects)
}

/// Resolves an intent through the classic SSR form resolver and dispatches the result.
fn dispatch_ssr_form(
    controller: &mut AdminCanvasController,
    intent: &str,
    payload: &Value,
) -> Result<Vec<AdminCanvasEffect>, BrowserIntentDispatchError> {
    match controller
        .ssr_form_intent(intent, payload)
        .map_err(BrowserIntentDispatchError::Authoring)?
    {
        Some(ui_intent) => Ok(controller.dispatch(ui_intent)?),
        None => Err(BrowserIntentDispatchError::Unsupported(intent.to_string())),
    }
}

/// Moves the editor to the page a `create_page` intent has just appended.
///
/// Creating a page is one gesture in both payload shapes: the page is appended, and the editor
/// opens it so that the author fills the page that was asked for. The two `create_page` arms
/// differ in how the page gets its id and call this for the rest, so the shapes cannot drift
/// apart again: the form shape used to append the page and leave the editor where it was.
///
/// The activation is a separate navigation step and no part of the page command, so `undo`
/// removes the page and the editor falls back to the last page that is left.
fn open_created_page(
    controller: &mut AdminCanvasController,
    mut effects: Vec<AdminCanvasEffect>,
) -> Result<Vec<AdminCanvasEffect>, BrowserIntentDispatchError> {
    let Some(created) = controller.page_summaries().pop() else {
        return Ok(effects);
    };
    effects.extend(controller.dispatch(UiIntent::ActivatePage {
        page_id: created.id,
        page_index: created.index,
    })?);
    Ok(effects)
}

/// `true` when a page intent carries the payload of a classic SSR form.
///
/// `activate_page`, `create_page`, `remove_page`, `rename_page` and `patch_page_metadata`
/// arrive in two shapes under one wire name. The typed envelopes of the adapter workspaces
/// (`BrowserIntentEnvelope::remove_page` and its siblings) address a page by `page_index`, and
/// the `create_page` envelope names no page at all. The SSR inspector forms have no index to
/// send: they name the page by `page_id` alone and send the fields of their `Ssr*Request`.
///
/// The arms of [`dispatch_named_intent`] for these names read the envelope shape. A form
/// payload that reached them failed on the missing `page_index`, or — for `create_page` — lost
/// the page id the author typed, and the form resolver that owns the shape was never asked.
fn is_ssr_page_form(payload: &Value) -> bool {
    payload.get("page_index").is_none() && payload.get("page_id").is_some()
}

fn dispatch_shortcut(
    controller: &mut AdminCanvasController,
    stroke: KeyStroke,
) -> Result<Vec<AdminCanvasEffect>, BrowserIntentDispatchError> {
    let shortcut = resolve_editor_shortcut(&stroke)
        .ok_or_else(|| BrowserIntentDispatchError::Unsupported("key_stroke".to_string()))?;
    match shortcut {
        EditorShortcut::Undo => Ok(controller.dispatch(UiIntent::Undo)?),
        EditorShortcut::Redo => Ok(controller.dispatch(UiIntent::Redo)?),
        EditorShortcut::Save => Ok(controller.dispatch(UiIntent::RequestSave)?),
        EditorShortcut::Copy => Ok(controller.dispatch(UiIntent::CopySelection)?),
        EditorShortcut::Cut => Ok(controller.dispatch(UiIntent::CutSelection)?),
        EditorShortcut::Paste => Ok(controller.dispatch(UiIntent::PasteClipboard)?),
        EditorShortcut::Duplicate => Ok(controller.dispatch(UiIntent::DuplicateSelection)?),
        EditorShortcut::DeleteSelection => {
            let intent = controller
                .remove_selected_intent()
                .map_err(BrowserIntentDispatchError::Authoring)?;
            Ok(controller.dispatch(intent)?)
        }
        EditorShortcut::Cancel => Ok(controller.dispatch(UiIntent::CancelDrag)?),
        EditorShortcut::MoveSelectionUp => {
            let intent = controller
                .move_selected_up_intent()
                .map_err(BrowserIntentDispatchError::Authoring)?;
            Ok(controller.dispatch(intent)?)
        }
        EditorShortcut::MoveSelectionDown => {
            let intent = controller
                .move_selected_down_intent()
                .map_err(BrowserIntentDispatchError::Authoring)?;
            Ok(controller.dispatch(intent)?)
        }
    }
}

fn validate_revision(
    controller: &AdminCanvasController,
    envelope: &BrowserIntentEnvelope,
) -> Result<(), BrowserIntentDispatchError> {
    let current_sequence = controller.editor().revision().command_sequence;
    match envelope.command_sequence {
        Some(sequence) if sequence != current_sequence => {
            return Err(BrowserIntentDispatchError::CommandSequenceConflict {
                expected: current_sequence,
                actual: sequence,
            });
        }
        None if envelope.operation_id.is_some() => {
            return Err(BrowserIntentDispatchError::MissingField(
                "command_sequence".to_string(),
            ));
        }
        _ => {}
    }
    if !is_mutating_intent(envelope) {
        return Ok(());
    }
    // A supplied command sequence must match the live document. Strict receipt-backed
    // requests must carry it; a stale sequence must never be upgraded into a write against
    // the current document, even when undo/redo restored the same project hash.
    // Mutations are also bound to the exact page, revision and project hash.
    let page_id = envelope
        .page_id
        .as_deref()
        .ok_or_else(|| BrowserIntentDispatchError::MissingField("page_id".to_string()))?;
    if page_id != controller.page_id() {
        return Err(BrowserIntentDispatchError::PageScopeConflict {
            expected: controller.page_id().to_string(),
            actual: page_id.to_string(),
        });
    }
    let revision = envelope
        .revision
        .as_deref()
        .ok_or_else(|| BrowserIntentDispatchError::MissingField("revision".to_string()))?;
    if revision != controller.revision_id() {
        return Err(BrowserIntentDispatchError::RevisionConflict {
            expected: controller.revision_id().to_string(),
            actual: revision.to_string(),
        });
    }
    let project_hash = envelope
        .project_hash
        .as_deref()
        .ok_or_else(|| BrowserIntentDispatchError::MissingField("project_hash".to_string()))?;
    let expected = controller.editor().revision().project_hash.hex();
    if project_hash != expected {
        return Err(BrowserIntentDispatchError::ProjectHashConflict {
            expected,
            actual: project_hash.to_string(),
        });
    }
    Ok(())
}

fn is_mutating_intent(envelope: &BrowserIntentEnvelope) -> bool {
    envelope.is_mutating()
        || matches!(
            envelope.intent.as_str(),
            "patch_component_property"
                | "patch_selected"
                | "patch_page_metadata"
                | "set_locale_policy"
                | "clear_locale_policy"
                | "upsert_localized_page_metadata"
                | "set_internal_page_link"
                | "remove_internal_page_link"
                | "create_page"
                | "rename_page"
                | "remove_page"
                | "move_page"
                | "upsert_style_rule"
        )
}

fn intent_skips_selection_hint(intent: &str) -> bool {
    matches!(
        intent,
        "select" | "focus_requested" | "activate_page" | "create_page" | "resolve_operation"
    )
}

fn intent_requires_selection_context(intent: &str) -> bool {
    matches!(
        intent,
        "insert_block"
            | "begin_selected_move"
            | "remove_selected"
            | "move_selected_up"
            | "move_selected_down"
            | "copy"
            | "cut"
            | "paste"
            | "duplicate"
            | "patch_selected"
    )
}

fn apply_selection_hint(
    controller: &mut AdminCanvasController,
    payload: &Value,
    ignore_missing_component: bool,
) -> Result<(), BrowserIntentDispatchError> {
    let Some(component_id) = payload
        .get("selected_component_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|component_id| !component_id.is_empty())
    else {
        return Ok(());
    };
    if !controller.component_on_active_page(component_id) {
        if ignore_missing_component {
            return Ok(());
        }
        return Err(BrowserIntentDispatchError::Authoring(format!(
            "selected component `{component_id}` does not exist on the active page"
        )));
    }
    controller.dispatch(UiIntent::Select(Some(component_id.to_string())))?;
    Ok(())
}

fn result(
    controller: &AdminCanvasController,
    effects: Vec<AdminCanvasEffect>,
    include_project_data: bool,
) -> Result<BrowserIntentDispatchResult, BrowserIntentDispatchError> {
    let revision = controller.editor().revision();
    Ok(BrowserIntentDispatchResult {
        page_id: controller.page_id().to_string(),
        revision_id: controller.revision_id().to_string(),
        project_hash: revision.project_hash.hex(),
        command_sequence: revision.command_sequence,
        dirty: revision.dirty,
        selected_component_id: controller.ui().state.selection.component_id.clone(),
        project_data: if include_project_data {
            Some(GrapesJsCodec::encode_value(controller.editor().document())?)
        } else {
            None
        },
        effects: effects.into_iter().map(effect).collect(),
    })
}

/// Builds the preview request for the page the editor is on.
///
/// This is the SSR path of the preview panel: a server-rendered editor has no handler to call, so
/// the form posts this intent and the host resolves it here. The request carries a one-page
/// document — the preview shows the page being edited, not the whole project — and the runtime
/// context the form supplied, because an SSR render has no in-memory signal to read it from.
///
/// A preview is not a publish: it produces a `Preview` request, which the consumer executes
/// without persisting anything or advancing a revision.
fn preview_request(
    controller: &AdminCanvasController,
    payload: &Value,
) -> Result<Vec<AdminCanvasEffect>, BrowserIntentDispatchError> {
    let project_data = controller.active_page_project()?;
    let runtime = PageBuilderPreviewRuntime::new(
        optional_object(payload, "runtime_context"),
        optional_trimmed_string(payload, "runtime_scenario_id"),
    );
    // The command sequence identifies the render a preview answers, so a response for a draft the
    // editor has since moved on from is recognizable rather than silently applied.
    let command_sequence = controller.editor().revision().command_sequence;
    Ok(vec![AdminCanvasEffect::Request {
        request: PageBuilderCapabilityRequest::Preview(
            PreviewPageBuilderInput::new(controller.page_id(), project_data).with_runtime(runtime),
        ),
        expected_hash: None,
        command_sequence,
    }])
}

fn effect(effect: AdminCanvasEffect) -> BrowserIntentEffect {
    match effect {
        AdminCanvasEffect::Request {
            request,
            expected_hash,
            command_sequence,
        } => BrowserIntentEffect::Request {
            request,
            expected_hash: expected_hash.map(ProjectHash::hex),
            command_sequence,
        },
        AdminCanvasEffect::Announce(message) => BrowserIntentEffect::Announce { message },
    }
}

fn optional_component_id(payload: &Value) -> Option<String> {
    payload
        .get("component_id")
        .or_else(|| payload.get("selected_component_id"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn required_string<'a>(
    payload: &'a Value,
    field: &str,
) -> Result<&'a str, BrowserIntentDispatchError> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| BrowserIntentDispatchError::MissingField(field.to_string()))
}

/// An optional runtime-context object, empty when the payload carries none.
///
/// A preview of the empty context is still a useful preview, so a missing or non-object value falls
/// back to `{}` rather than failing the whole render.
fn optional_object(payload: &Value, field: &str) -> Value {
    payload
        .get(field)
        .filter(|value| value.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()))
}

/// An optional trimmed string field, treated as absent when it is empty.
fn optional_trimmed_string(payload: &Value, field: &str) -> Option<String> {
    payload
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

fn index_field(payload: &Value, field: &str) -> Result<usize, BrowserIntentDispatchError> {
    let value = payload
        .get(field)
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|value| value.parse().ok()))
        })
        .ok_or_else(|| BrowserIntentDispatchError::MissingField(field.to_string()))?;
    usize::try_from(value).map_err(|_| {
        BrowserIntentDispatchError::Payload(format!(
            "index field `{field}` exceeds the platform index range"
        ))
    })
}

#[derive(Debug, thiserror::Error)]
pub enum BrowserIntentDispatchError {
    #[error(transparent)]
    Envelope(#[from] BrowserIntentError),
    #[error(transparent)]
    Canvas(#[from] AdminCanvasError),
    #[error(transparent)]
    Fly(#[from] fly::FlyError),
    #[error("browser intent payload is invalid: {0}")]
    Payload(String),
    #[error("browser intent is missing field `{0}`")]
    MissingField(String),
    #[error("unsupported browser intent `{0}`")]
    Unsupported(String),
    #[error("browser intent `{0}` requires geometry-resolved hit-test state")]
    GeometryRequired(String),
    #[error("browser authoring intent failed: {0}")]
    Authoring(String),
    #[error("browser revision conflict: expected `{expected}`, received `{actual}`")]
    RevisionConflict { expected: String, actual: String },
    #[error("browser project hash conflict: expected `{expected}`, received `{actual}`")]
    ProjectHashConflict { expected: String, actual: String },
    #[error("browser command sequence conflict: expected {expected}, received {actual}")]
    CommandSequenceConflict { expected: u64, actual: u64 },
    #[error("browser page scope conflict: expected `{expected}`, received `{actual}`")]
    PageScopeConflict { expected: String, actual: String },
}

fn style_rule_scope_from_payload(
    scope_kind: &str,
    scope_value: &str,
) -> Result<StyleRuleScope, BrowserIntentDispatchError> {
    match scope_kind {
        "media" => {
            // SSR forms submit the stable breakpoint ID; typed callers may still
            // submit a custom media query. Normalize IDs to the canonical query.
            let query = fly_ui::responsive_breakpoint(scope_value)
                .map(|breakpoint| breakpoint.media_query)
                .unwrap_or_else(|| scope_value.to_string());
            Ok(StyleRuleScope::Media { query })
        }
        "state" => Ok(StyleRuleScope::State {
            pseudo: scope_value.to_string(),
        }),
        other => Err(BrowserIntentDispatchError::Payload(format!(
            "unknown style rule scope kind `{other}`"
        ))),
    }
}

fn page_locator_from_payload(payload: &Value) -> Result<PageLocator, BrowserIntentDispatchError> {
    let page_index = index_field(payload, "page_index")?;
    let page_id = payload
        .get("page_id")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Ok(match page_id {
        Some(page_id) => PageLocator::by_id(page_id),
        None => PageLocator::by_index(page_index),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fly_browser::FLY_BROWSER_PROTOCOL;
    use serde_json::json;

    fn controller() -> AdminCanvasController {
        AdminCanvasController::new(
            "home",
            "rev-1",
            json!({
                "pages": [{
                    "id": "home",
                    "component": {
                        "id": "root",
                        "type": "wrapper",
                        "components": [
                            { "id": "hero", "type": "section" },
                            { "id": "link", "type": "link" }
                        ]
                    }
                }, {
                    "id": "about",
                    "flyPageMeta": { "slug": "about" },
                    "component": { "id": "about-root", "type": "wrapper" }
                }]
            }),
        )
        .expect("controller")
    }

    fn intent(intent: &str, payload: Value) -> BrowserIntentEnvelope {
        let controller = controller();
        intent_for(&controller, intent, payload)
    }

    fn intent_for(
        controller: &AdminCanvasController,
        intent: &str,
        payload: Value,
    ) -> BrowserIntentEnvelope {
        BrowserIntentEnvelope {
            protocol: FLY_BROWSER_PROTOCOL.to_string(),
            instance_id: "canvas-a".to_string(),
            intent: intent.to_string(),
            payload,
            sequence: Some(1),
            command_sequence: None,
            page_id: Some(controller.page_id().to_string()),
            revision: Some(controller.revision_id().to_string()),
            project_hash: Some(controller.editor().revision().project_hash.hex()),
            draft_token: None,
            draft_generation: None,
            operation_id: None,
        }
    }

    #[test]
    fn stale_selection_hints_are_optional_only_for_non_component_intents() {
        let mut controller = controller();
        let about = intent_for(
            &controller,
            "activate_page",
            json!({ "page_index": 1, "page_id": "about" }),
        );
        dispatch_browser_intent(&mut controller, about).expect("activate about page");
        let stale = json!({ "selected_component_id": "hero" });

        controller
            .dispatch(UiIntent::Select(Some("about-root".to_string())))
            .expect("select active root");
        let before = controller.clone();
        assert!(apply_selection_hint(&mut controller, &stale, true).is_ok());
        assert_eq!(
            controller, before,
            "ignored hint must not clear the selection"
        );
        assert!(apply_selection_hint(&mut controller, &stale, false).is_err());
        assert_eq!(controller, before);

        let insert = intent_for(
            &controller,
            "insert_block",
            json!({ "block_id": "text", "selected_component_id": "hero" }),
        );
        assert!(matches!(
            dispatch_browser_intent(&mut controller, insert),
            Err(BrowserIntentDispatchError::Authoring(_))
        ));
        assert_eq!(controller, before, "stale intent must not insert elsewhere");
    }

    #[test]
    fn page_navigation_ignores_a_stale_component_selection_hint() {
        let mut controller = controller();
        let about = intent_for(
            &controller,
            "activate_page",
            json!({ "page_index": 1, "page_id": "about" }),
        );
        dispatch_browser_intent(&mut controller, about).expect("activate about page");
        assert_eq!(controller.active_page_index(), 1);

        let home = intent_for(
            &controller,
            "activate_page",
            json!({
                "page_index": 0,
                "page_id": "home",
                "selected_component_id": "hero"
            }),
        );
        dispatch_browser_intent(&mut controller, home)
            .expect("stale selection hint must not block page navigation");
        assert_eq!(controller.active_page_index(), 0);
    }

    #[test]
    fn style_rule_scope_resolves_builtin_breakpoint_ids_to_media_queries() {
        let breakpoint = fly_ui::builtin_responsive_breakpoints()
            .into_iter()
            .next()
            .expect("a built-in responsive breakpoint");
        let scope = style_rule_scope_from_payload("media", breakpoint.id.as_str())
            .expect("media breakpoint ID");

        match scope {
            StyleRuleScope::Media { query } => assert_eq!(query, breakpoint.media_query),
            _ => panic!("expected media scope"),
        }
    }

    #[test]
    fn style_rule_scope_preserves_custom_media_queries() {
        let query = "@media (min-width: 42rem)";
        let scope = style_rule_scope_from_payload("media", query).expect("custom media query");

        match scope {
            StyleRuleScope::Media { query: actual } => assert_eq!(actual, query),
            _ => panic!("expected media scope"),
        }
    }

    #[test]
    fn upsert_style_rule_accepts_builtin_breakpoint_ids_from_ssr_forms() {
        let mut controller = controller();
        let breakpoint = fly_ui::builtin_responsive_breakpoints()
            .into_iter()
            .next()
            .expect("a built-in responsive breakpoint");

        dispatch_browser_intent(
            &mut controller,
            intent(
                "upsert_style_rule",
                json!({
                    "component_id": "hero",
                    "scope_kind": "media",
                    "scope_value": breakpoint.id,
                    "property": "display",
                    "value": "grid"
                }),
            ),
        )
        .expect("SSR style form breakpoint ID");
    }

    #[test]
    fn render_server_preview_yields_a_preview_request_for_the_active_page() {
        let mut controller = controller();
        controller
            .dispatch(UiIntent::ActivatePage {
                page_id: Some("about".to_string()),
                page_index: 1,
            })
            .expect("activate second page");
        let before = controller.editor().revision();
        let sequence = before.command_sequence;
        let hash = before.project_hash.hex();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "render_server_preview",
                json!({
                    "runtime_context": { "locale": "fr-FR" },
                    "runtime_scenario_id": "growth"
                }),
            ),
        )
        .expect("preview");

        assert_eq!(result.effects.len(), 1, "a preview is exactly one request");
        let BrowserIntentEffect::Request {
            request,
            expected_hash,
            command_sequence,
        } = &result.effects[0]
        else {
            panic!("a preview intent must produce a request");
        };
        assert!(expected_hash.is_none());
        assert_eq!(*command_sequence, sequence);
        let PageBuilderCapabilityRequest::Preview(preview) = request else {
            panic!("a preview intent must not produce a publish request");
        };
        assert_eq!(preview.page_id, "home");
        assert_eq!(
            preview.runtime.context,
            json!({ "locale": "fr-FR" }),
            "the form carries the runtime context an SSR render has no signal for"
        );
        assert_eq!(preview.runtime.scenario_id.as_deref(), Some("growth"));
        // The preview shows the page being edited, not the whole project.
        let pages = preview.project_data["pages"]
            .as_array()
            .expect("one-page document");
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0]["id"], "about");
        // Previewing is an authoring read: it neither dirties the draft nor advances a revision.
        assert!(!result.dirty);
        assert_eq!(result.command_sequence, sequence);
        assert_eq!(result.project_hash, hash);
        assert!(result.project_data.is_none());
    }

    #[test]
    fn render_server_preview_tolerates_an_absent_or_malformed_runtime_context() {
        for payload in [json!({}), json!({ "runtime_context": "not-an-object" })] {
            let mut controller = controller();
            let result =
                dispatch_browser_intent(&mut controller, intent("render_server_preview", payload))
                    .expect("preview");
            let request = result
                .effects
                .iter()
                .find_map(|effect| match effect {
                    BrowserIntentEffect::Request { request, .. } => Some(request),
                    BrowserIntentEffect::Announce { .. } => None,
                })
                .expect("request");
            let PageBuilderCapabilityRequest::Preview(preview) = request else {
                panic!("expected a preview request");
            };
            assert_eq!(preview.runtime.context, json!({}));
            assert_eq!(preview.runtime.scenario_id, None);
        }
    }

    #[test]
    fn mutating_browser_requests_reject_stale_command_sequences_even_when_hash_matches() {
        let mut controller = controller();
        let before = controller.clone();
        let current_sequence = controller.editor().revision().command_sequence;
        let mut request = intent("insert_block", json!({ "block_id": "text" }));
        request.page_id = Some(controller.page_id().to_string());
        request.revision = Some(controller.revision_id().to_string());
        request.project_hash = Some(controller.editor().revision().project_hash.hex());
        request.command_sequence = Some(current_sequence + 1);

        assert!(matches!(
            dispatch_browser_intent(&mut controller, request.clone()),
            Err(BrowserIntentDispatchError::CommandSequenceConflict {
                expected,
                actual
            }) if expected == current_sequence && actual == current_sequence + 1
        ));

        let mut missing_sequence = request;
        missing_sequence.command_sequence = None;
        missing_sequence.operation_id = Some("strict-operation".to_string());
        assert!(matches!(
            dispatch_browser_intent(&mut controller, missing_sequence),
            Err(BrowserIntentDispatchError::MissingField(field))
                if field == "command_sequence"
        ));
        assert_eq!(controller, before);
    }

    #[test]
    fn browser_duplicate_button_and_shortcut_share_the_same_operation() {
        for (name, payload) in [
            ("duplicate", json!({})),
            (
                "key_stroke",
                json!({
                    "key": "d",
                    "code": "KeyD",
                    "modifiers": { "control": true, "shift": false, "alt": false, "meta": false },
                    "repeat": false,
                    "editing_text": false
                }),
            ),
        ] {
            let mut controller = controller();
            controller
                .dispatch(UiIntent::Select(Some("hero".to_string())))
                .expect("select container");
            let request = intent_for(&controller, name, payload);
            let result = dispatch_browser_intent(&mut controller, request).expect("duplicate");
            assert!(matches!(
                result.effects.as_slice(),
                [BrowserIntentEffect::Announce { message }] if message == "Component duplicated"
            ));
            let id = controller.editor().selection().expect("duplicate selected");
            let location = controller
                .editor()
                .document()
                .component_location(id)
                .expect("sibling");
            assert_eq!(location.parent_component_id.as_deref(), Some("root"));
            assert_eq!(location.index, 1);
            assert!(!controller.has_clipboard());
        }
    }

    #[test]
    fn browser_intents_cannot_cross_controller_document_scope() {
        let mut controller = controller();
        let before = controller.clone();
        let mut request = intent(
            "insert_block",
            json!({ "block_id": "text", "selected_component_id": "hero" }),
        );
        request.page_id = Some("foreign-page".to_string());
        assert!(matches!(
            dispatch_browser_intent(&mut controller, request),
            Err(BrowserIntentDispatchError::PageScopeConflict { .. })
        ));
        assert_eq!(controller, before);

        let mut inspect = intent("select", json!({ "component_id": "hero" }));
        inspect.page_id = Some("foreign-page".to_string());
        assert!(matches!(
            dispatch_browser_intent(&mut controller, inspect),
            Err(BrowserIntentDispatchError::PageScopeConflict { .. })
        ));
        assert_eq!(controller, before);
    }

    #[test]
    fn browser_intent_failure_restores_selection_and_clipboard_from_the_same_gesture() {
        let mut controller = controller();
        let before = controller.clone();
        let request = intent(
            "insert_block",
            json!({
                "block_id": "unregistered.block",
                "selected_component_id": "hero"
            }),
        );
        assert!(dispatch_browser_intent(&mut controller, request).is_err());
        assert_eq!(controller, before);
    }

    #[test]
    fn mutating_browser_requests_require_page_revision_and_project_hash() {
        let mut controller = controller();
        let before = controller.clone();

        let mut unversioned = intent("insert_block", json!({"block_id": "text"}));
        unversioned.revision = None;
        assert!(matches!(
            dispatch_browser_intent(&mut controller, unversioned),
            Err(BrowserIntentDispatchError::MissingField(name)) if name == "revision"
        ));
        assert_eq!(controller, before);

        let mut missing_page = intent("insert_block", json!({"block_id": "text"}));
        missing_page.page_id = None;
        assert!(matches!(
            dispatch_browser_intent(&mut controller, missing_page),
            Err(BrowserIntentDispatchError::MissingField(name)) if name == "page_id"
        ));
        assert_eq!(controller, before);

        let mut missing_hash = intent("insert_block", json!({"block_id": "text"}));
        missing_hash.project_hash = None;
        assert!(matches!(
            dispatch_browser_intent(&mut controller, missing_hash),
            Err(BrowserIntentDispatchError::MissingField(name)) if name == "project_hash"
        ));
        assert_eq!(controller, before);

        let mut stale_hash = intent("insert_block", json!({"block_id": "text"}));
        stale_hash.project_hash = Some("stale-hash".to_string());
        assert!(matches!(
            dispatch_browser_intent(&mut controller, stale_hash),
            Err(BrowserIntentDispatchError::ProjectHashConflict { .. })
        ));
        assert_eq!(controller, before);

        let mut whitespace = intent("remove_selected", json!({}));
        whitespace.revision = Some("  ".to_string());
        assert!(matches!(
            dispatch_browser_intent(&mut controller, whitespace),
            Err(BrowserIntentDispatchError::MissingField(name)) if name == "revision"
        ));

        // Read-only selection remains usable without a mutation snapshot.
        let mut select = intent("select", json!({"component_id": "hero"}));
        select.page_id = None;
        select.revision = None;
        select.project_hash = None;
        dispatch_browser_intent(&mut controller, select).expect("unversioned selection");
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn index_field_rejects_values_that_do_not_fit_the_platform_index_range() {
        assert!(matches!(
            index_field(&json!({"index": u64::MAX}), "index"),
            Err(BrowserIntentDispatchError::Payload(_))
        ));
    }

    #[test]
    fn server_dispatch_selects_and_inserts_without_wasm() {
        let mut controller = controller();
        let selected = dispatch_browser_intent(
            &mut controller,
            intent("select", json!({ "component_id": "hero" })),
        )
        .expect("select");
        assert_eq!(selected.selected_component_id.as_deref(), Some("hero"));
        let inserted = dispatch_browser_intent(
            &mut controller,
            intent(
                "insert_block",
                json!({ "block_id": "text", "selected_component_id": "hero" }),
            ),
        )
        .expect("insert");
        assert!(inserted.dirty);
    }

    #[test]
    fn begin_selected_move_selects_and_starts_drag_atomically() {
        let mut controller = controller();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "begin_selected_move",
                json!({ "selected_component_id": "hero" }),
            ),
        )
        .expect("begin selected move");

        assert_eq!(result.selected_component_id.as_deref(), Some("hero"));
        assert_eq!(
            controller.ui().state.selection.component_id.as_deref(),
            Some("hero")
        );
        assert!(
            controller.ui().state.drag.is_some(),
            "selection and drag must be active after the same intent"
        );
    }

    #[test]
    fn begin_selected_move_without_payload_keeps_the_existing_adapter_contract() {
        let mut controller = controller();
        controller
            .dispatch(UiIntent::Select(Some("hero".to_string())))
            .expect("select before arming move");

        dispatch_browser_intent(&mut controller, intent("begin_selected_move", json!({})))
            .expect("legacy two-step begin selected move");

        assert!(controller.ui().state.drag.is_some());
        assert_eq!(
            controller.ui().state.selection.component_id.as_deref(),
            Some("hero")
        );
    }

    #[test]
    fn failed_selected_move_restores_the_previous_controller_state() {
        let mut controller = controller();
        let before = controller.clone();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "begin_selected_move",
                json!({ "selected_component_id": "missing-component" }),
            ),
        );

        assert!(result.is_err());
        assert_eq!(controller, before);
    }

    #[test]
    fn server_dispatch_applies_theme_token_intents() {
        let mut controller = controller();
        let updated = dispatch_browser_intent(
            &mut controller,
            intent(
                "set_theme_token",
                json!({ "name": "brand", "value": "#0b5fff" }),
            ),
        )
        .expect("set theme token");
        assert!(updated.dirty);
        let tokens =
            fly::decode_theme_tokens(controller.editor().document()).expect("tokens decode");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].name, "brand");
        assert_eq!(tokens[0].value, "#0b5fff");

        let remove_intent = intent_for(
            &controller,
            "remove_theme_token",
            json!({ "name": "brand" }),
        );
        let removed =
            dispatch_browser_intent(&mut controller, remove_intent).expect("remove theme token");
        assert!(removed.dirty);
        assert!(
            fly::decode_theme_tokens(controller.editor().document())
                .expect("tokens decode")
                .is_empty()
        );
    }

    #[test]
    fn stateless_drop_dispatches_without_prior_drag_state() {
        let mut controller = controller();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "drop",
                json!({
                    "source": { "kind": "block", "block_id": "text" },
                    "target_component_id": "hero",
                    "position": "inside"
                }),
            ),
        )
        .expect("drop");
        assert!(result.dirty);
        assert_eq!(
            controller.editor().document().component_child_count("hero"),
            Some(1)
        );
    }

    #[test]
    fn no_hydration_property_form_uses_normal_patch_history() {
        let mut controller = controller();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "patch_component_property",
                json!({
                    "component_id": "hero",
                    "kind": "attribute",
                    "name": "aria-label",
                    "value": "Hero section",
                    "remove": false
                }),
            ),
        )
        .expect("form patch");
        assert!(result.dirty);
        assert_eq!(
            controller
                .editor()
                .document()
                .component("hero")
                .unwrap()
                .attributes["aria-label"],
            "Hero section"
        );
    }

    #[test]
    fn locale_policy_form_uses_revision_protected_translation_history() {
        let mut controller = controller();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "set_locale_policy",
                json!({
                    "default_locale": "ru",
                    "supported_locales": "ru, en",
                    "required_locales": "ru, en",
                    "fallback_locales": "en",
                    "enforce_required_locales": false
                }),
            ),
        )
        .expect("locale policy");
        assert!(result.dirty);
        assert_eq!(
            controller.editor().document().project().extensions["flyLocales"]["default_locale"],
            "ru"
        );
    }

    #[test]
    fn clearing_missing_locale_policy_is_a_clean_no_op() {
        let mut controller = controller();
        let result =
            dispatch_browser_intent(&mut controller, intent("clear_locale_policy", json!({})))
                .expect("clear missing locale policy");
        assert!(!result.dirty);
        assert_eq!(controller.editor().history().undo_len(), 0);
    }

    #[test]
    fn localized_metadata_form_uses_revision_protected_page_history() {
        let mut controller = controller();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "upsert_localized_page_metadata",
                json!({
                    "page_id": "home",
                    "metadata_json": "{\"title\":{\"en\":\"Home\",\"ru\":\"Главная\"}}",
                    "fallback_locale": "en"
                }),
            ),
        )
        .expect("localized metadata");
        assert!(result.dirty);
        assert!(
            controller.editor().document().project().pages[0].extensions["flyPageMeta"]["title"]
                ["$localized"]
                .is_object()
        );
    }

    #[test]
    fn internal_page_link_form_uses_revision_protected_patch_history() {
        let mut controller = controller();
        let result = dispatch_browser_intent(
            &mut controller,
            intent(
                "set_internal_page_link",
                json!({
                    "component_id": "link",
                    "page_id": "about",
                    "base_path": "/site",
                    "query": "source=hero",
                    "fragment": "team",
                    "fallback_href": "/fallback"
                }),
            ),
        )
        .expect("internal page link");
        assert!(result.dirty);
        let link = &controller
            .editor()
            .document()
            .component("link")
            .unwrap()
            .extensions["flyPageLink"];
        assert_eq!(link["page_id"], "about");
        assert_eq!(link["base_path"], "/site");
        controller.dispatch(UiIntent::Undo).expect("undo link");
        assert!(
            !controller
                .editor()
                .document()
                .component("link")
                .unwrap()
                .extensions
                .contains_key("flyPageLink")
        );
    }

    #[test]
    fn stale_mutation_is_rejected_before_command_dispatch() {
        let mut request = intent(
            "remove_selected",
            json!({ "selected_component_id": "hero" }),
        );
        request.revision = Some("old".to_string());
        let error =
            dispatch_browser_intent(&mut controller(), request).expect_err("revision conflict");
        assert!(matches!(
            error,
            BrowserIntentDispatchError::RevisionConflict { .. }
        ));
    }
}

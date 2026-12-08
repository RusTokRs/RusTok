use super::model::{
    ActionMaterialization, ComponentAction, ComponentForm, FLY_ACTION_DATA_ATTRIBUTE,
    FLY_ACTION_FIELD, FLY_ACTION_KIND_ATTRIBUTE, FLY_FORM_FIELD, FormEncoding, FormMethod,
    FormProviderEndpointResolver, GENERATED_INTERACTION_ATTRIBUTES,
};
use super::validation::{
    FormIndex, action_diagnostic, collect_form_ids, decode_form, validate_action_contract,
};
use crate::{
    ComponentObject, FLY_PAGE_LINK_FIELD, ProjectDocument, RuntimeLocaleSelection,
    ValidationDiagnostic, ValidationSeverity,
    component_visit::visit_project_components_mut,
    interaction_route::{InteractionRouteCatalog, build_interaction_href},
};
use serde_json::Value;

#[derive(Default)]
struct ActionCounters {
    forms: usize,
    native: usize,
    custom: usize,
    fallback: usize,
    unresolved: usize,
}

struct ActionResolution<'a> {
    routes: &'a InteractionRouteCatalog,
    locale: &'a RuntimeLocaleSelection,
    form_ids: &'a FormIndex,
    providers: Option<&'a dyn FormProviderEndpointResolver>,
}

pub fn materialize_component_actions(
    document: &ProjectDocument,
    context: &Value,
) -> ActionMaterialization {
    materialize_component_actions_with_providers(document, context, None)
}

/// Materializes component interactions with the host's provider form endpoints applied.
///
/// Equivalent to [`materialize_component_actions`] except that every provider form the resolver
/// recognizes receives the host intake URL as its native `action`.
pub fn materialize_component_actions_with_providers(
    document: &ProjectDocument,
    context: &Value,
    providers: Option<&dyn FormProviderEndpointResolver>,
) -> ActionMaterialization {
    let routes = InteractionRouteCatalog::from_document(document);
    let policy_context = crate::materialize_project_locale_context(document, context).context;
    materialize_component_actions_with_routes(document, &policy_context, providers, &routes)
}

pub(crate) fn materialize_component_actions_with_routes(
    document: &ProjectDocument,
    context: &Value,
    providers: Option<&dyn FormProviderEndpointResolver>,
    routes: &InteractionRouteCatalog,
) -> ActionMaterialization {
    let locale = RuntimeLocaleSelection::from_context(context);
    let form_ids = collect_form_ids(document);
    let resolution = ActionResolution {
        routes,
        locale: &locale,
        form_ids: &form_ids,
        providers,
    };
    let mut materialized = document.clone();
    let mut diagnostics = Vec::new();
    let mut counters = ActionCounters::default();

    visit_project_components_mut(materialized.project_mut(), |component, visit| {
        materialize_component(
            component,
            visit.path(),
            &resolution,
            &mut diagnostics,
            &mut counters,
        );
    });

    ActionMaterialization {
        document: materialized,
        diagnostics,
        materialized_forms: counters.forms,
        native_actions: counters.native,
        custom_actions: counters.custom,
        fallback_actions: counters.fallback,
        unresolved_actions: counters.unresolved,
    }
}

fn materialize_component(
    component: &mut ComponentObject,
    path: &str,
    resolution: &ActionResolution<'_>,
    diagnostics: &mut Vec<ValidationDiagnostic>,
    counters: &mut ActionCounters,
) {
    let component_id = component.id.clone();
    let has_page_link = component.extensions.contains_key(FLY_PAGE_LINK_FIELD);
    let has_action = component.extensions.contains_key(FLY_ACTION_FIELD);
    let has_form = component.extensions.contains_key(FLY_FORM_FIELD);

    if has_form && (has_page_link || has_action) {
        clear_interaction_materialization(component);
        diagnostics.push(action_diagnostic(
            ValidationSeverity::Warning,
            "runtime_form_invalid",
            path,
            component_id.clone(),
            format!(
                "component cannot combine `{FLY_FORM_FIELD}` with `{FLY_PAGE_LINK_FIELD}` or `{FLY_ACTION_FIELD}`"
            ),
        ));
        if has_action {
            counters.unresolved = counters.unresolved.saturating_add(1);
            diagnostics.push(action_diagnostic(
                ValidationSeverity::Warning,
                "runtime_action_invalid",
                path,
                component_id,
                format!("component cannot define both `{FLY_FORM_FIELD}` and `{FLY_ACTION_FIELD}`"),
            ));
        }
        return;
    }

    if has_page_link && has_action {
        clear_interaction_materialization(component);
        counters.unresolved = counters.unresolved.saturating_add(1);
        diagnostics.push(action_diagnostic(
            ValidationSeverity::Warning,
            "runtime_action_invalid",
            path,
            component_id.clone(),
            format!(
                "component cannot define both `{FLY_PAGE_LINK_FIELD}` and `{FLY_ACTION_FIELD}`"
            ),
        ));
        return;
    }

    if let Some(raw) = component.extensions.get(FLY_FORM_FIELD).cloned() {
        clear_interaction_materialization(component);
        match decode_form(raw) {
            Ok(form) => {
                if apply_form(component, &form, resolution.providers) {
                    counters.forms = counters.forms.saturating_add(1);
                } else {
                    diagnostics.push(action_diagnostic(
                        ValidationSeverity::Error,
                        "runtime_form_provider_unavailable",
                        path,
                        component_id.clone(),
                        "form provider is unavailable in this deployment".to_string(),
                    ));
                }
            }
            Err(error) => diagnostics.push(action_diagnostic(
                ValidationSeverity::Warning,
                "runtime_form_invalid",
                path,
                component_id.clone(),
                error,
            )),
        }
    }

    if let Some(raw) = component.extensions.get(FLY_ACTION_FIELD).cloned() {
        clear_interaction_materialization(component);
        match serde_json::from_value::<ComponentAction>(raw) {
            Ok(action) => {
                if let Err(error) =
                    validate_action_contract(&action, resolution.routes, resolution.form_ids)
                {
                    counters.unresolved = counters.unresolved.saturating_add(1);
                    diagnostics.push(action_diagnostic(
                        ValidationSeverity::Warning,
                        "runtime_action_invalid",
                        path,
                        component_id.clone(),
                        error,
                    ));
                    return;
                }
                match apply_action(component, &action, resolution) {
                    AppliedAction::Native => counters.native = counters.native.saturating_add(1),
                    AppliedAction::Custom => counters.custom = counters.custom.saturating_add(1),
                    AppliedAction::Fallback(message) => {
                        counters.fallback = counters.fallback.saturating_add(1);
                        diagnostics.push(action_diagnostic(
                            ValidationSeverity::Info,
                            "runtime_action_fallback_used",
                            path,
                            component_id.clone(),
                            message,
                        ));
                    }
                    AppliedAction::Unresolved(message) => {
                        counters.unresolved = counters.unresolved.saturating_add(1);
                        diagnostics.push(action_diagnostic(
                            ValidationSeverity::Warning,
                            "runtime_action_unresolved",
                            path,
                            component_id.clone(),
                            message,
                        ));
                    }
                }
            }
            Err(error) => {
                counters.unresolved = counters.unresolved.saturating_add(1);
                diagnostics.push(action_diagnostic(
                    ValidationSeverity::Warning,
                    "runtime_action_invalid",
                    path,
                    component_id,
                    format!("component action cannot be decoded: {error}"),
                ));
            }
        }
    }
}

fn clear_interaction_materialization(component: &mut ComponentObject) {
    component.attributes.retain(|name, _| {
        !GENERATED_INTERACTION_ATTRIBUTES
            .iter()
            .any(|attribute| name.eq_ignore_ascii_case(attribute))
    });
}

fn apply_form(
    component: &mut ComponentObject,
    form: &ComponentForm,
    providers: Option<&dyn FormProviderEndpointResolver>,
) -> bool {
    component.tag_name = Some("form".to_string());
    // HTML attribute names are case-insensitive. Remove every authored spelling before
    // installing the form's provider identity, otherwise `ID` and `id` render as two
    // competing attributes and the browser may keep the discarded authored value.
    component
        .attributes
        .retain(|name, _| !name.eq_ignore_ascii_case("id"));
    component
        .attributes
        .insert("id".to_string(), Value::String(form.id.clone()));

    let authored_action = form
        .action_url
        .as_deref()
        .map(str::trim)
        .filter(|action_url| !action_url.is_empty());
    // A host endpoint is POST url-encoded intake by construction, so a provider form bound to one
    // ignores an authored method/encoding instead of rendering a form that cannot submit. An
    // authored `action_url` keeps both, and `validate_form` already forbids combining the two.
    let provider_endpoint = if authored_action.is_some() {
        None
    } else {
        form.provider
            .as_deref()
            .map(str::trim)
            .zip(form.action.as_deref().map(str::trim))
            .and_then(|(provider, operation)| {
                providers?.form_endpoint(provider, operation, form.id.trim())
            })
    };
    if authored_action.is_none()
        && provider_endpoint.is_none()
        && let (Some(providers), Some(provider), Some(operation)) =
            (providers, form.provider.as_deref(), form.action.as_deref())
        && providers.block_unresolved_form(provider.trim(), operation.trim())
    {
        // With no native intake, never put submitted fields in the current
        // page URL or leave a stale form action in the rendered document.
        component.tag_name = Some("div".to_string());
        return false;
    }
    let method = if provider_endpoint.is_some() {
        FormMethod::Post
    } else {
        form.method
    };
    component.attributes.insert(
        "method".to_string(),
        Value::String(method.as_str().to_string()),
    );
    if method == FormMethod::Post {
        let encoding = if provider_endpoint.is_some() {
            FormEncoding::UrlEncoded
        } else {
            form.encoding
        };
        component.attributes.insert(
            "enctype".to_string(),
            Value::String(encoding.as_str().to_string()),
        );
    }
    if let Some(action_url) = provider_endpoint.as_deref().or(authored_action) {
        component
            .attributes
            .insert("action".to_string(), Value::String(action_url.to_string()));
    }
    if form.novalidate {
        component
            .attributes
            .insert("novalidate".to_string(), Value::String(String::new()));
    }
    if let (Some(provider), Some(action)) = (form.provider.as_deref(), form.action.as_deref()) {
        component.attributes.insert(
            "data-fly-form-provider".to_string(),
            Value::String(provider.trim().to_string()),
        );
        component.attributes.insert(
            "data-fly-form-action".to_string(),
            Value::String(action.trim().to_string()),
        );
        if let Ok(input) = serde_json::to_string(&form.input) {
            component
                .attributes
                .insert("data-fly-form-input".to_string(), Value::String(input));
        }
    }
    true
}

enum AppliedAction {
    Native,
    Custom,
    Fallback(String),
    Unresolved(String),
}

fn mark_action_kind(component: &mut ComponentObject, action: &ComponentAction) {
    component.attributes.insert(
        FLY_ACTION_KIND_ATTRIBUTE.to_string(),
        Value::String(action.kind().to_string()),
    );
}

fn apply_action(
    component: &mut ComponentObject,
    action: &ComponentAction,
    resolution: &ActionResolution<'_>,
) -> AppliedAction {
    match action {
        ComponentAction::NavigatePage {
            page_id,
            base_path,
            query,
            fragment,
            fallback_href,
        } => {
            let page_index = match resolution.routes.page_index(page_id) {
                Ok(index) => index,
                Err(error) => return AppliedAction::Unresolved(error.to_string()),
            };
            let href = match resolution.routes.slug_for(page_index, resolution.locale) {
                Ok(Some(slug)) => build_interaction_href(
                    base_path.as_deref(),
                    &slug,
                    query.as_deref(),
                    fragment.as_deref(),
                ),
                Err(error) => return AppliedAction::Unresolved(error.to_string()),
                Ok(None) => match fallback_href.as_deref() {
                    Some(href) => {
                        mark_action_kind(component, action);
                        component.tag_name = Some("a".to_string());
                        component
                            .attributes
                            .insert("href".to_string(), Value::String(href.trim().to_string()));
                        return AppliedAction::Fallback(format!(
                            "target page `{page_id}` has no localized slug; fallback_href was used"
                        ));
                    }
                    None => {
                        return AppliedAction::Unresolved(format!(
                            "target page `{page_id}` has no route for the active locale"
                        ));
                    }
                },
            };
            mark_action_kind(component, action);
            component.tag_name = Some("a".to_string());
            component
                .attributes
                .insert("href".to_string(), Value::String(href));
            AppliedAction::Native
        }
        ComponentAction::NavigateUrl { href, new_window } => {
            mark_action_kind(component, action);
            component.tag_name = Some("a".to_string());
            component
                .attributes
                .insert("href".to_string(), Value::String(href.trim().to_string()));
            if *new_window {
                component
                    .attributes
                    .insert("target".to_string(), Value::String("_blank".to_string()));
                component.attributes.insert(
                    "rel".to_string(),
                    Value::String("noopener noreferrer".to_string()),
                );
            }
            AppliedAction::Native
        }
        ComponentAction::SubmitForm { form_id } => {
            if !resolution.form_ids.contains_key(form_id) {
                return AppliedAction::Unresolved(format!("form `{form_id}` does not exist"));
            }
            mark_action_kind(component, action);
            component.tag_name = Some("button".to_string());
            component
                .attributes
                .insert("type".to_string(), Value::String("submit".to_string()));
            component
                .attributes
                .insert("form".to_string(), Value::String(form_id.clone()));
            AppliedAction::Native
        }
        ComponentAction::ToggleVisibility { target_id, .. }
        | ComponentAction::ScrollTo { target_id }
        | ComponentAction::Animate { target_id, .. }
        | ComponentAction::ToggleAccordion { target_id, .. } => {
            mark_action_kind(component, action);
            component.tag_name = Some("button".to_string());
            component
                .attributes
                .insert("type".to_string(), Value::String("button".to_string()));
            component.attributes.insert(
                "data-fly-action-target".to_string(),
                Value::String(target_id.clone()),
            );
            if let Ok(payload) = serde_json::to_string(action) {
                component.attributes.insert(
                    FLY_ACTION_DATA_ATTRIBUTE.to_string(),
                    Value::String(payload),
                );
            }
            AppliedAction::Custom
        }
        ComponentAction::SwitchTab { panel_id } => {
            mark_action_kind(component, action);
            component.tag_name = Some("button".to_string());
            component
                .attributes
                .insert("type".to_string(), Value::String("button".to_string()));
            component.attributes.insert(
                "data-fly-action-target".to_string(),
                Value::String(panel_id.clone()),
            );
            if let Ok(payload) = serde_json::to_string(action) {
                component.attributes.insert(
                    FLY_ACTION_DATA_ATTRIBUTE.to_string(),
                    Value::String(payload),
                );
            }
            AppliedAction::Custom
        }
        ComponentAction::SwitchSlide { slider_id, .. } => {
            mark_action_kind(component, action);
            component.tag_name = Some("button".to_string());
            component
                .attributes
                .insert("type".to_string(), Value::String("button".to_string()));
            component.attributes.insert(
                "data-fly-action-target".to_string(),
                Value::String(slider_id.clone()),
            );
            if let Ok(payload) = serde_json::to_string(action) {
                component.attributes.insert(
                    FLY_ACTION_DATA_ATTRIBUTE.to_string(),
                    Value::String(payload),
                );
            }
            AppliedAction::Custom
        }
        ComponentAction::EmitEvent { .. } | ComponentAction::ProviderAction { .. } => {
            mark_action_kind(component, action);
            component.tag_name = Some("button".to_string());
            component
                .attributes
                .insert("type".to_string(), Value::String("button".to_string()));
            if let Ok(payload) = serde_json::to_string(action) {
                component.attributes.insert(
                    FLY_ACTION_DATA_ATTRIBUTE.to_string(),
                    Value::String(payload),
                );
            }
            AppliedAction::Custom
        }
    }
}

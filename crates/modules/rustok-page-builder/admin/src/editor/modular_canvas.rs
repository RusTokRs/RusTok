use crate::editor::{
    AdapterWorkspacePanel, AdminEditorRuntime, AuditPanel, AuthoringToolbar, BindingPanel,
    CapabilityFieldset, CapabilityPolicyPanel, ConsumerPropertiesPanel, ContextContractToolsPanel,
    ContextDependencyPanel, ContextSchemaPanel, ContributionPreviewPanel,
    ContributionPropertiesPanel, DiagnosticsSection, DynamicRuntimePanel, IsolatedAuthoringCanvas,
    PublishScenarioSelectorPanel, RuntimePublishGatePanel, RuntimeScenarioMatrixPanel,
    RuntimeScenarioPanel, RuntimeScenarioRegressionPanel, ServerPreviewPanel, SsrActionsFormsPanel,
    SsrAssetPanel, SsrInspectorPanel, SsrInternalPageLinkPanel, SsrLocaleCoveragePanel,
    SsrLocalePanel, SsrLocalePolicyPanel, SsrLocalizedMetadataPanel, SsrTranslationsPanel,
    TraitPanel, route_viewport,
};
use crate::i18n::t;
use crate::ui::browser_adapter::PageBuilderBrowserAdapter;
use crate::{
    AdminCanvasController, ConsumerPropertyEditorRuntime, PageBuilderAdminFacade,
    PageBuilderAdminProviderStatus, PageBuilderCapabilityExecution, SsrDraftRenderBinding,
};
use fly::TraitSchemaRegistry;
use fly_ui::{
    CapabilityState, ContributionAssemblyResult, EditorCapability, EditorCapabilityEvaluation,
    UiIntent,
};
use leptos::prelude::*;
use rustok_page_builder::RuntimePublishGatePolicy;
use rustok_page_builder_ports::scenario::PageBuilderScenarioBaselineChange;
use rustok_page_builder_ports::scenario::{RuntimeContextScenario, RuntimeScenarioReleaseBaseline};
use rustok_ui_core::{UiCspNonce, UiRouteContext};
use serde_json::Value;
use std::sync::Arc;

fn browser_draft_binding_attributes(
    binding: Option<SsrDraftRenderBinding>,
    strict_receipts_enabled: bool,
) -> (
    Option<&'static str>,
    Option<&'static str>,
    Option<String>,
    Option<String>,
) {
    match binding {
        Some(binding) => match binding.session {
            Some((token, generation)) => (
                Some("rendered"),
                strict_receipts_enabled.then_some("rendered"),
                Some(token),
                Some(generation.to_string()),
            ),
            None => (
                Some("rendered"),
                strict_receipts_enabled.then_some("rendered"),
                None,
                None,
            ),
        },
        None => (None, None, None, None),
    }
}

#[component]
pub fn AdminCanvas(
    controller: AdminCanvasController,
    facade: Option<Arc<dyn PageBuilderAdminFacade>>,
    trait_schemas: Option<Arc<TraitSchemaRegistry>>,
    #[prop(optional_no_strip)] contribution_assembly: Option<Arc<ContributionAssemblyResult>>,
    #[prop(optional_no_strip)] editor_capabilities: Option<CapabilityState>,
    #[prop(optional_no_strip)] editor_capability_evaluation: Option<
        Arc<EditorCapabilityEvaluation>,
    >,
    runtime_context: Option<Value>,
    runtime_scenarios: Option<Arc<Vec<RuntimeContextScenario>>>,
    runtime_publish_gate_policy: Option<Arc<RuntimePublishGatePolicy>>,
    runtime_scenario_baseline: Option<RuntimeScenarioReleaseBaseline>,
    on_runtime_scenario_baseline: Option<Callback<PageBuilderScenarioBaselineChange>>,
    on_request: Option<Callback<PageBuilderCapabilityExecution>>,
    #[prop(optional_no_strip)] browser_intent_endpoint: Option<String>,
    #[prop(optional_no_strip)] browser_csrf_token: Option<String>,
    /// Where the host serves a preview document as its own response, if it serves one.
    #[prop(optional_no_strip)]
    preview_endpoint: Option<String>,
) -> impl IntoView {
    let route_context = use_context::<UiRouteContext>().unwrap_or_default();
    let locale = route_context.locale;
    let facade_missing = t(
        locale.as_deref(),
        "page_builder.facadeMissing",
        "Page Builder admin facade is not mounted for this canvas",
    );
    let save_succeeded = t(
        locale.as_deref(),
        "page_builder.status.saveSucceeded",
        "Project saved",
    );
    let evaluated_capabilities = editor_capability_evaluation
        .as_ref()
        .map(|evaluation| evaluation.effective);
    let provider_status: Option<PageBuilderAdminProviderStatus> =
        facade.as_ref().and_then(|facade| facade.provider_status());
    let consumer_properties = facade
        .as_ref()
        .and_then(|facade| facade.consumer_properties())
        .or_else(use_context::<Arc<ConsumerPropertyEditorRuntime>>);
    let consumer_property_assembly = contribution_assembly.clone();
    let contribution_property_assembly = contribution_assembly.clone();
    let contribution_preview_assembly = contribution_assembly.clone();
    let peer_write_scope_id = uuid::Uuid::new_v4().to_string();
    let runtime = AdminEditorRuntime::new(
        controller,
        facade,
        on_request,
        Some(peer_write_scope_id.clone()),
        facade_missing,
        save_succeeded,
    );
    let runtime = match trait_schemas {
        Some(trait_schemas) => runtime.with_trait_schemas(trait_schemas),
        None => runtime,
    };
    let runtime = match editor_capability_evaluation {
        Some(evaluation) => runtime.with_editor_capability_evaluation(evaluation),
        None => runtime,
    };
    let runtime = match runtime_context {
        Some(runtime_context) => runtime.with_runtime_context(runtime_context),
        None => runtime,
    };
    let runtime = match runtime_scenarios {
        Some(runtime_scenarios) => runtime.with_runtime_scenarios(runtime_scenarios),
        None => runtime,
    };
    let runtime = match runtime_publish_gate_policy {
        Some(policy) => runtime.with_runtime_publish_gate_policy(policy),
        None => runtime,
    };

    let host_capabilities = editor_capabilities.or(evaluated_capabilities);
    if host_capabilities.is_some() || provider_status.is_some() {
        let capabilities = host_capabilities.unwrap_or_else(|| {
            runtime
                .controller
                .with(|controller| controller.ui().state.capabilities)
        });
        let capabilities = provider_status
            .as_ref()
            .map(|status| status.limit_capabilities(capabilities))
            .unwrap_or(capabilities);
        runtime.dispatch(UiIntent::SetEditableCapabilities(capabilities));
    }

    // The previewed viewport is view state carried by the route (see `VIEWPORT_ROUTE_QUERY_KEY`).
    // It is applied before any child renders: the toolbar and the canvas frame both read it.
    // The viewport held before the route is applied stays known to the toolbar, which offers it
    // as the way back from a preset.
    let base_viewport = runtime
        .controller
        .with_untracked(|controller| controller.ui().state.viewport);
    if let Some(viewport) = route_viewport(&route_context.query, base_viewport) {
        runtime.dispatch(UiIntent::SetViewport(viewport));
    }

    let scenario_baseline = RwSignal::new(runtime_scenario_baseline);
    let host_baseline_callback = StoredValue::new(on_runtime_scenario_baseline);
    let baseline_signal = scenario_baseline;
    let on_baseline_change = Callback::new(move |change: PageBuilderScenarioBaselineChange| {
        baseline_signal.set(change.baseline.clone());
        if let Some(callback) = host_baseline_callback.get_value() {
            callback.run(change);
        }
    });

    let browser_page_id = runtime
        .controller
        .with(|controller| controller.page_id().to_string());
    let browser_revision = runtime
        .controller
        .with(|controller| controller.revision_id().to_string());
    let browser_project_hash = runtime
        .controller
        .with(|controller| controller.editor().revision().project_hash.hex());
    let browser_command_sequence = runtime
        .controller
        .with(|controller| controller.editor().revision().command_sequence);
    let root_intent_endpoint = browser_intent_endpoint.clone();
    // The host policy admits an inline script only with the nonce of this response.
    let browser_script_nonce = use_context::<UiCspNonce>().map(|nonce| nonce.as_str().to_string());
    let root_csrf_token = browser_csrf_token.clone();
    let strict_draft_receipts = runtime
        .controller
        .with(|controller| controller.ui().state.capabilities.edit);
    let render_binding = use_context::<SsrDraftRenderBinding>();
    let document_locale_query_key = render_binding
        .as_ref()
        .and_then(|binding| binding.document_locale_query_key);
    let document_locale = runtime
        .controller
        .with(|controller| controller.document_locale().map(str::to_owned));
    let (draft_binding, draft_contract, rendered_draft_token, rendered_draft_generation) =
        browser_draft_binding_attributes(render_binding, strict_draft_receipts);
    let draft_recovery_message = t(
        locale.as_deref(),
        "page_builder.draftRecovery.message",
        "The editor does not match its draft session. Editing is stopped. Restore the draft before continuing; it may expire.",
    );
    let draft_recovery_link = t(
        locale.as_deref(),
        "page_builder.draftRecovery.link",
        "Restore draft or reload this address",
    );
    let adapter_runtime = runtime.clone();
    let adapter_assembly = contribution_assembly.clone();
    let canvas_runtime = runtime.clone();
    let toolbar_runtime = runtime.clone();
    let server_preview_runtime = runtime.clone();
    let server_preview_provider_status = provider_status.clone();
    let capability_runtime = runtime.clone();
    let capability_provider_status = provider_status;
    let contribution_property_runtime = runtime.clone();
    let contribution_preview_runtime = runtime.clone();
    let audit_runtime = runtime.clone();
    let gate_runtime = runtime.clone();
    let scenario_runtime = runtime.clone();
    let scenario_matrix_runtime = runtime.clone();
    let publish_scenario_runtime = runtime.clone();
    let scenario_regression_runtime = runtime.clone();
    let runtime_scenario_baseline = scenario_baseline.get_untracked();
    let dynamic_runtime = runtime.clone();
    let context_runtime = runtime.clone();
    let contract_tools_runtime = runtime.clone();
    let dependency_runtime = runtime.clone();
    let binding_runtime = runtime.clone();
    let trait_runtime = runtime.clone();
    let properties_runtime = runtime.clone();
    let ssr_locale_runtime = runtime.clone();
    let ssr_locale_policy_runtime = runtime.clone();
    let ssr_locale_coverage_runtime = runtime.clone();
    let ssr_translations_runtime = runtime.clone();
    let ssr_localized_metadata_runtime = runtime.clone();
    let ssr_internal_link_runtime = runtime.clone();
    let ssr_actions_forms_runtime = runtime.clone();
    let ssr_assets_runtime = runtime.clone();
    let ssr_inspector_runtime = runtime.clone();
    let announcement_runtime = runtime.clone();
    let error_runtime = runtime;

    view! {
        <div
            class="rustok-page-builder-admin__workspace space-y-3"
            data-fly-browser-root="true"
            data-fly-runtime="ssr"
            data-fly-peer-write-scope-id=peer_write_scope_id
            data-fly-page-id=browser_page_id
            data-fly-document-locale=document_locale
            data-fly-document-locale-query-key=document_locale_query_key
            data-fly-revision=browser_revision
            data-fly-project-hash=browser_project_hash
            data-fly-command-sequence=browser_command_sequence.to_string()
            data-fly-draft-binding=draft_binding
            data-fly-draft-contract=draft_contract
            data-fly-rendered-draft-token=rendered_draft_token
            data-fly-rendered-draft-generation=rendered_draft_generation
            data-fly-draft-recovery-message=draft_recovery_message
            data-fly-draft-recovery-link=draft_recovery_link
            data-fly-intent-endpoint=root_intent_endpoint
            data-fly-csrf-token=root_csrf_token
        >
            <PageBuilderBrowserAdapter
                intent_endpoint=browser_intent_endpoint
                csrf_token=browser_csrf_token
                script_nonce=browser_script_nonce
            />
            <AuthoringToolbar runtime=toolbar_runtime base_viewport=base_viewport />
            <AdapterWorkspacePanel
                runtime=adapter_runtime.clone()
                contribution_assembly=adapter_assembly.clone()
            />
            <ServerPreviewPanel
                runtime=server_preview_runtime
                provider_status=server_preview_provider_status
                preview_endpoint=preview_endpoint.clone()
            />
            <div class="grid min-h-[680px] grid-cols-[minmax(420px,1fr)_minmax(280px,360px)] gap-3">
                <CapabilityFieldset
                    runtime=canvas_runtime.clone()
                    capability=EditorCapability::Edit
                >
                    <IsolatedAuthoringCanvas runtime=canvas_runtime.clone() />
                </CapabilityFieldset>
                <div class="space-y-3 overflow-auto">
                    <CapabilityPolicyPanel
                        runtime=capability_runtime
                        provider_status=capability_provider_status
                    />
                    <CapabilityFieldset
                        runtime=properties_runtime.clone()
                        capability=EditorCapability::Properties
                    >
                        <ConsumerPropertiesPanel
                            runtime=consumer_properties
                            contribution_assembly=consumer_property_assembly
                        />
                        <ContributionPropertiesPanel
                            runtime=contribution_property_runtime
                            contribution_assembly=contribution_property_assembly
                        />
                    </CapabilityFieldset>
                    <ContributionPreviewPanel
                        runtime=contribution_preview_runtime
                        contribution_assembly=contribution_preview_assembly
                    />
                    <SsrLocalePanel runtime=ssr_locale_runtime />
                    <SsrLocalePolicyPanel runtime=ssr_locale_policy_runtime />
                    <SsrLocaleCoveragePanel runtime=ssr_locale_coverage_runtime />
                    <SsrTranslationsPanel runtime=ssr_translations_runtime />
                    <SsrLocalizedMetadataPanel runtime=ssr_localized_metadata_runtime />
                    <SsrInternalPageLinkPanel runtime=ssr_internal_link_runtime />
                    <SsrActionsFormsPanel runtime=ssr_actions_forms_runtime />
                    <SsrAssetPanel runtime=ssr_assets_runtime />
                    <SsrInspectorPanel runtime=ssr_inspector_runtime />
                    <AuditPanel runtime=audit_runtime />
                    <RuntimePublishGatePanel runtime=gate_runtime />
                    <RuntimeScenarioPanel runtime=scenario_runtime />
                    <RuntimeScenarioMatrixPanel runtime=scenario_matrix_runtime />
                    <PublishScenarioSelectorPanel
                        runtime=publish_scenario_runtime
                        baseline=scenario_baseline
                    />
                    <RuntimeScenarioRegressionPanel
                        runtime=scenario_regression_runtime
                        initial_baseline=runtime_scenario_baseline
                        on_baseline_change=Some(on_baseline_change)
                    />
                    <DynamicRuntimePanel runtime=dynamic_runtime />
                    <ContextSchemaPanel runtime=context_runtime />
                    <ContextContractToolsPanel runtime=contract_tools_runtime />
                    <ContextDependencyPanel runtime=dependency_runtime />
                    <BindingPanel runtime=binding_runtime />
                    <TraitPanel runtime=trait_runtime />
                    <DiagnosticsSection runtime=properties_runtime />
                </div>
            </div>
            <div class="space-y-2" aria-live="polite">
                {move || announcement_runtime.last_announcement.get().map(|message| view! {
                    <p class="rounded bg-muted px-3 py-2 text-sm">{message}</p>
                })}
                {move || error_runtime.last_error.get().map(|message| view! {
                    <p class="rounded bg-destructive/10 px-3 py-2 text-sm text-destructive" role="alert">{message}</p>
                })}
            </div>
        </div>
    }
}

#[cfg(test)]
mod browser_draft_binding_tests {
    use super::browser_draft_binding_attributes;
    use crate::SsrDraftRenderBinding;

    #[test]
    fn editable_no_session_binding_keeps_strict_contract_fail_closed() {
        assert_eq!(
            browser_draft_binding_attributes(
                Some(SsrDraftRenderBinding {
                    session: None,
                    document_locale_query_key: None
                }),
                true,
            ),
            (Some("rendered"), Some("rendered"), None, None),
        );
    }

    #[test]
    fn read_only_no_session_binding_does_not_advertise_strict_receipts() {
        assert_eq!(
            browser_draft_binding_attributes(
                Some(SsrDraftRenderBinding {
                    session: None,
                    document_locale_query_key: None
                }),
                false,
            ),
            (Some("rendered"), None, None, None),
        );
        assert_eq!(
            browser_draft_binding_attributes(None, true),
            (None, None, None, None)
        );
    }

    #[test]
    fn read_only_rendered_session_keeps_its_binding_without_strict_receipts() {
        assert_eq!(
            browser_draft_binding_attributes(
                Some(SsrDraftRenderBinding {
                    session: Some(("draft-token".to_string(), 42)),
                    document_locale_query_key: None
                }),
                false,
            ),
            (
                Some("rendered"),
                None,
                Some("draft-token".to_string()),
                Some("42".to_string()),
            ),
        );
    }

    #[test]
    fn rendered_session_emits_its_exact_token_and_generation() {
        assert_eq!(
            browser_draft_binding_attributes(
                Some(SsrDraftRenderBinding {
                    session: Some(("draft-token".to_string(), 42)),
                    document_locale_query_key: None
                }),
                true,
            ),
            (
                Some("rendered"),
                Some("rendered"),
                Some("draft-token".to_string()),
                Some("42".to_string()),
            ),
        );
    }
}

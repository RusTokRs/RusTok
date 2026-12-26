use super::FlyProjectInspection;
use crate::evaluate_runtime_scenario_release;
use crate::runtime_scenario_release::{NoopPageBuilderScenarioBaselineStore, release_gate_error};
use crate::runtime_telemetry::{
    NoopPageBuilderRuntimeTelemetry, PageBuilderRuntimeCallEvidence, PageBuilderRuntimeTelemetry,
};
use async_trait::async_trait;
use fly::{RegistrySet, ValidationLimits};
use rustok_api::PortContext;
use rustok_page_builder_ports::preview_port::PageBuilderPreviewRenderingPort;
use rustok_page_builder_ports::scenario::PageBuilderScenarioBaselineStore;
use rustok_page_builder_ports::scenario::{
    RuntimeScenarioReleaseMode, RuntimeScenarioReleasePolicy,
};
use rustok_page_builder_ports::service::{
    PageBuilderCapabilityService, PageBuilderProjectStore, PageBuilderServiceError,
    PageBuilderServiceResult,
};
use serde_json::Value;

/// Fly-backed current provider that keeps the existing storage/rendering ports while making Fly
/// authoritative for project decode, structural validation, layers traversal, component lookup,
/// and optional runtime-scenario release gating.
pub struct FlyAdapterBackedPageBuilderService<
    S,
    R,
    T = NoopPageBuilderRuntimeTelemetry,
    B = NoopPageBuilderScenarioBaselineStore,
> {
    store: S,
    renderer: R,
    telemetry: T,
    baseline_store: B,
    release_policy: RuntimeScenarioReleasePolicy,
    registries: RegistrySet,
    limits: ValidationLimits,
}

impl<S, R>
    FlyAdapterBackedPageBuilderService<
        S,
        R,
        NoopPageBuilderRuntimeTelemetry,
        NoopPageBuilderScenarioBaselineStore,
    >
{
    pub fn new(store: S, renderer: R) -> Self {
        Self {
            store,
            renderer,
            telemetry: NoopPageBuilderRuntimeTelemetry,
            baseline_store: NoopPageBuilderScenarioBaselineStore,
            release_policy: RuntimeScenarioReleasePolicy::disabled(),
            registries: RegistrySet::with_builtins(),
            limits: ValidationLimits::default(),
        }
    }
}

impl<S, R, T> FlyAdapterBackedPageBuilderService<S, R, T, NoopPageBuilderScenarioBaselineStore> {
    pub fn with_telemetry(store: S, renderer: R, telemetry: T) -> Self {
        Self {
            store,
            renderer,
            telemetry,
            baseline_store: NoopPageBuilderScenarioBaselineStore,
            release_policy: RuntimeScenarioReleasePolicy::disabled(),
            registries: RegistrySet::with_builtins(),
            limits: ValidationLimits::default(),
        }
    }
}

impl<S, R, T, B> FlyAdapterBackedPageBuilderService<S, R, T, B> {
    pub fn with_policy(mut self, registries: RegistrySet, limits: ValidationLimits) -> Self {
        self.registries = registries;
        self.limits = limits;
        self
    }

    pub fn with_scenario_release_gate<B2>(
        self,
        baseline_store: B2,
        release_policy: RuntimeScenarioReleasePolicy,
    ) -> FlyAdapterBackedPageBuilderService<S, R, T, B2> {
        FlyAdapterBackedPageBuilderService {
            store: self.store,
            renderer: self.renderer,
            telemetry: self.telemetry,
            baseline_store,
            release_policy,
            registries: self.registries,
            limits: self.limits,
        }
    }

    fn inspect(&self, project_data: &Value) -> PageBuilderServiceResult<FlyProjectInspection> {
        let inspection =
            FlyProjectInspection::decode_with(project_data, &self.registries, self.limits)?;
        inspection.require_valid()?;
        Ok(inspection)
    }

    fn inspect_loaded(
        &self,
        project_data: Value,
    ) -> PageBuilderServiceResult<FlyProjectInspection> {
        let result = self.inspect(&project_data);
        if result.is_err() {
            fly::drop_value_iteratively(project_data);
        }
        result
    }
}

#[async_trait]
impl<S, R, T, B> PageBuilderCapabilityService for FlyAdapterBackedPageBuilderService<S, R, T, B>
where
    S: PageBuilderProjectStore,
    R: PageBuilderPreviewRenderingPort,
    T: PageBuilderRuntimeTelemetry,
    B: PageBuilderScenarioBaselineStore,
{
    async fn preview(
        &self,
        context: &PortContext,
        input: rustok_page_builder_ports::dto::PreviewPageBuilderInput,
    ) -> PageBuilderServiceResult<rustok_page_builder_ports::dto::PreviewPageBuilderResult> {
        let validation = (|| {
            if input.page_id.trim().is_empty() {
                return Err(PageBuilderServiceError::Validation(
                    "page_id must not be empty".to_string(),
                ));
            }
            self.inspect(&input.project_data)?;
            input
                .runtime
                .validate()
                .map_err(|error| PageBuilderServiceError::Validation(error.to_string()))
        })();
        if let Err(error) = validation {
            // In-process callers can supply arbitrarily deep Values. Rejecting
            // one must not trigger a recursive destructor on either payload.
            fly::drop_value_iteratively(input.project_data);
            fly::drop_value_iteratively(input.runtime.context);
            return Err(error);
        }
        let evidence = PageBuilderRuntimeCallEvidence::render_preview(context, &input.page_id);
        self.telemetry.record_runtime_call(&evidence);
        let html = match self.renderer.render_preview(context, &input).await {
            Ok(html) => {
                self.telemetry.record_runtime_call(&evidence.succeeded());
                html
            }
            Err(error) => {
                self.telemetry.record_runtime_call(&evidence.failed(&error));
                return Err(error);
            }
        };

        Ok(rustok_page_builder_ports::dto::PreviewPageBuilderResult {
            page_id: input.page_id,
            html,
            runtime_scenario_id: input.runtime.scenario_id,
        })
    }

    async fn tree(
        &self,
        context: &PortContext,
        input: rustok_page_builder_ports::dto::BuilderTreeInput,
    ) -> PageBuilderServiceResult<rustok_page_builder_ports::dto::BuilderTreeResult> {
        if input.page_id.trim().is_empty() {
            return Err(PageBuilderServiceError::Validation(
                "page_id must not be empty".to_string(),
            ));
        }
        let evidence = PageBuilderRuntimeCallEvidence::load_project(context, &input.page_id);
        self.telemetry.record_runtime_call(&evidence);
        let project_data = match self.store.load_project(context, &input.page_id).await {
            Ok(project_data) => {
                self.telemetry.record_runtime_call(&evidence.succeeded());
                project_data
            }
            Err(error) => {
                self.telemetry.record_runtime_call(&evidence.failed(&error));
                return Err(error);
            }
        };
        let nodes = match project_data {
            Some(project_data) => self.inspect_loaded(project_data)?.tree_nodes(),
            None => Vec::new(),
        };

        Ok(rustok_page_builder_ports::dto::BuilderTreeResult {
            page_id: input.page_id,
            nodes,
        })
    }

    async fn properties(
        &self,
        context: &PortContext,
        input: rustok_page_builder_ports::dto::BuilderNodePropertiesInput,
    ) -> PageBuilderServiceResult<rustok_page_builder_ports::dto::BuilderNodePropertiesResult> {
        let validation = (|| {
            if input.page_id.trim().is_empty() || input.node_id.trim().is_empty() {
                return Err(PageBuilderServiceError::Validation(
                    "page_id and node_id must not be empty".to_string(),
                ));
            }
            if !input.properties.is_object() {
                return Err(PageBuilderServiceError::Validation(
                    "properties must be a JSON object".to_string(),
                ));
            }
            fly::ensure_depth_within_limit(&input.properties, fly::MAXIMUM_DECODE_DEPTH)
                .map_err(|error| PageBuilderServiceError::Validation(error.to_string()))
        })();
        if let Err(error) = validation {
            fly::drop_value_iteratively(input.properties);
            return Err(error);
        }

        let evidence = PageBuilderRuntimeCallEvidence::load_project(context, &input.page_id);
        self.telemetry.record_runtime_call(&evidence);
        let project_data = match self.store.load_project(context, &input.page_id).await {
            Ok(project_data) => {
                self.telemetry.record_runtime_call(&evidence.succeeded());
                project_data
            }
            Err(error) => {
                self.telemetry.record_runtime_call(&evidence.failed(&error));
                return Err(error);
            }
        }
        .ok_or_else(|| {
            PageBuilderServiceError::Validation(format!("page `{}` was not found", input.page_id))
        })?;
        self.inspect_loaded(project_data)?
            .component_properties(&input.node_id)?;

        Ok(
            rustok_page_builder_ports::dto::BuilderNodePropertiesResult {
                page_id: input.page_id,
                node_id: input.node_id,
                properties: input.properties,
            },
        )
    }

    async fn publish(
        &self,
        context: &PortContext,
        input: rustok_page_builder_ports::dto::PublishPageBuilderInput,
    ) -> PageBuilderServiceResult<rustok_page_builder_ports::dto::PublishPageBuilderResult> {
        let validation = (|| {
            if input.page_id.trim().is_empty() {
                return Err(PageBuilderServiceError::Validation(
                    "page_id must not be empty".to_string(),
                ));
            }
            if input.revision_id.trim().is_empty() {
                return Err(PageBuilderServiceError::Validation(
                    "revision_id must not be empty".to_string(),
                ));
            }
            self.inspect(&input.project_data)
        })();
        let inspection = match validation {
            Ok(inspection) => inspection,
            Err(error) => {
                fly::drop_value_iteratively(input.project_data);
                return Err(error);
            }
        };
        if self.release_policy.mode != RuntimeScenarioReleaseMode::Disabled {
            let baseline = self
                .baseline_store
                .load_scenario_baseline(context, &input.page_id)
                .await?;
            let evaluation = evaluate_runtime_scenario_release(
                inspection.document(),
                baseline.as_ref(),
                self.release_policy,
            );
            if !evaluation.allowed {
                return Err(release_gate_error(&evaluation));
            }
        }

        let evidence = PageBuilderRuntimeCallEvidence::save_project(
            context,
            &input.page_id,
            &input.revision_id,
        );
        self.telemetry.record_runtime_call(&evidence);
        let saved = match self
            .store
            .save_project(
                context,
                &input.page_id,
                &input.revision_id,
                input.project_data,
            )
            .await
        {
            Ok(saved) => saved,
            Err(error) => {
                self.telemetry.record_runtime_call(&evidence.failed(&error));
                return Err(error);
            }
        };

        if saved.page_id != input.page_id {
            let error = PageBuilderServiceError::Runtime(format!(
                "project store persisted page `{}`, expected `{}`",
                saved.page_id, input.page_id
            ));
            self.telemetry.record_runtime_call(&evidence.failed(&error));
            return Err(error);
        }
        if saved.revision_id.trim().is_empty() {
            let error = PageBuilderServiceError::Runtime(
                "project store returned an empty persisted revision".to_string(),
            );
            self.telemetry.record_runtime_call(&evidence.failed(&error));
            return Err(error);
        }
        self.telemetry.record_runtime_call(&evidence.succeeded());

        Ok(rustok_page_builder_ports::dto::PublishPageBuilderResult {
            page_id: saved.page_id,
            revision_id: saved.revision_id,
            published: saved.published,
        })
    }
}

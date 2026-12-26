//! Trusted, in-process document rendering contract. It neither authorizes preview
//! nor publishes a document. The guarded preview capability uses preview_port instead.
use crate::locale::PageBuilderLocaleContext;
use fly::{FlyResult, PageSelection, RenderPolicy, RenderedPage, RuntimeRenderResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRenderRequest {
    pub project_data: Value,
    pub selection: PageSelection,
    #[serde(default)]
    pub policy: RenderPolicy,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRenderResponse {
    pub page: RenderedPage,
}

impl PageBuilderRenderResponse {
    pub fn document_html(&self) -> String {
        self.page.document_html()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeRenderRequest {
    pub project_data: Value,
    pub selection: PageSelection,
    #[serde(default)]
    pub policy: RenderPolicy,
    #[serde(default)]
    pub context: Value,
}

impl PageBuilderRuntimeRenderRequest {
    pub fn with_locale(mut self, locale: &PageBuilderLocaleContext) -> Self {
        self.context = locale.apply_to_context(&self.context);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderRuntimeRenderResponse {
    pub result: RuntimeRenderResult,
}

impl PageBuilderRuntimeRenderResponse {
    pub fn page(&self) -> &RenderedPage {
        &self.result.page
    }

    pub fn document_html(&self) -> String {
        self.result.document_html()
    }
}

/// Native computation over caller-supplied document data, not a remote provider slot.
/// Callers retain authorization and trust the selected build's deterministic renderer
/// and host interaction capabilities. Implementations must honor selection, policy and
/// runtime context; unsupported/invalid inputs propagate Fly errors, not empty HTML.
pub trait PageBuilderDocumentRenderingPort: Send + Sync {
    fn render(&self, request: PageBuilderRenderRequest) -> FlyResult<PageBuilderRenderResponse>;

    fn render_runtime(
        &self,
        request: PageBuilderRuntimeRenderRequest,
    ) -> FlyResult<PageBuilderRuntimeRenderResponse>;

    fn render_document_html(
        &self,
        project_data: Value,
        selection: PageSelection,
        policy: RenderPolicy,
    ) -> FlyResult<String> {
        self.render(PageBuilderRenderRequest {
            project_data,
            selection,
            policy,
        })
        .map(|response| response.document_html())
    }

    fn render_runtime_document_html(
        &self,
        project_data: Value,
        selection: PageSelection,
        policy: RenderPolicy,
        context: Value,
    ) -> FlyResult<String> {
        self.render_runtime(PageBuilderRuntimeRenderRequest {
            project_data,
            selection,
            policy,
            context,
        })
        .map(|response| response.document_html())
    }

    fn render_localized_runtime_document_html(
        &self,
        project_data: Value,
        selection: PageSelection,
        policy: RenderPolicy,
        context: Value,
        locale: &PageBuilderLocaleContext,
    ) -> FlyResult<String> {
        self.render_runtime(
            PageBuilderRuntimeRenderRequest {
                project_data,
                selection,
                policy,
                context,
            }
            .with_locale(locale),
        )
        .map(|response| response.document_html())
    }
}

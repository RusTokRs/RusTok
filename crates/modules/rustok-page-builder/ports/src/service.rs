//! Contextual operation and consumer-owned storage contracts.
use crate::dto::{
    BuilderNodePropertiesInput, BuilderNodePropertiesResult, BuilderTreeInput, BuilderTreeResult,
    PAGE_BUILDER_FEATURE_DISABLED_ERROR_CODE, PageBuilderErrorKind, PreviewPageBuilderInput,
    PreviewPageBuilderResult, PublishPageBuilderInput, PublishPageBuilderResult,
};
use async_trait::async_trait;
use rustok_api::{PortContext, PortErrorKind};

#[async_trait]
pub trait PageBuilderCapabilityService: Send + Sync {
    async fn preview(
        &self,
        context: &PortContext,
        input: PreviewPageBuilderInput,
    ) -> PageBuilderServiceResult<PreviewPageBuilderResult>;

    async fn tree(
        &self,
        context: &PortContext,
        input: BuilderTreeInput,
    ) -> PageBuilderServiceResult<BuilderTreeResult>;

    async fn properties(
        &self,
        context: &PortContext,
        input: BuilderNodePropertiesInput,
    ) -> PageBuilderServiceResult<BuilderNodePropertiesResult>;

    async fn publish(
        &self,
        context: &PortContext,
        input: PublishPageBuilderInput,
    ) -> PageBuilderServiceResult<PublishPageBuilderResult>;
}

pub type PageBuilderServiceResult<T> = Result<T, PageBuilderServiceError>;

#[derive(Debug, thiserror::Error)]
pub enum PageBuilderServiceError {
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("sanitize failed: {0}")]
    Sanitize(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("capability disabled: {0}")]
    CapabilityDisabled(String),
    #[error("runtime error: {0}")]
    Runtime(String),
}

impl PageBuilderServiceError {
    pub fn kind(&self) -> PageBuilderErrorKind {
        match self {
            Self::Validation(_) => PageBuilderErrorKind::Validation,
            Self::Sanitize(_) => PageBuilderErrorKind::Sanitize,
            Self::Forbidden(_) | Self::Runtime(_) => PageBuilderErrorKind::Runtime,
            Self::CapabilityDisabled(_) => PageBuilderErrorKind::FeatureDisabled,
        }
    }

    pub fn stable_code(&self) -> Option<&'static str> {
        match self {
            Self::CapabilityDisabled(_) => Some(PAGE_BUILDER_FEATURE_DISABLED_ERROR_CODE),
            _ => None,
        }
    }

    pub fn from_port_error(error: rustok_api::PortError) -> Self {
        match error.kind {
            PortErrorKind::Validation => Self::Validation(error.message),
            PortErrorKind::Forbidden => Self::Forbidden(error.message),
            PortErrorKind::Timeout => Self::Runtime(error.message),
            _ => Self::Runtime(error.message),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageBuilderProjectSaveResult {
    pub page_id: String,
    pub revision_id: String,
    pub published: bool,
}

/// Persistence port used by the current Fly-backed Page Builder service.
/// Implementations own storage and must preserve tenant isolation from [`PortContext`].
#[async_trait]
pub trait PageBuilderProjectStore: Send + Sync {
    async fn load_project(
        &self,
        context: &PortContext,
        page_id: &str,
    ) -> PageBuilderServiceResult<Option<serde_json::Value>>;

    async fn save_project(
        &self,
        context: &PortContext,
        page_id: &str,
        revision_id: &str,
        project_data: serde_json::Value,
    ) -> PageBuilderServiceResult<PageBuilderProjectSaveResult>;
}

impl From<crate::rollout::BuilderRolloutError> for PageBuilderServiceError {
    fn from(value: crate::rollout::BuilderRolloutError) -> Self {
        match value {
            crate::rollout::BuilderRolloutError::CapabilityDisabled(capability) => {
                Self::CapabilityDisabled(capability.to_string())
            }
            crate::rollout::BuilderRolloutError::InvalidFlagCombination(message) => {
                Self::Validation(message)
            }
        }
    }
}

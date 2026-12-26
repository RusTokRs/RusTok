//! Fixed bounded static-publication policy and observation evidence.
//! The native compiler performs the actual bounded traversal and byte count.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PAGE_BUILDER_STATIC_PUBLISH_RESOURCE_LIMITS_FORMAT: &str =
    "page_builder_static_publish_resource_limits_v1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishResourceLimits {
    pub format: String,
    pub max_project_bytes: usize,
    pub max_pages: usize,
    pub max_components: usize,
    pub max_component_depth: usize,
    pub max_assets: usize,
    pub max_style_rules: usize,
}

impl Default for PageBuilderStaticPublishResourceLimits {
    fn default() -> Self {
        Self {
            format: PAGE_BUILDER_STATIC_PUBLISH_RESOURCE_LIMITS_FORMAT.to_string(),
            max_project_bytes: 16 * 1024 * 1024,
            max_pages: 128,
            max_components: 50_000,
            max_component_depth: 128,
            max_assets: 4_096,
            max_style_rules: 20_000,
        }
    }
}

impl PageBuilderStaticPublishResourceLimits {
    pub fn verify_integrity(&self) -> Result<(), PageBuilderStaticPublishResourceLimitError> {
        if self.format != PAGE_BUILDER_STATIC_PUBLISH_RESOURCE_LIMITS_FORMAT {
            return Err(PageBuilderStaticPublishResourceLimitError::Integrity(
                "unsupported static publish resource-limit format".to_string(),
            ));
        }
        if self.max_project_bytes == 0
            || self.max_pages == 0
            || self.max_components == 0
            || self.max_component_depth == 0
            || self.max_assets == 0
            || self.max_style_rules == 0
        {
            return Err(PageBuilderStaticPublishResourceLimitError::Integrity(
                "static publish resource limits must be positive".to_string(),
            ));
        }
        Ok(())
    }

    pub fn limits_hash(&self) -> Result<String, PageBuilderStaticPublishResourceLimitError> {
        self.verify_integrity()?;
        stable_hash(self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishResourceObservation {
    pub project_bytes: usize,
    pub page_count: usize,
    pub component_count: usize,
    pub max_component_depth: usize,
    pub asset_count: usize,
    pub style_rule_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishResourceEvidence {
    pub format: String,
    pub limits_hash: String,
    pub observed: PageBuilderStaticPublishResourceObservation,
}

impl PageBuilderStaticPublishResourceEvidence {
    pub fn verify_integrity(&self) -> Result<(), PageBuilderStaticPublishResourceLimitError> {
        let limits = PageBuilderStaticPublishResourceLimits::default();
        limits.verify_integrity()?;
        if self.format != limits.format {
            return Err(PageBuilderStaticPublishResourceLimitError::Integrity(
                "static publish resource evidence format mismatch".to_string(),
            ));
        }
        if !is_sha256(&self.limits_hash) || self.limits_hash != limits.limits_hash()? {
            return Err(PageBuilderStaticPublishResourceLimitError::Integrity(
                "static publish resource evidence hash mismatch".to_string(),
            ));
        }
        if self.observed.project_bytes > limits.max_project_bytes
            || self.observed.page_count > limits.max_pages
            || self.observed.component_count > limits.max_components
            || self.observed.max_component_depth > limits.max_component_depth
            || self.observed.asset_count > limits.max_assets
            || self.observed.style_rule_count > limits.max_style_rules
        {
            return Err(PageBuilderStaticPublishResourceLimitError::Integrity(
                "static publish resource evidence exceeds the bound policy".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageBuilderStaticPublishResourceDiagnostic {
    pub code: String,
    pub path: String,
    pub message: String,
}

#[derive(Debug, thiserror::Error)]
pub enum PageBuilderStaticPublishResourceLimitError {
    #[error("static publish resource-limit encoding failed: {0}")]
    Encode(String),
    #[error("static publish resource-limit integrity failed: {0}")]
    Integrity(String),
    #[error("static publish resource limits rejected project")]
    Rejected {
        diagnostics: Vec<PageBuilderStaticPublishResourceDiagnostic>,
    },
}

impl PageBuilderStaticPublishResourceLimitError {
    pub fn diagnostics(&self) -> &[PageBuilderStaticPublishResourceDiagnostic] {
        match self {
            Self::Rejected { diagnostics } => diagnostics,
            Self::Encode(_) | Self::Integrity(_) => &[],
        }
    }
}

fn stable_hash(
    value: &impl Serialize,
) -> Result<String, PageBuilderStaticPublishResourceLimitError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| PageBuilderStaticPublishResourceLimitError::Encode(error.to_string()))?;
    Ok(Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

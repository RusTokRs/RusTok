//! Portable sanitized-source evidence, distinct from native full-source admission.
use crate::landing_artifact::LandingProjectError;
use crate::static_publish_policy::{
    PageBuilderStaticPublishPolicyError, PageBuilderStaticPublishPolicyEvidence,
};
use crate::static_publish_resource_limits::PageBuilderStaticPublishResourceLimitError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const PAGE_BUILDER_STATIC_SANITIZATION_FORMAT: &str =
    "page_builder_static_publish_sanitization_v2";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBuilderSanitizedStaticLandingProject {
    pub format: String,
    pub policy_format: String,
    pub policy_hash: String,
    pub sanitized_project: Value,
    pub sanitized_hash: String,
}

impl PageBuilderSanitizedStaticLandingProject {
    /// Bind a prepared JSON snapshot to the canonical policy evidence. This only creates
    /// and verifies the envelope; it does not prove that native source validation ran.
    pub fn from_policy_evidence(
        sanitized_project: Value,
        policy_evidence: PageBuilderStaticPublishPolicyEvidence,
    ) -> Result<Self, PageBuilderStaticLandingSanitizationError> {
        // Match the canonical Fly decode bound before recursively canonicalizing caller data.
        // The owned rejected Value must be dismantled without recursive drop.
        if let Err(error) = validate_envelope_shape(&sanitized_project) {
            fly::drop_value_iteratively(sanitized_project);
            return Err(error);
        }
        policy_evidence.verify_integrity()?;
        let sanitized_project = canonicalize_json(&sanitized_project);
        let PageBuilderStaticPublishPolicyEvidence {
            format: policy_format,
            policy_hash,
        } = policy_evidence;
        let sanitized_hash = sanitization_hash(&sanitized_project, &policy_format, &policy_hash)?;
        let result = Self {
            format: PAGE_BUILDER_STATIC_SANITIZATION_FORMAT.to_string(),
            policy_format,
            policy_hash,
            sanitized_project,
            sanitized_hash,
        };
        result.verify_envelope_integrity()?;
        Ok(result)
    }

    pub fn project_data(&self) -> &Value {
        &self.sanitized_project
    }

    pub fn sanitized_hash(&self) -> &str {
        &self.sanitized_hash
    }

    pub fn policy_evidence(&self) -> PageBuilderStaticPublishPolicyEvidence {
        PageBuilderStaticPublishPolicyEvidence {
            format: self.policy_format.clone(),
            policy_hash: self.policy_hash.clone(),
        }
    }

    /// Verify only the retained format, current policy identity and canonical payload hash.
    /// Publication and exact-source rebuild must additionally run native source revalidation.
    pub fn verify_envelope_integrity(
        &self,
    ) -> Result<(), PageBuilderStaticLandingSanitizationError> {
        if self.format != PAGE_BUILDER_STATIC_SANITIZATION_FORMAT {
            return Err(PageBuilderStaticLandingSanitizationError::Integrity(
                "unsupported static publish sanitization format".to_string(),
            ));
        }
        validate_envelope_shape(&self.sanitized_project)?;
        let policy_evidence = self.policy_evidence();
        policy_evidence.verify_integrity()?;
        if !is_sha256(&self.sanitized_hash) {
            return Err(PageBuilderStaticLandingSanitizationError::Integrity(
                "sanitized static landing hash must be SHA-256".to_string(),
            ));
        }
        let expected = sanitization_hash(
            &self.sanitized_project,
            &self.policy_format,
            &self.policy_hash,
        )?;
        if expected != self.sanitized_hash {
            return Err(PageBuilderStaticLandingSanitizationError::Integrity(
                "sanitized static landing hash mismatch".to_string(),
            ));
        }

        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PageBuilderStaticLandingSanitizationError {
    #[error(transparent)]
    Landing(#[from] LandingProjectError),
    #[error(transparent)]
    Policy(#[from] PageBuilderStaticPublishPolicyError),
    #[error(transparent)]
    Resource(#[from] PageBuilderStaticPublishResourceLimitError),
    #[error("static publish sanitization encoding failed: {0}")]
    Encode(String),
    #[error("static publish sanitization integrity failed: {0}")]
    Integrity(String),
}

fn validate_envelope_shape(value: &Value) -> Result<(), PageBuilderStaticLandingSanitizationError> {
    fly::ensure_depth_within_limit(value, fly::MAXIMUM_DECODE_DEPTH)
        .map_err(|error| PageBuilderStaticLandingSanitizationError::Integrity(error.to_string()))?;
    if !value.is_object() {
        return Err(PageBuilderStaticLandingSanitizationError::Integrity(
            "sanitized static landing project must be a JSON object".to_string(),
        ));
    }
    Ok(())
}

fn sanitization_hash(
    sanitized_project: &Value,
    policy_format: &str,
    policy_hash: &str,
) -> Result<String, PageBuilderStaticLandingSanitizationError> {
    let canonical_project = canonicalize_json(sanitized_project);
    stable_hash(&(
        PAGE_BUILDER_STATIC_SANITIZATION_FORMAT,
        policy_format,
        policy_hash,
        canonical_project,
    ))
}

fn canonicalize_json(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut keys = object.keys().collect::<Vec<_>>();
            keys.sort_unstable();
            let mut canonical = serde_json::Map::new();
            for key in keys {
                canonical.insert(key.clone(), canonicalize_json(&object[key]));
            }
            Value::Object(canonical)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_json).collect()),
        _ => value.clone(),
    }
}

fn stable_hash(
    value: &impl Serialize,
) -> Result<String, PageBuilderStaticLandingSanitizationError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| PageBuilderStaticLandingSanitizationError::Encode(error.to_string()))?;
    Ok(Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

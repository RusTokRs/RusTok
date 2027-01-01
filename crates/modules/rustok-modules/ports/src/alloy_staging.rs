//! Public staging contract: immutable reviewed source, dual revisions, and owner receipt.
use crate::{ModuleCommandContext, ModuleGovernanceError};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

pub const ALLOY_PUBLICATION_SMOKE_TEST_PATH: &str = "tests/publication_smoke.rhai";
const ALLOY_PUBLICATION_SMOKE_SCENARIO_DOMAIN: &[u8] = b"rustok.alloy.publication-smoke.scenario\0";

pub const MAX_PUBLICATION_EVIDENCE_REFERENCE_BYTES: usize = 512;
pub const MAX_PUBLICATION_EVIDENCE_POLICY_REVISION_BYTES: usize = 128;

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn governance_principal_user_id(principal: &serde_json::Value) -> Option<&str> {
    (principal.get("kind").and_then(serde_json::Value::as_str) == Some("user"))
        .then(|| {
            principal
                .get("user_id")
                .or_else(|| principal.get("id"))
                .and_then(serde_json::Value::as_str)
        })
        .flatten()
}

/// Owner-authenticated immutable staging of a reviewed Alloy source revision.
/// Alloy supplies source and review facts; the registry owner persists the
/// publication gate and remains the sole marketplace state writer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModuleAlloyAuthoredStageCommand {
    pub request_id: String,
    pub expected_revision: i64,
    pub context: ModuleCommandContext,
    /// Authenticated host fact for `modules:manage`. The owner combines it
    /// with the current request and owner binding while holding their locks.
    pub actor_can_manage_modules: bool,
    pub alloy_tenant_id: Uuid,
    pub alloy_script_id: Uuid,
    pub artifact_digest: String,
    pub source_digest: String,
    pub source_revision: u32,
    /// Descriptor finalized from the exact reviewed canonical Rhai workspace.
    /// The owner stores this immutable declaration with the stage receipt and
    /// later requires platform admission to carry the same descriptor.
    pub descriptor: crate::ModuleArtifactDescriptor,
    /// Immutable marketplace release from which this Alloy draft was imported.
    /// The optional lineage is owned and verified by the module publication
    /// transaction; Alloy never writes a marketplace release directly.
    pub parent_release: Option<crate::ArtifactReleaseRef>,
    pub review_reference: String,
    pub review_digest: String,
    pub review_policy_revision: String,
    pub reviewed_by_principal: serde_json::Value,
    pub sandbox_execution_id: Uuid,
    pub sandbox_test_path: String,
    /// Digest of the canonical capability-free smoke scenario. A future
    /// Rust/WASM evolution candidate must compare against this exact immutable
    /// scenario rather than an ad-hoc local test input.
    pub sandbox_scenario_digest: String,
    pub sandbox_executor: String,
    pub sandbox_runtime_abi: String,
    pub sandbox_policy_digest: String,
    pub sandbox_capability_grants: u32,
    pub actor_principal: serde_json::Value,
}

/// Returns the domain-separated digest of the fixed Alloy publication smoke
/// scenario. The scenario deliberately has one exact test path, a null input,
/// a successful boolean result, and no capability grants, so it can become the
/// first immutable parity case for a later Rust/WASM rewrite.
pub fn alloy_publication_smoke_scenario_digest() -> String {
    #[derive(Serialize)]
    struct PublicationSmokeScenario<'a> {
        scenario_id: &'a str,
        test_path: &'a str,
        input: (),
        expected_return: bool,
        capability_grants: u32,
    }

    let scenario = PublicationSmokeScenario {
        scenario_id: "alloy.publication-smoke",
        test_path: ALLOY_PUBLICATION_SMOKE_TEST_PATH,
        input: (),
        expected_return: true,
        capability_grants: 0,
    };
    // INVARIANT: PublicationSmokeScenario contains only statically serializable fields
    let bytes = serde_json::to_vec(&scenario).expect("publication smoke scenario must serialize");
    let mut hasher = Sha256::new();
    hasher.update(ALLOY_PUBLICATION_SMOKE_SCENARIO_DOMAIN);
    hasher.update(bytes);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleAlloyAuthoredStageResult {
    pub request_id: String,
    pub alloy_tenant_id: Uuid,
    pub alloy_script_id: Uuid,
    pub source_revision: u32,
    pub source_digest: String,
    pub review_digest: String,
    pub idempotency_key: Uuid,
    pub staging_id: String,
    pub created: bool,
    /// Current attachment generation proven by the owner.
    pub attachment_revision: i64,
    /// Immutable successor of this stage command, including on exact replay.
    pub stage_revision: i64,
    /// Current publish-request aggregate revision after this command.
    pub request_revision: i64,
}

impl ModuleAlloyAuthoredStageCommand {
    pub fn validate(&self) -> Result<(), ModuleGovernanceError> {
        let actor_id = self.context.actor_id.to_string();
        if self.request_id.trim().is_empty()
            || !(1..i64::MAX).contains(&self.expected_revision)
            || self.context.validate().is_err()
            || self.context.tenant_id != Some(self.alloy_tenant_id)
            || self.alloy_tenant_id.is_nil()
            || self.alloy_script_id.is_nil()
            || !self
                .artifact_digest
                .strip_prefix("sha256:")
                .is_some_and(is_sha256_hex)
            || !self
                .source_digest
                .strip_prefix("sha256:")
                .is_some_and(is_sha256_hex)
            || self.artifact_digest != self.source_digest
            || self.descriptor.validate().is_err()
            || self.descriptor.payload_kind != crate::ArtifactPayloadKind::Rhai
            || self.descriptor.module_kind != crate::ArtifactModuleKind::Optional
            || self.descriptor.artifact_digest != self.artifact_digest
            || self.descriptor.runtime_abi != rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI
            || !self
                .review_digest
                .strip_prefix("sha256:")
                .is_some_and(is_sha256_hex)
            || !self
                .sandbox_policy_digest
                .strip_prefix("sha256:")
                .is_some_and(is_sha256_hex)
            || !self
                .sandbox_scenario_digest
                .strip_prefix("sha256:")
                .is_some_and(is_sha256_hex)
            || self.source_revision == 0
            || self.sandbox_execution_id.is_nil()
            || !self.reviewed_by_principal.is_object()
            || !self.actor_principal.is_object()
            || !matches!(
                governance_principal_user_id(&self.actor_principal),
                Some(principal_actor_id) if principal_actor_id == actor_id.as_str()
            )
            || self
                .parent_release
                .as_ref()
                .is_some_and(|parent| parent.validate().is_err())
        {
            return Err(ModuleGovernanceError::InvalidAlloyAuthoredStageCommand);
        }
        if self.review_reference.trim().is_empty()
            || self.review_reference.len() > MAX_PUBLICATION_EVIDENCE_REFERENCE_BYTES
            || self.review_reference.contains(char::is_whitespace)
            || self.review_policy_revision.trim().is_empty()
            || self.review_policy_revision.len() > MAX_PUBLICATION_EVIDENCE_POLICY_REVISION_BYTES
            || self.review_policy_revision.contains(char::is_whitespace)
            || self.sandbox_test_path != ALLOY_PUBLICATION_SMOKE_TEST_PATH
            || self.sandbox_scenario_digest != alloy_publication_smoke_scenario_digest()
            || self.sandbox_executor != "rhai"
            || self.sandbox_runtime_abi != rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI
            || self.sandbox_capability_grants != 0
        {
            return Err(ModuleGovernanceError::InvalidAlloyAuthoredStageCommand);
        }
        Ok(())
    }
}

impl ModuleAlloyAuthoredStageResult {
    /// Prove a returned stage belongs to the exact selected invocation. Replay
    /// may observe later request revisions but cannot change the stage revision.
    pub fn matches_command(&self, command: &ModuleAlloyAuthoredStageCommand) -> bool {
        !self.staging_id.trim().is_empty()
            && self.request_id == command.request_id
            && self.alloy_tenant_id == command.alloy_tenant_id
            && self.alloy_script_id == command.alloy_script_id
            && self.source_revision == command.source_revision
            && self.source_digest == command.source_digest
            && self.review_digest == command.review_digest
            && self.idempotency_key == command.context.idempotency_key
            && command.expected_revision.checked_add(1) == Some(self.stage_revision)
            && self.attachment_revision > 0
            && self.attachment_revision <= command.expected_revision
            && self.request_revision >= self.stage_revision
            && (!self.created || self.request_revision == self.stage_revision)
    }
}

/// Selected owner authority; consumers cannot construct the native writer.
#[async_trait]
pub trait AlloyReleaseGovernance: Send + Sync {
    async fn stage_alloy_authored(
        &self,
        command: ModuleAlloyAuthoredStageCommand,
    ) -> Result<ModuleAlloyAuthoredStageResult, ModuleGovernanceError>;
}

#[derive(Clone)]
pub struct AlloyReleaseGovernanceHandle(pub Arc<dyn AlloyReleaseGovernance>);

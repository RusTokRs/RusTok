//! Immutable build-input binding for native composition candidates.
//!
//! This is intentionally not an artifact attestation or serving-state authority.

use anyhow::{Context, bail};
use rustok_api::manifest_hash::hash_manifest_snapshot;
use serde::{Deserialize, Serialize};

use crate::{
    BuildExecutionPlan,
    build::{DeploymentProfile, Model as Build},
};

const CANDIDATE_PREFIX: &str = "platform_candidate:";
const FIELD: &str = "candidate_binding";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildCandidateBinding {
    pub base_revision: i64,
    pub base_manifest_hash: String,
    pub target_manifest_hash: String,
}

impl BuildCandidateBinding {
    pub fn manifest_ref(&self) -> String {
        format!("{CANDIDATE_PREFIX}{}", self.base_revision)
    }

    pub(crate) fn validate_for(
        &self,
        reference: &str,
        revision: i64,
        target: &serde_json::Value,
    ) -> anyhow::Result<()> {
        let canonical_digest = |digest: &str| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        if self.base_revision <= 0
            || revision != self.base_revision
            || reference != self.manifest_ref()
            || !canonical_digest(&self.base_manifest_hash)
            || self.target_manifest_hash != hash_manifest_snapshot(target)
        {
            bail!("composition candidate binding does not match the queued build");
        }
        Ok(())
    }

    pub(crate) fn request_hash(
        &self,
        profile: &DeploymentProfile,
        plan: &BuildExecutionPlan,
    ) -> String {
        hash_manifest_snapshot(&serde_json::json!({
            "contract": "platform_composition_candidate_v1",
            "binding": self,
            "profile": profile,
            "execution_plan": plan,
        }))
    }

    pub(crate) fn add_to(&self, metadata: &mut serde_json::Value) {
        metadata[FIELD] = serde_json::json!(self);
    }
}

pub(crate) fn is_candidate_ref(reference: &str) -> bool {
    reference.starts_with(CANDIDATE_PREFIX)
}

pub(crate) fn validated_candidate(
    build: &Build,
    plan: &BuildExecutionPlan,
) -> anyhow::Result<Option<BuildCandidateBinding>> {
    let evidence = build
        .modules_delta
        .as_ref()
        .and_then(|value| value.get(FIELD));
    if !is_candidate_ref(&build.manifest_ref) {
        if evidence.is_some() {
            bail!("non-candidate build carries unexpected candidate metadata");
        }
        return Ok(None);
    }
    let binding: BuildCandidateBinding = serde_json::from_value(
        evidence
            .cloned()
            .context("queued composition candidate has no binding; request a fresh candidate")?,
    )
    .context("queued composition candidate binding is malformed")?;
    binding.validate_for(
        &build.manifest_ref,
        build.manifest_revision,
        &build.manifest_snapshot,
    )?;
    if build.manifest_hash != binding.request_hash(&build.profile, plan) {
        bail!("queued composition candidate execution plan does not match its identity");
    }
    Ok(Some(binding))
}

/// Export only a completed local compilation. This deliberately does not
/// compare the current serving base or prove any deployed artifact digest.
pub(crate) fn completed_candidate_handoff(
    build: &Build,
) -> anyhow::Result<crate::BuildCandidateHandoff> {
    if build.status != crate::build::BuildStatus::Success
        || build.stage != crate::build::BuildStage::Complete
    {
        bail!("candidate compilation is not complete");
    }
    let plan = crate::parse_execution_plan(build.id, build.modules_delta.as_ref())?;
    let binding =
        validated_candidate(build, &plan)?.context("build is not a composition candidate")?;
    Ok(handoff(build.id, build.manifest_hash.clone(), binding))
}

/// Prepare immutable inputs for a separate release build without running a
/// duplicate local compilation or granting release admission.
pub(crate) fn release_input(build: &Build) -> anyhow::Result<crate::BuildCandidateReleaseInput> {
    use crate::build::{BuildStage, BuildStatus};
    if !matches!(
        (&build.status, &build.stage),
        (BuildStatus::Queued, BuildStage::Pending)
            | (BuildStatus::Running, _)
            | (BuildStatus::Success, BuildStage::Complete)
    ) {
        bail!("failed, cancelled, or inconsistent candidates cannot export release inputs");
    }
    let plan = crate::parse_execution_plan(build.id, build.modules_delta.as_ref())?;
    let binding =
        validated_candidate(build, &plan)?.context("build is not a composition candidate")?;
    let manifest_toml = crate::execution::encode_manifest_toml(build.id, &build.manifest_snapshot)?;
    Ok(crate::BuildCandidateReleaseInput::new(
        handoff(build.id, build.manifest_hash.clone(), binding),
        manifest_toml,
        plan,
    ))
}

pub(crate) fn handoff(
    build_id: uuid::Uuid,
    request_hash: String,
    binding: BuildCandidateBinding,
) -> crate::BuildCandidateHandoff {
    crate::BuildCandidateHandoff {
        build_id,
        contract: "platform_composition_build_inputs_v1",
        request_hash,
        binding,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BuildRuntimeMode,
        build::{BuildStage, BuildStatus},
    };

    fn queued_candidate() -> (Build, BuildExecutionPlan, BuildCandidateBinding) {
        let manifest = serde_json::json!({"modules": {"blog": {"source": "path"}}});
        let binding = BuildCandidateBinding {
            base_revision: 7,
            base_manifest_hash: "b".repeat(64),
            target_manifest_hash: hash_manifest_snapshot(&manifest),
        };
        let plan = BuildExecutionPlan {
            runtime_mode: BuildRuntimeMode::Full,
            cargo_package: "rustok-server".to_owned(),
            cargo_profile: "release".to_owned(),
            cargo_target: None,
            cargo_no_default_features: true,
            cargo_features: vec!["mod-blog".to_owned()],
            cargo_command: "cargo build".to_owned(),
            admin_build: None,
            storefront_build: None,
        };
        let profile = DeploymentProfile::HeadlessApi;
        let mut build = Build::new(
            binding.manifest_ref(),
            binding.request_hash(&profile, &plan),
            binding.base_revision,
            manifest,
            "operator".to_owned(),
            profile,
        );
        let mut delta = serde_json::json!({"execution_plan": plan});
        binding.add_to(&mut delta);
        build.modules_delta = Some(delta);
        (build, plan, binding)
    }

    #[test]
    fn candidate_binds_target_base_and_execution_plan() {
        let (build, mut plan, binding) = queued_candidate();
        assert_eq!(validated_candidate(&build, &plan).unwrap(), Some(binding));
        let mut changed = build.clone();
        changed.manifest_snapshot = serde_json::json!({"modules": {}});
        assert!(validated_candidate(&changed, &plan).is_err());
        changed = build.clone();
        changed.manifest_revision += 1;
        assert!(validated_candidate(&changed, &plan).is_err());
        changed = build.clone();
        changed.modules_delta.as_mut().unwrap()[FIELD]["base_manifest_hash"] =
            serde_json::json!("c".repeat(64));
        assert!(validated_candidate(&changed, &plan).is_err());
        plan.cargo_features.clear();
        assert!(validated_candidate(&build, &plan).is_err());
    }

    #[test]
    fn release_input_exports_verified_queued_bytes_without_requiring_local_success() {
        let (mut build, _, binding) = queued_candidate();
        let exported = release_input(&build).unwrap();
        assert_eq!(exported.handoff().binding, binding);
        assert_eq!(exported.handoff().request_hash, build.manifest_hash);
        assert_eq!(
            exported.manifest_bytes(),
            crate::execution::encode_manifest_toml(build.id, &build.manifest_snapshot)
                .unwrap()
                .as_bytes()
        );
        assert_eq!(
            exported.manifest_sha256(),
            release_input(&build).unwrap().manifest_sha256()
        );
        build.status = BuildStatus::Running;
        assert_eq!(
            release_input(&build).unwrap().manifest_bytes(),
            exported.manifest_bytes()
        );
        build.manifest_snapshot = serde_json::json!({"modules": {}});
        assert!(release_input(&build).is_err());
    }

    #[test]
    fn release_input_rejects_failed_and_cancelled_jobs() {
        let (mut build, _, _) = queued_candidate();
        for status in [BuildStatus::Failed, BuildStatus::Cancelled] {
            build.status = status;
            assert!(release_input(&build).is_err());
        }
    }

    #[test]
    fn handoff_requires_success_but_never_returns_an_artifact_or_serving_state() {
        let (mut build, plan, binding) = queued_candidate();
        assert!(completed_candidate_handoff(&build).is_err());
        build.status = BuildStatus::Success;
        build.stage = BuildStage::Complete;
        let handoff = completed_candidate_handoff(&build).unwrap();
        assert_eq!(handoff.build_id, build.id);
        assert_eq!(handoff.binding, binding);
        let exported = serde_json::to_value(handoff).unwrap();
        assert!(exported.get("artifact_digest").is_none());
        assert!(exported.get("manifest_snapshot").is_none());
        build.modules_delta = Some(serde_json::json!({"execution_plan": plan}));
        assert!(completed_candidate_handoff(&build).is_err());
    }
}

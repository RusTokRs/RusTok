//! Closed native release qualification: exact selected Core/UI library cases
//! and a process-only probe of the compiled server. This evidence is not
//! deployment readiness, an authorized topology, or release admission.
use rustok_build::BuildExecutionPlan;
use rustok_runtime::NativeStartupProbeResponse;
use serde::{Deserialize, Serialize};

use crate::{
    ModuleStaticDistributionBuildEvidence, ModuleStaticDistributionRole,
    ModuleStaticDistributionRoleArtifact, NativeServerBuildEvidenceReference,
    NativeServerInventory, NativeServerPublicationError, NativeServerPublicationReceipt,
    OciArtifactReference, native_server_build_cargo_args, trust::sha256_digest,
};

pub const NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE: &str =
    "application/vnd.rustok.native-server.release-test-evidence+json";
pub const MAX_NATIVE_RELEASE_TEST_TRANSCRIPT_BYTES: u64 = 1024 * 1024;
pub const MAX_NATIVE_RELEASE_TEST_EVIDENCE_BYTES: u64 = 2 * 1024 * 1024;
const CONTRACT: &str = "rustok.native-server.release-test-evidence";
const CORE_CASES: &[&str] = &[
    "common::settings::tests::http_serving_predicate_excludes_non_serving_host_modes",
    "controllers::health::tests::readiness_profile_only_requires_local_workers_in_full_and_worker_modes",
    "controllers::health::tests::readiness_profile_skips_runtime_dependencies_for_registry_only_mode",
    "routes::tests::artifact_initial_admission_is_mounted_only_on_application_hosts",
    "routes::tests::oauth_surface_gate_matches_host_mode_and_feature_composition",
    "routes::tests::registry_only_mode_router_mounts_health_and_excludes_auth",
    "routes::tests::worker_mode_router_routes_health_check",
    "services::app_router::tests::mount_application_shell_skips_admin_and_storefront_for_headless_profile",
];
const ADMIN_CASES: &[&str] = &[
    "services::app_router::admin_asset_path_tests::extensionless_admin_subresources_do_not_receive_the_spa_document",
    "services::app_router::native_release_surface_tests::embedded_admin_rejects_missing_static_asset",
];
const STOREFRONT_CASES: &[&str] = &[
    "services::app_router::native_release_surface_tests::embedded_storefront_rejects_duplicate_query_before_runtime_access",
    "services::app_router::tests::storefront_locale_routes_do_not_consume_unmatched_server_api_paths",
];

fn rejected() -> NativeServerPublicationError {
    NativeServerPublicationError::VerificationRejected
}

/// The worker and the independent evidence verifier derive an identical
/// exact case list from the reviewed build. No caller-controlled filter,
/// wildcard, ignored test or workspace-wide suite is admitted.
pub fn native_release_test_cases(
    plan: &BuildExecutionPlan,
) -> Result<Vec<String>, NativeServerPublicationError> {
    let target = plan.cargo_target.as_deref().ok_or_else(rejected)?;
    native_server_build_cargo_args(plan, target)?;
    let mut cases = CORE_CASES.to_vec();
    if plan.cargo_features.iter().any(|f| f == "embed-admin") {
        cases.extend(ADMIN_CASES);
    }
    if plan.cargo_features.iter().any(|f| f == "embed-storefront") {
        cases.extend(STOREFRONT_CASES);
    }
    cases.sort_unstable();
    Ok(cases.into_iter().map(str::to_owned).collect())
}

pub fn native_release_test_cargo_args(
    plan: &BuildExecutionPlan,
) -> Result<Vec<String>, NativeServerPublicationError> {
    let target = plan.cargo_target.as_deref().ok_or_else(rejected)?;
    let mut args = native_server_build_cargo_args(plan, target)?;
    // Reuse the exact selected features/target from the reviewed build, but
    // run only the selected library test cases. The build command's bin
    // selector and JSON compiler stream do not apply to libtest output.
    args[0] = "test".into();
    args.retain(|arg| arg != "--message-format=json");
    let bin = args
        .iter()
        .position(|arg| arg == "--bin")
        .ok_or_else(rejected)?;
    args.splice(bin..bin + 2, ["--lib".into()]);
    args.extend(["--".into(), "--exact".into(), "--test-threads=1".into()]);
    args.extend(native_release_test_cases(plan)?);
    Ok(args)
}

/// Covered code-contract roles, not the final installation role plan.
/// One compiled server supplies the fixed runtime modes; no absent embedded
/// surface may be claimed by release-test evidence.
pub fn native_release_test_roles(
    plan: &BuildExecutionPlan,
    inventory: &NativeServerInventory,
) -> Result<Vec<ModuleStaticDistributionRoleArtifact>, NativeServerPublicationError> {
    inventory.validate().map_err(|_| rejected())?;
    native_server_build_cargo_args(plan, &inventory.identity.target)?;
    use ModuleStaticDistributionRole as Role;
    let admin = plan.cargo_features.iter().any(|f| f == "embed-admin");
    let storefront = plan.cargo_features.iter().any(|f| f == "embed-storefront");
    if admin != inventory.identity.admin_assets_digest.is_some() {
        return Err(rejected());
    }
    let mut roles = vec![Role::Monolith, Role::Api];
    if admin {
        roles.push(Role::AdminSsr);
    }
    if storefront {
        roles.push(Role::StorefrontSsr);
    }
    roles.extend([Role::Worker, Role::Registry]);
    Ok(roles
        .into_iter()
        .map(|role| ModuleStaticDistributionRoleArtifact {
            role,
            artifact_digest: inventory.files[0].digest.clone(),
        })
        .collect())
}

/// Only exact successful libtest lines are accepted. A successful Cargo
/// exit with zero matches, ignored tests, renamed cases, extra cases,
/// duplicate output or a missing successful summary is not qualification.
pub fn validate_native_release_test_transcript(
    expected: &[String],
    transcript: &str,
) -> Result<(), NativeServerPublicationError> {
    if expected.is_empty() || transcript.len() as u64 > MAX_NATIVE_RELEASE_TEST_TRANSCRIPT_BYTES {
        return Err(rejected());
    }
    let count = expected.len();
    let mut lines = transcript.lines().filter(|line| !line.trim().is_empty());
    let header = format!(
        "running {count} {}",
        if count == 1 { "test" } else { "tests" }
    );
    if lines.next() != Some(header.as_str()) {
        return Err(rejected());
    }
    let expected: std::collections::BTreeSet<_> = expected.iter().map(String::as_str).collect();
    if expected.len() != count {
        return Err(rejected());
    }
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..count {
        let name = lines
            .next()
            .and_then(|line| line.strip_prefix("test "))
            .and_then(|line| line.strip_suffix(" ... ok"))
            .ok_or_else(rejected)?;
        if !expected.contains(name) || !seen.insert(name) {
            return Err(rejected());
        }
    }
    let prefix = format!("test result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; ");
    let summary = lines
        .next()
        .and_then(|line| line.strip_prefix(&prefix))
        .ok_or_else(rejected)?;
    let (filtered, duration) = summary
        .split_once(" filtered out; finished in ")
        .ok_or_else(rejected)?;
    let secs = duration.strip_suffix('s').ok_or_else(rejected)?;
    if filtered.is_empty()
        || !filtered.bytes().all(|b| b.is_ascii_digit())
        || secs
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.)
            .is_none()
        || lines.next().is_some()
    {
        return Err(rejected());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseTestEvidenceReference {
    pub artifact: OciArtifactReference,
    pub signature: OciArtifactReference,
}

impl NativeReleaseTestEvidenceReference {
    pub fn validate_for(
        &self,
        server: &OciArtifactReference,
        signature: &OciArtifactReference,
        build: &NativeServerBuildEvidenceReference,
    ) -> Result<(), NativeServerPublicationError> {
        build.validate_for(server, signature)?;
        NativeServerBuildEvidenceReference {
            artifact: self.artifact.clone(),
            signature: self.signature.clone(),
        }
        .validate_for(server, signature)?;
        if [&self.artifact, &self.signature]
            .iter()
            .any(|r| r.digest == build.artifact.digest || r.digest == build.signature.digest)
        {
            return Err(NativeServerPublicationError::InvalidCommand);
        }
        Ok(())
    }
}

/// Verify exact server subject and bounded test layer descriptor, not its
/// signature or bytes.
pub fn native_release_test_evidence_descriptor(
    server: &OciArtifactReference,
    evidence: &OciArtifactReference,
    server_manifest: &[u8],
    evidence_manifest: &[u8],
) -> Result<crate::NativeServerSignatureDescriptor, NativeServerPublicationError> {
    crate::native_server_signature::native_server_referrer_descriptor(
        server,
        evidence,
        server_manifest,
        evidence_manifest,
        NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE,
        MAX_NATIVE_RELEASE_TEST_EVIDENCE_BYTES,
    )
}

/// Signed payload with the actual bounded exact-success libtest transcript.
/// The publisher obtains these values only from the worker's fixed command
/// and process probe. The verifier replays the transcript grammar and checks
/// all identities against the owner-read receipt and reviewed execution plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseTestEvidence {
    contract: String,
    pub server: OciArtifactReference,
    pub server_signature: OciArtifactReference,
    pub build_evidence: NativeServerBuildEvidenceReference,
    pub inventory: NativeServerInventory,
    pub cases: Vec<String>,
    pub cargo_args: Vec<String>,
    pub covered_roles: Vec<ModuleStaticDistributionRoleArtifact>,
    pub covered_role_set_digest: String,
    pub startup_nonce: uuid::Uuid,
    pub startup_probe: NativeStartupProbeResponse,
    pub transcript: String,
    pub transcript_digest: String,
}

/// Canonical subset of covered roles selected by the independent deployment
/// policy. This is still evidence, not an admission/installation receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeReleaseRoleSelection {
    pub roles: Vec<ModuleStaticDistributionRoleArtifact>,
    pub role_set_digest: String,
}

impl NativeReleaseTestEvidence {
    pub fn new(
        server: OciArtifactReference,
        server_signature: OciArtifactReference,
        build_evidence: NativeServerBuildEvidenceReference,
        inventory: NativeServerInventory,
        plan: &BuildExecutionPlan,
        startup_nonce: uuid::Uuid,
        startup_probe: NativeStartupProbeResponse,
        transcript: String,
    ) -> Result<Self, NativeServerPublicationError> {
        let covered_roles = native_release_test_roles(plan, &inventory)?;
        let covered_role_set_digest =
            ModuleStaticDistributionBuildEvidence::role_set_digest(&covered_roles)
                .map_err(|_| rejected())?;
        let evidence = Self {
            contract: CONTRACT.into(),
            server,
            server_signature,
            build_evidence,
            cases: native_release_test_cases(plan)?,
            cargo_args: native_release_test_cargo_args(plan)?,
            covered_roles,
            covered_role_set_digest,
            inventory,
            startup_nonce,
            startup_probe,
            transcript_digest: sha256_digest(transcript.as_bytes()),
            transcript,
        };
        evidence.validate(plan)?;
        Ok(evidence)
    }

    pub fn validate(&self, plan: &BuildExecutionPlan) -> Result<(), NativeServerPublicationError> {
        self.build_evidence
            .validate_for(&self.server, &self.server_signature)?;
        if self.contract != CONTRACT
            || self.cases != native_release_test_cases(plan)?
            || self.cargo_args != native_release_test_cargo_args(plan)?
            || self.covered_roles != native_release_test_roles(plan, &self.inventory)?
            || self.covered_role_set_digest
                != ModuleStaticDistributionBuildEvidence::role_set_digest(&self.covered_roles)
                    .map_err(|_| rejected())?
            || !self.startup_probe.matches_challenge(self.startup_nonce)
            || self.transcript_digest != sha256_digest(self.transcript.as_bytes())
        {
            return Err(rejected());
        }
        validate_native_release_test_transcript(&self.cases, &self.transcript)
    }

    /// Derive the exact immutable role file digests for a deployment-selected
    /// canonical subset. Require full test coverage of every selected role.
    /// The caller must obtain this role selection from independent policy,
    /// not from worker or transport input.
    pub fn select_covered_roles(
        &self,
        plan: &BuildExecutionPlan,
        required: &[ModuleStaticDistributionRole],
    ) -> Result<NativeReleaseRoleSelection, NativeServerPublicationError> {
        self.validate(plan)?;
        if required.is_empty() || required.len() > self.covered_roles.len() {
            return Err(rejected());
        }
        let mut after = 0;
        let mut selected = Vec::with_capacity(required.len());
        for role in required {
            let offset = self.covered_roles[after..]
                .iter()
                .position(|covered| covered.role == *role)
                .ok_or_else(rejected)?;
            let index = after + offset;
            selected.push(self.covered_roles[index].clone());
            after = index + 1;
        }
        let role_set_digest = ModuleStaticDistributionBuildEvidence::role_set_digest(&selected)
            .map_err(|_| rejected())?;
        Ok(NativeReleaseRoleSelection {
            roles: selected,
            role_set_digest,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, NativeServerPublicationError> {
        let bytes = serde_json::to_vec(self).map_err(|_| rejected())?;
        if bytes.len() as u64 > MAX_NATIVE_RELEASE_TEST_EVIDENCE_BYTES {
            return Err(rejected());
        }
        Ok(bytes)
    }

    pub fn verify_for(
        bytes: &[u8],
        receipt: &NativeServerPublicationReceipt,
        build_evidence: &NativeServerBuildEvidenceReference,
        plan: &BuildExecutionPlan,
    ) -> Result<Self, NativeServerPublicationError> {
        if bytes.is_empty() || bytes.len() as u64 > MAX_NATIVE_RELEASE_TEST_EVIDENCE_BYTES {
            return Err(rejected());
        }
        let evidence: Self = serde_json::from_slice(bytes).map_err(|_| rejected())?;
        if evidence.server != receipt.command.artifact
            || evidence.server_signature != receipt.command.signature
            || &evidence.build_evidence != build_evidence
            || evidence.inventory != receipt.inventory
        {
            return Err(rejected());
        }
        evidence.validate(plan)?;
        Ok(evidence)
    }
}

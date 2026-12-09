//! Data-only source overlay for a native composition candidate. Neither
//! preparing nor reading it admits a build, signs an artifact, or changes the
//! active composition. Trusted admission must independently pin both sources.

use std::{fs, path::Path};

use anyhow::{Context, Result, ensure};
use rustok_build_source::{
    ArchiveLimits, CasArchivePublisher, CasArchiveStore, SourceArchiveBuilder, SourceTreeFile,
    SourceTreeMaterializer,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{BuildCandidateBinding, BuildCandidateReleaseInput};

const OVERLAY_CONTRACT: &str = "rustok.platform_composition.release_overlay";
const BINDING_FILE: &str = "candidate-binding.json";
const MANIFEST_FILE: &str = "modules.toml";
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_BINDING_BYTES: usize = 4096;

/// This identity must come from the admitted request, not from the overlay
/// being checked. The base source digest identifies code, not serving state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCandidateOverlayBinding {
    pub build_id: Uuid,
    pub candidate: BuildCandidateBinding,
    pub request_hash: String,
    pub platform_source_digest: String,
    pub manifest_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NativeCandidateOverlayReceipt {
    pub contract: &'static str,
    pub binding: NativeCandidateOverlayBinding,
    pub overlay_reference: String,
    pub overlay_digest: String,
    pub created: bool,
}

impl NativeCandidateOverlayBinding {
    fn encoded(&self) -> Result<Vec<u8>> {
        ensure!(
            !self.build_id.is_nil()
                && self.candidate.base_revision > 0
                && is_sha256(&self.candidate.base_manifest_hash)
                && is_sha256(&self.candidate.target_manifest_hash)
                && is_sha256(&self.request_hash)
                && is_sha256(&self.manifest_sha256)
                && self
                    .platform_source_digest
                    .strip_prefix("sha256:")
                    .is_some_and(is_sha256),
            "native candidate overlay binding is invalid"
        );
        let bytes = serde_json::to_vec(&self)?;
        ensure!(
            bytes.len() <= MAX_BINDING_BYTES,
            "overlay binding is too large"
        );
        Ok(bytes)
    }
}

impl BuildCandidateReleaseInput {
    /// Publish only the validated queued inputs to an explicitly selected
    /// source CAS. The supplied code digest is not a review or admission grant.
    pub fn publish_native_candidate_overlay(
        &self,
        source_cas: &Path,
        platform_source_digest: &str,
    ) -> Result<NativeCandidateOverlayReceipt> {
        let binding = self.native_overlay_binding(platform_source_digest);
        let publisher = CasArchivePublisher::new(source_cas.to_path_buf())?;
        let files = overlay_files(&binding, self.manifest_bytes())?;
        let scratch = tempfile::tempdir()?;
        let source_root = scratch.path().join("overlay");
        let archive = scratch.path().join("overlay.tar");
        let limits = overlay_limits()?;
        SourceTreeMaterializer::new(limits).write(&files, &source_root)?;
        let packaged = SourceArchiveBuilder::new(limits).write(&source_root, &archive)?;
        let published = publisher.publish(&archive, &packaged.source_digest, limits)?;
        Ok(NativeCandidateOverlayReceipt {
            contract: OVERLAY_CONTRACT,
            binding,
            overlay_reference: format!("cas://{}", published.source_digest),
            overlay_digest: published.source_digest,
            created: published.created,
        })
    }

    /// Reopen the stored overlay using the verified candidate, not identities
    /// taken from the overlay itself. This is report/preparation only.
    pub fn read_native_candidate_overlay(
        &self,
        source_cas: &Path,
        platform_source_digest: &str,
        overlay_digest: &str,
    ) -> Result<Vec<u8>> {
        let store = CasArchiveStore::new(source_cas.to_path_buf())?;
        load_native_candidate_overlay(
            &store,
            overlay_digest,
            &self.native_overlay_binding(platform_source_digest),
        )
    }

    /// Derive the exact expected evidence from verified candidate inputs.
    /// The caller still owns platform source review and release admission.
    pub fn native_overlay_binding(
        &self,
        platform_source_digest: &str,
    ) -> NativeCandidateOverlayBinding {
        NativeCandidateOverlayBinding {
            build_id: self.handoff().build_id,
            candidate: self.handoff().binding.clone(),
            request_hash: self.handoff().request_hash.clone(),
            platform_source_digest: platform_source_digest.to_owned(),
            manifest_sha256: self.manifest_sha256().to_owned(),
        }
    }
}

/// Read the exact materialized manifest against an independently supplied
/// expected binding and overlay digest. The overlay contains data only, and
/// does not establish code-source trust, serving freshness, or build success.
pub fn load_native_candidate_overlay(
    source_store: &CasArchiveStore,
    overlay_digest: &str,
    expected: &NativeCandidateOverlayBinding,
) -> Result<Vec<u8>> {
    let expected_binding = expected.encoded()?;
    let scratch = tempfile::tempdir()?;
    let tree = scratch.path().join("overlay");
    let extracted = source_store.materialize(
        &format!("cas://{overlay_digest}"),
        overlay_digest,
        &tree,
        overlay_limits()?,
    )?;
    ensure!(
        extracted.entries == 2,
        "native candidate overlay must contain exactly two files"
    );
    let binding = fs::read(tree.join(BINDING_FILE)).context("read overlay binding")?;
    ensure!(
        binding == expected_binding,
        "native candidate overlay does not match the admitted binding"
    );
    let manifest = fs::read(tree.join(MANIFEST_FILE)).context("read overlay manifest")?;
    check_manifest(&manifest, &expected.manifest_sha256)?;
    Ok(manifest)
}

fn overlay_files(
    binding: &NativeCandidateOverlayBinding,
    manifest: &[u8],
) -> Result<[SourceTreeFile; 2]> {
    check_manifest(manifest, &binding.manifest_sha256)?;
    Ok([
        SourceTreeFile::new(BINDING_FILE, binding.encoded()?),
        SourceTreeFile::new(MANIFEST_FILE, manifest),
    ])
}

fn overlay_limits() -> Result<ArchiveLimits> {
    let content_bytes = (MAX_MANIFEST_BYTES + MAX_BINDING_BYTES) as u64;
    Ok(ArchiveLimits::new(content_bytes + 4096, content_bytes, 2)?)
}

fn check_manifest(bytes: &[u8], expected_sha256: &str) -> Result<()> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_MANIFEST_BYTES,
        "native candidate overlay manifest exceeds its size budget or is empty"
    );
    ensure!(
        hex::encode(Sha256::digest(bytes)) == expected_sha256,
        "native candidate overlay manifest digest does not match the admitted input"
    );
    Ok(())
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BuildCandidateHandoff;

    fn input() -> BuildCandidateReleaseInput {
        BuildCandidateReleaseInput::new(
            BuildCandidateHandoff {
                build_id: Uuid::new_v4(),
                contract: "platform_composition_build_inputs_v1",
                request_hash: "1".repeat(64),
                binding: BuildCandidateBinding {
                    base_revision: 3,
                    base_manifest_hash: "2".repeat(64),
                    target_manifest_hash: "3".repeat(64),
                },
            },
            "schema = 2\n[modules]\n".to_string(),
            crate::BuildExecutionPlan {
                runtime_mode: crate::BuildRuntimeMode::Full,
                cargo_package: "rustok-server".into(),
                cargo_profile: "release".into(),
                cargo_target: Some("x86_64-unknown-linux-gnu".into()),
                cargo_no_default_features: true,
                cargo_features: vec!["mod-blog".into()],
                cargo_command: "cargo build".into(),
                admin_build: None,
                storefront_build: None,
            },
        )
    }

    #[test]
    fn exact_replay_converges_and_other_base_code_is_a_distinct_overlay() {
        let cas = tempfile::tempdir().unwrap();
        let store = CasArchiveStore::new(cas.path().to_path_buf()).unwrap();
        let input = input();
        let base = format!("sha256:{}", "a".repeat(64));
        let first = input
            .publish_native_candidate_overlay(cas.path(), &base)
            .unwrap();
        let replay = input
            .publish_native_candidate_overlay(cas.path(), &base)
            .unwrap();
        assert!(first.created && !replay.created);
        assert_eq!(first.overlay_digest, replay.overlay_digest);
        let other = input
            .publish_native_candidate_overlay(cas.path(), &format!("sha256:{}", "b".repeat(64)))
            .unwrap();
        assert_ne!(first.overlay_digest, other.overlay_digest);
        assert!(
            load_native_candidate_overlay(&store, &other.overlay_digest, &first.binding).is_err()
        );
        assert_eq!(
            load_native_candidate_overlay(&store, &first.overlay_digest, &first.binding).unwrap(),
            input.manifest_bytes()
        );
        let mut stale = first.binding.clone();
        stale.candidate.base_revision += 1;
        assert!(load_native_candidate_overlay(&store, &first.overlay_digest, &stale).is_err());
    }

    #[test]
    fn overlay_rejects_manifest_substitution_even_with_a_valid_cas_digest() {
        let cas = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let input = input();
        let expected = input
            .publish_native_candidate_overlay(cas.path(), &format!("sha256:{}", "a".repeat(64)))
            .unwrap()
            .binding;
        let root = scratch.path().join("misbound");
        let path = scratch.path().join("misbound.tar");
        let limits = overlay_limits().unwrap();
        SourceTreeMaterializer::new(limits)
            .write(
                &[
                    SourceTreeFile::new(BINDING_FILE, expected.encoded().unwrap()),
                    SourceTreeFile::new(MANIFEST_FILE, b"schema = 1\n".as_slice()),
                ],
                &root,
            )
            .unwrap();
        let archive = SourceArchiveBuilder::new(limits)
            .write(&root, &path)
            .unwrap();
        let publisher = CasArchivePublisher::new(cas.path().to_path_buf()).unwrap();
        publisher
            .publish(&path, &archive.source_digest, limits)
            .unwrap();
        let store = CasArchiveStore::new(cas.path().to_path_buf()).unwrap();
        let error =
            load_native_candidate_overlay(&store, &archive.source_digest, &expected).unwrap_err();
        assert!(error.to_string().contains("manifest digest"));
    }

    #[test]
    fn bad_platform_source_digest_does_not_publish_an_overlay() {
        let cas = tempfile::tempdir().unwrap();
        assert!(
            input()
                .publish_native_candidate_overlay(cas.path(), "main")
                .is_err()
        );
        assert!(fs::read_dir(cas.path()).unwrap().next().is_none());
    }
}

//! Transport-neutral operator review state. The owner supplies all admission
//! authority; this state only freezes the exact reviewed command for retry.
use rustok_api::{
    MarketplaceModule,
    module_marketplace::{
        ArtifactAdmissionConfirmation, ArtifactAdmissionPreviewRequest,
        ArtifactAdmissionPreviewView, ArtifactAdmissionReceiptView,
    },
};
use std::collections::HashSet;
use uuid::Uuid;

pub fn selection_key(selection: &ArtifactAdmissionPreviewRequest) -> String {
    format!("{} · {}", selection.slug, selection.version)
}

pub fn choices(catalog: &[MarketplaceModule]) -> Vec<ArtifactAdmissionPreviewRequest> {
    let mut seen = HashSet::new();
    catalog
        .iter()
        .filter(|module| {
            module.kind == "optional"
                && module.source == "registry"
                && rustok_api::is_valid_module_slug(&module.slug)
        })
        .flat_map(|module| {
            module
                .versions
                .iter()
                .filter(|release| {
                    !release.yanked && !release.version.is_empty() && release.version.len() <= 128
                })
                .map(|release| ArtifactAdmissionPreviewRequest {
                    slug: module.slug.clone(),
                    version: release.version.clone(),
                })
        })
        .filter(|selection| seen.insert(selection_key(selection)))
        .collect()
}

fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn positive_revision(value: &str) -> bool {
    !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<i64>().is_ok_and(|revision| revision > 0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdmissionReview {
    pub preview: ArtifactAdmissionPreviewView,
    pub command: ArtifactAdmissionConfirmation,
}

impl AdmissionReview {
    pub fn new(
        selection: &ArtifactAdmissionPreviewRequest,
        preview: ArtifactAdmissionPreviewView,
        key: Uuid,
    ) -> Option<Self> {
        let mut dependency_slugs = HashSet::new();
        if preview.slug != selection.slug
            || preview.version != selection.version
            || !digest(&preview.manifest_digest)
            || !digest(&preview.payload_digest)
            || !digest(&preview.confirmation_digest)
            || !positive_revision(&preview.trust_policy_revision)
            || !positive_revision(&preview.capability_policy_revision)
            || !positive_revision(&preview.capability_grant_revision)
            || preview.dependencies.iter().any(|node| {
                !rustok_api::is_valid_module_slug(&node.slug)
                    || node.version.is_empty()
                    || !digest(&node.manifest_digest)
                    || !digest(&node.payload_digest)
                    || !dependency_slugs.insert(node.slug.as_str())
            })
            || preview.granted_capabilities.iter().any(String::is_empty)
            || key.is_nil()
        {
            return None;
        }
        Some(Self {
            command: ArtifactAdmissionConfirmation {
                slug: selection.slug.clone(),
                version: selection.version.clone(),
                confirmation_digest: preview.confirmation_digest.clone(),
                idempotency_key: key,
            },
            preview,
        })
    }
}

pub fn valid_receipt(receipt: &ArtifactAdmissionReceiptView) -> bool {
    !receipt.installation_id.is_nil()
        && matches!(
            receipt.permission_registration.as_str(),
            "not_required" | "pending" | "registered"
        )
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AdmissionState {
    #[default]
    Idle,
    Reviewing,
    PreviewError(String),
    Reviewed(AdmissionReview),
    Confirming(AdmissionReview),
    Uncertain(AdmissionReview, String),
    Receipt(AdmissionReview, ArtifactAdmissionReceiptView),
}

impl AdmissionState {
    pub fn can_select(&self) -> bool {
        matches!(self, Self::Idle | Self::PreviewError(_))
    }

    pub fn busy(&self) -> bool {
        matches!(self, Self::Reviewing | Self::Confirming(_))
    }

    pub fn review(&self) -> Option<&AdmissionReview> {
        match self {
            Self::Reviewed(review)
            | Self::Confirming(review)
            | Self::Uncertain(review, _)
            | Self::Receipt(review, _) => Some(review),
            _ => None,
        }
    }

    pub fn retryable(&self) -> Option<&AdmissionReview> {
        match self {
            Self::Reviewed(review) | Self::Uncertain(review, _) => Some(review),
            Self::Receipt(review, receipt) if receipt.permission_registration == "pending" => {
                Some(review)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn selection() -> ArtifactAdmissionPreviewRequest {
        ArtifactAdmissionPreviewRequest {
            slug: "external".into(),
            version: "1.0.0".into(),
        }
    }

    fn preview() -> ArtifactAdmissionPreviewView {
        ArtifactAdmissionPreviewView {
            slug: "external".into(),
            version: "1.0.0".into(),
            manifest_digest: format!("sha256:{}", "a".repeat(64)),
            payload_digest: format!("sha256:{}", "b".repeat(64)),
            confirmation_digest: format!("sha256:{}", "c".repeat(64)),
            dependencies: vec![],
            granted_capabilities: vec![],
            trust_policy_revision: "1".into(),
            capability_policy_revision: "2".into(),
            capability_grant_revision: "3".into(),
        }
    }

    #[test]
    fn artifact_admission_choices_include_only_exact_non_yanked_optional_registry_versions() {
        let module = |slug: &str, source: &str, kind: &str| -> MarketplaceModule {
            serde_json::from_value(serde_json::json!({
                "slug": slug, "name": slug, "latestVersion": "2.0.0", "description": "",
                "source": source, "kind": kind, "category": "tool", "tags": [],
                "iconUrl": null, "bannerUrl": null, "screenshots": [], "crateName": slug,
                "dependencies": [], "ownership": "third_party", "trustLevel": "unverified",
                "rustokMinVersion": null, "rustokMaxVersion": null, "publisher": null,
                "checksumSha256": null, "signaturePresent": false,
                "versions": [
                    {"version": "1.0.0", "changelog": null, "yanked": false, "publishedAt": null, "checksumSha256": null, "signaturePresent": false},
                    {"version": "2.0.0", "changelog": null, "yanked": true, "publishedAt": null, "checksumSha256": null, "signaturePresent": false}
                ],
                "hasAdminUi": false, "hasStorefrontUi": false, "uiClassification": "no_ui",
                "registryLifecycle": null, "compatible": true, "recommendedAdminSurfaces": [],
                "showcaseAdminSurfaces": [], "settingsSchema": [], "installed": false,
                "installedVersion": null, "updateAvailable": false
            })).unwrap()
        };
        assert_eq!(
            choices(&[
                module("external", "registry", "optional"),
                module("external", "registry", "optional"),
                module("native", "path", "optional"),
                module("core", "registry", "core"),
            ]),
            vec![selection()]
        );
    }

    #[test]
    fn artifact_admission_review_rejects_unmatched_and_invalid_owner_response() {
        let mut wrong = preview();
        wrong.version = "2.0.0".into();
        assert!(AdmissionReview::new(&selection(), wrong, Uuid::new_v4()).is_none());
        let mut wrong = preview();
        wrong.confirmation_digest = "invalid".into();
        assert!(AdmissionReview::new(&selection(), wrong, Uuid::new_v4()).is_none());
        let mut wrong = preview();
        wrong.trust_policy_revision = "9223372036854775808".into();
        assert!(AdmissionReview::new(&selection(), wrong, Uuid::new_v4()).is_none());
        assert!(AdmissionReview::new(&selection(), preview(), Uuid::nil()).is_none());
    }

    #[test]
    fn artifact_admission_retry_preserves_exact_review_and_key() {
        let key = Uuid::new_v4();
        let review = AdmissionReview::new(&selection(), preview(), key).unwrap();
        let uncertain = AdmissionState::Uncertain(review.clone(), "lost response".into());
        assert!(!uncertain.can_select());
        assert_eq!(uncertain.retryable().unwrap().command, review.command);
        assert_eq!(uncertain.retryable().unwrap().command.idempotency_key, key);
        let pending = ArtifactAdmissionReceiptView {
            installation_id: Uuid::new_v4(),
            created: false,
            permission_registration: "pending".into(),
        };
        assert!(valid_receipt(&pending));
        let receipt = AdmissionState::Receipt(review.clone(), pending.clone());
        assert_eq!(receipt.retryable().unwrap().command, review.command);
        let registered = ArtifactAdmissionReceiptView {
            permission_registration: "registered".into(),
            ..pending
        };
        assert!(
            AdmissionState::Receipt(review, registered)
                .retryable()
                .is_none()
        );
        assert!(AdmissionState::Reviewing.busy());
    }
}

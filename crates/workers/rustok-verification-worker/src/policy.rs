use std::{
    collections::HashSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// Platform-owned trust inputs mounted into the isolated worker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationPolicy {
    pub trust_policy_revision: u64,
    pub capability_policy_revision: u64,
    pub trust_root: VerificationTrustRoots,
    pub allowed_builders: Vec<String>,
    pub allowed_source_repositories: Vec<String>,
    pub allowed_source_refs: Vec<String>,
    pub allowed_build_types: Vec<String>,
    pub allowed_licenses: Vec<String>,
    pub allowed_cyclonedx_spec_versions: Vec<String>,
    pub maximum_vulnerability_severity: String,
}

/// Explicit active/retiring trust roots for a bounded key-rotation window.
///
/// Only the active root is required. A retiring root is a deliberate overlap,
/// never an implicit fallback: it has a hard Unix-second expiry and is ignored
/// at and after that instant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationTrustRoots {
    pub active: VerificationTrustRoot,
    #[serde(default)]
    pub retiring: Option<VerificationRetiringTrustRoot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationRetiringTrustRoot {
    pub root: VerificationTrustRoot,
    pub retire_after_unix_seconds: u64,
}

/// One concrete trust-root mode. Keyless Sigstore and first-party KMS keys
/// never share an implicit fallback path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VerificationTrustRoot {
    KeylessSigstore {
        allowed_signer_identities: Vec<String>,
        allowed_oidc_issuers: Vec<String>,
        require_transparency_bundle: bool,
    },
    KmsKey {
        key_reference: String,
        signer_identity: String,
        require_transparency_bundle: bool,
    },
    /// Explicit first-party private key trust without a public transparency
    /// log. The key must be deployment-owned and the repositories must be
    /// dedicated to first-party releases. This is never a fallback from
    /// keyless or ordinary KMS transparency verification.
    PrivateKmsKey {
        key_reference: String,
        signer_identity: String,
        repositories: Vec<PrivateTrustRepository>,
    },
}

/// Exact private registry/repository authorization for key-only trust.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateTrustRepository {
    pub registry: String,
    pub repository: String,
}

impl PrivateTrustRepository {
    fn validate(&self) -> Result<(), String> {
        if self.repository.len() > 512 {
            return Err("private trust repository exceeds bound".into());
        }
        rustok_modules::OciArtifactReference {
            registry: self.registry.clone(),
            repository: self.repository.clone(),
            digest: format!("sha256:{}", "0".repeat(64)),
        }
        .validate()
        .map_err(|_| "invalid private trust repository".into())
    }

    pub(crate) fn matches(&self, reference: &rustok_modules::OciArtifactReference) -> bool {
        self.registry == reference.registry && self.repository == reference.repository
    }
}

impl VerificationPolicy {
    /// Reject incomplete policy rather than silently broadening an admission
    /// decision. Every configured allow-list is part of the admission AND.
    pub fn validate(&self) -> Result<(), String> {
        if self.trust_policy_revision == 0 || self.capability_policy_revision == 0 {
            return Err("verification policy revisions must be positive".into());
        }
        let required = [
            ("allowed_builders", &self.allowed_builders),
            (
                "allowed_source_repositories",
                &self.allowed_source_repositories,
            ),
            ("allowed_source_refs", &self.allowed_source_refs),
            ("allowed_build_types", &self.allowed_build_types),
            ("allowed_licenses", &self.allowed_licenses),
            (
                "allowed_cyclonedx_spec_versions",
                &self.allowed_cyclonedx_spec_versions,
            ),
        ];
        validate_trust_root(&self.trust_root.active)?;
        if let Some(retiring) = &self.trust_root.retiring {
            if retiring.retire_after_unix_seconds == 0 || retiring.root == self.trust_root.active {
                return Err(
                    "verification policy retiring trust root must differ from active and have an expiry"
                        .into(),
                );
            }
            validate_trust_root(&retiring.root)?;
            // Rotation cannot silently transition to a weaker transparency
            // requirement when the active trust root rejects a release.
            if matches!(
                self.trust_root.active,
                VerificationTrustRoot::PrivateKmsKey { .. }
            ) != matches!(retiring.root, VerificationTrustRoot::PrivateKmsKey { .. })
            {
                return Err("private key-only and transparency trust roots cannot overlap".into());
            }
            if let (
                VerificationTrustRoot::PrivateKmsKey {
                    repositories: active,
                    ..
                },
                VerificationTrustRoot::PrivateKmsKey {
                    repositories: previous,
                    ..
                },
            ) = (&self.trust_root.active, &retiring.root)
                && previous
                    .iter()
                    .any(|repository| !active.contains(repository))
            {
                return Err("retiring private trust must not restore a removed repository".into());
            }
        }
        for (name, values) in required {
            validate_values(name, values)?;
        }
        if vulnerability_severity_rank(&self.maximum_vulnerability_severity).is_none() {
            return Err("verification policy has an invalid maximum_vulnerability_severity".into());
        }
        Ok(())
    }

    pub(crate) fn trust_roots_at(&self, unix_seconds: u64) -> Vec<&VerificationTrustRoot> {
        let mut roots = vec![&self.trust_root.active];
        if let Some(retiring) = &self.trust_root.retiring
            && unix_seconds < retiring.retire_after_unix_seconds
        {
            roots.push(&retiring.root);
        }
        roots
    }

    pub(crate) fn current_unix_seconds() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(u64::MAX)
    }

    pub fn signer_is_allowed(&self, signer_identity: &str) -> bool {
        self.signer_is_allowed_at(signer_identity, Self::current_unix_seconds())
    }

    fn signer_is_allowed_at(&self, signer_identity: &str, unix_seconds: u64) -> bool {
        self.trust_roots_at(unix_seconds)
            .into_iter()
            .any(|root| signer_is_allowed(root, signer_identity))
    }
}

fn validate_trust_root(trust_root: &VerificationTrustRoot) -> Result<(), String> {
    match trust_root {
        VerificationTrustRoot::KeylessSigstore {
            allowed_signer_identities,
            allowed_oidc_issuers,
            ..
        } => {
            validate_values("allowed_signer_identities", allowed_signer_identities)?;
            validate_values("allowed_oidc_issuers", allowed_oidc_issuers)?;
        }
        VerificationTrustRoot::KmsKey {
            key_reference,
            signer_identity,
            ..
        } => validate_key_reference(key_reference, signer_identity)?,
        VerificationTrustRoot::PrivateKmsKey {
            key_reference,
            signer_identity,
            repositories,
        } => {
            validate_key_reference(key_reference, signer_identity)?;
            if repositories.is_empty() || repositories.len() > 64 {
                return Err("private key-only trust requires exact bounded repositories".into());
            }
            let mut unique = HashSet::new();
            for repository in repositories {
                repository.validate()?;
                if !unique.insert(repository) {
                    return Err("duplicate private trust repository".into());
                }
            }
        }
    }
    Ok(())
}

fn validate_key_reference(key_reference: &str, signer_identity: &str) -> Result<(), String> {
    if !canonical_value(key_reference)
        || !canonical_value(signer_identity)
        || !(Path::new(key_reference).is_absolute()
            || ["awskms://", "azurekms://", "gcpkms://", "hashivault://"]
                .iter()
                .any(|prefix| {
                    key_reference
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| !suffix.trim().is_empty())
                }))
    {
        return Err("verification policy requires an explicit absolute public key path or supported KMS reference and signer identity".into());
    }
    Ok(())
}

fn signer_is_allowed(trust_root: &VerificationTrustRoot, signer_identity: &str) -> bool {
    match trust_root {
        VerificationTrustRoot::KeylessSigstore {
            allowed_signer_identities,
            ..
        } => allowed_signer_identities
            .iter()
            .any(|identity| identity == signer_identity),
        VerificationTrustRoot::KmsKey {
            signer_identity: configured,
            ..
        }
        | VerificationTrustRoot::PrivateKmsKey {
            signer_identity: configured,
            ..
        } => configured == signer_identity,
    }
}

fn validate_values(name: &str, values: &[String]) -> Result<(), String> {
    let mut unique = HashSet::new();
    if values.is_empty()
        || values
            .iter()
            .any(|value| !canonical_value(value) || !unique.insert(value))
    {
        return Err(format!(
            "verification policy requires non-empty canonical unique {name}"
        ));
    }
    Ok(())
}

fn canonical_value(value: &str) -> bool {
    !value.is_empty() && value.trim() == value && !value.chars().any(char::is_control)
}

pub(crate) fn vulnerability_severity_rank(severity: &str) -> Option<u8> {
    match severity.to_ascii_lowercase().as_str() {
        "none" | "info" => Some(0),
        "low" => Some(1),
        "medium" | "moderate" => Some(2),
        "high" => Some(3),
        "critical" => Some(4),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        VerificationPolicy, VerificationRetiringTrustRoot, VerificationTrustRoot,
        VerificationTrustRoots,
    };

    fn policy(trust_root: VerificationTrustRoot) -> VerificationPolicy {
        VerificationPolicy {
            trust_policy_revision: 1,
            capability_policy_revision: 1,
            trust_root: VerificationTrustRoots {
                active: trust_root,
                retiring: None,
            },
            allowed_builders: vec!["https://build.rustok.dev/worker".into()],
            allowed_source_repositories: vec!["https://github.com/rustok/module".into()],
            allowed_source_refs: vec!["refs/heads/main".into()],
            allowed_build_types: vec!["https://rustok.dev/build/wasm/v1".into()],
            allowed_licenses: vec!["MIT".into()],
            allowed_cyclonedx_spec_versions: vec!["1.6".into()],
            maximum_vulnerability_severity: "high".into(),
        }
    }

    #[test]
    fn kms_trust_root_does_not_require_keyless_identity_inputs() {
        let policy = policy(VerificationTrustRoot::KmsKey {
            key_reference: "awskms:///alias/rustok-module-signing".into(),
            signer_identity: "first-party-release".into(),
            require_transparency_bundle: true,
        });
        assert!(policy.validate().is_ok());
        assert!(policy.signer_is_allowed("first-party-release"));
        assert!(!policy.signer_is_allowed("builder@rustok.dev"));
    }

    #[test]
    fn no_ambient_or_relative_key_source_and_no_zero_revisions() {
        for key in [
            "env://KEY",
            "https://example/key",
            "cosign.pub",
            "awskms://",
            " awskms://key",
            "/etc/key\n",
        ] {
            let policy = policy(VerificationTrustRoot::KmsKey {
                key_reference: key.into(),
                signer_identity: "release".into(),
                require_transparency_bundle: true,
            });
            assert!(policy.validate().is_err(), "{key:?}");
        }
        let mut policy = policy(VerificationTrustRoot::KmsKey {
            key_reference: "/mounted/release.pub".into(),
            signer_identity: "release".into(),
            require_transparency_bundle: true,
        });
        assert!(policy.validate().is_ok());
        policy.capability_policy_revision = 0;
        assert!(policy.validate().is_err());
        policy.capability_policy_revision = 1;
        policy.trust_policy_revision = 0;
        assert!(policy.validate().is_err());
        policy.trust_policy_revision = 1;
        policy.allowed_licenses.push("MIT".into());
        assert!(policy.validate().is_err());
    }

    #[test]
    fn private_key_only_mode_requires_exact_unique_repository_and_is_not_a_kms_default() {
        let target = super::PrivateTrustRepository {
            registry: "private.example:8443".into(),
            repository: "first-party/modules".into(),
        };
        let root = |repositories| VerificationTrustRoot::PrivateKmsKey {
            key_reference: "/mounted/first-party.pub".into(),
            signer_identity: "private-release".into(),
            repositories,
        };
        assert!(policy(root(vec![])).validate().is_err());
        assert!(
            policy(root(vec![target.clone(), target.clone()]))
                .validate()
                .is_err()
        );
        assert!(
            policy(root(vec![super::PrivateTrustRepository {
                registry: "user@private.example".into(),
                ..target.clone()
            }]))
            .validate()
            .is_err()
        );
        assert!(policy(root(vec![target.clone()])).validate().is_ok());
        let reference = rustok_modules::OciArtifactReference {
            registry: target.registry.clone(),
            repository: target.repository.clone(),
            digest: format!("sha256:{}", "a".repeat(64)),
        };
        assert!(target.matches(&reference));
        assert!(!target.matches(&rustok_modules::OciArtifactReference {
            repository: "first-party/modules/other".into(),
            ..reference.clone()
        }));
        assert!(!target.matches(&rustok_modules::OciArtifactReference {
            registry: "other.example".into(),
            ..reference
        }));
        // A typo or transparency-ignoring field must not be silently accepted
        // by either the ordinary root or private-key-only root.
        assert!(serde_json::from_value::<VerificationTrustRoot>(serde_json::json!({
            "kind":"kms_key", "key_reference":"/mounted/key.pub", "signer_identity":"test",
            "require_transparency_bundle":false, "repositories":[{"registry":"private.example","repository":"first-party/modules"}]
        })).is_err());
        assert!(serde_json::from_value::<VerificationTrustRoot>(serde_json::json!({
            "kind":"private_kms_key", "key_reference":"/mounted/key.pub", "signer_identity":"test",
            "require_transparency_bundle":true, "repositories":[{"registry":"private.example","repository":"first-party/modules"}]
        })).is_err());
    }

    #[test]
    fn private_key_only_rotation_cannot_overlap_transparency_roots() {
        let private = VerificationTrustRoot::PrivateKmsKey {
            key_reference: "/mounted/first-party.pub".into(),
            signer_identity: "private-release".into(),
            repositories: vec![super::PrivateTrustRepository {
                registry: "private.example".into(),
                repository: "first-party/modules".into(),
            }],
        };
        let transparent = VerificationTrustRoot::KmsKey {
            key_reference: "/mounted/marketplace.pub".into(),
            signer_identity: "marketplace-release".into(),
            require_transparency_bundle: true,
        };
        for (active, retiring) in [
            (private.clone(), transparent.clone()),
            (transparent, private.clone()),
        ] {
            let mut policy = policy(active);
            policy.trust_root.retiring = Some(VerificationRetiringTrustRoot {
                root: retiring,
                retire_after_unix_seconds: u64::MAX,
            });
            assert!(policy.validate().is_err());
        }
        let mut policy = policy(private.clone());
        let mut retired = private;
        if let VerificationTrustRoot::PrivateKmsKey { key_reference, .. } = &mut retired {
            *key_reference = "/mounted/previous.pub".into();
        }
        policy.trust_root.retiring = Some(VerificationRetiringTrustRoot {
            root: retired,
            retire_after_unix_seconds: u64::MAX,
        });
        assert!(policy.validate().is_ok());
        if let Some(VerificationRetiringTrustRoot {
            root: VerificationTrustRoot::PrivateKmsKey { repositories, .. },
            ..
        }) = &mut policy.trust_root.retiring
        {
            repositories.push(super::PrivateTrustRepository {
                registry: "private.example".into(),
                repository: "first-party/removed".into(),
            });
        }
        assert!(policy.validate().is_err());
    }

    #[test]
    fn keyless_trust_root_rejects_empty_issuer_allow_list() {
        let policy = policy(VerificationTrustRoot::KeylessSigstore {
            allowed_signer_identities: vec!["builder@rustok.dev".into()],
            allowed_oidc_issuers: Vec::new(),
            require_transparency_bundle: true,
        });
        assert!(policy.validate().is_err());
    }

    #[test]
    fn retiring_root_is_accepted_only_before_its_explicit_expiry() {
        let active = VerificationTrustRoot::KmsKey {
            key_reference: "awskms:///alias/current".into(),
            signer_identity: "current-release".into(),
            require_transparency_bundle: true,
        };
        let retiring = VerificationTrustRoot::KmsKey {
            key_reference: "awskms:///alias/retiring".into(),
            signer_identity: "retiring-release".into(),
            require_transparency_bundle: true,
        };
        let mut policy = policy(active);
        policy.trust_root.retiring = Some(VerificationRetiringTrustRoot {
            root: retiring,
            retire_after_unix_seconds: 100,
        });

        assert!(policy.validate().is_ok());
        assert!(policy.signer_is_allowed_at("retiring-release", 99));
        assert!(!policy.signer_is_allowed_at("retiring-release", 100));
        assert!(policy.signer_is_allowed_at("current-release", 100));
    }
}

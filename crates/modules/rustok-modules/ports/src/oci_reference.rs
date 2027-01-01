//! Exact immutable OCI identity, independent of installation/registry storage.
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("invalid OCI artifact reference: {0}")]
pub struct OciArtifactReferenceError(pub String);

/// A digest-pinned OCI manifest location. Tags are deliberately not part of the
/// install contract: an installation is always reproducible from an immutable
/// manifest digest. The executable layer digest remains in the descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OciArtifactReference {
    pub registry: String,
    pub repository: String,
    pub digest: String,
}

impl OciArtifactReference {
    pub fn validate_registry_host(registry: &str) -> Result<(), OciArtifactReferenceError> {
        if registry.is_empty()
            || registry.len() > 253
            || registry.contains(['/', '@', '?', '#', '\\', '%'])
            || registry
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control())
            || !url::Url::parse(&format!("https://{}/", registry)).is_ok_and(|url| {
                url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
        {
            return Err(OciArtifactReferenceError(
                "registry must be a non-empty OCI host".to_string(),
            ));
        }
        Ok(())
    }

    fn validate_repository_path(repository: &str) -> Result<(), OciArtifactReferenceError> {
        if repository.trim().is_empty()
            || repository.starts_with('/')
            || repository.ends_with('/')
            || repository
                .split('/')
                .any(|segment| segment.is_empty() || !valid_repository_segment(segment))
        {
            return Err(OciArtifactReferenceError(
                "repository must be lowercase slash-separated OCI path segments".to_string(),
            ));
        }
        Ok(())
    }

    /// Trust and signing selectors must share an exact canonical OCI identity,
    /// never a different textual alias of the same registry or repository.
    pub fn validate_canonical_repository(
        registry: &str,
        repository: &str,
    ) -> Result<(), OciArtifactReferenceError> {
        Self::validate_registry_host(registry)?;
        Self::validate_repository_path(repository)?;
        let invalid = || {
            OciArtifactReferenceError(
                "trust registry/repository must use explicit canonical OCI identity".into(),
            )
        };
        let url = url::Url::parse(&format!("https://{registry}/")).map_err(|_| invalid())?;
        let host = url.host_str().ok_or_else(invalid)?;
        let canonical = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        if canonical != registry
            || !registry
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".:-[]".contains(&byte))
            || url.port() == Some(0)
            || host.ends_with('.')
            || host.starts_with('-')
            || !(host.contains('.') || host.contains(':') || url.port().is_some())
            || matches!(host, "index.docker.io" | "registry-1.docker.io")
            || (host == "docker.io" && !repository.contains('/'))
            || repository.len() > 512
            || repository
                .split('/')
                .any(|segment| !canonical_oci_repository_segment(segment))
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), OciArtifactReferenceError> {
        Self::validate_registry_host(&self.registry)?;
        Self::validate_repository_path(&self.repository)?;
        if !crate::is_sha256_digest(&self.digest) {
            return Err(OciArtifactReferenceError(
                "digest must be a sha256 digest".to_string(),
            ));
        }
        Ok(())
    }

    pub fn canonical(&self) -> String {
        format!("{}/{}@{}", self.registry, self.repository, self.digest)
    }
}

// Distribution repository components are alphanumeric runs separated by
// one dot, one or two underscores, or one or more hyphens.
fn canonical_oci_repository_segment(segment: &str) -> bool {
    let mut bytes = segment.bytes().peekable();
    if !bytes.peek().is_some_and(u8::is_ascii_alphanumeric) {
        return false;
    }
    while let Some(byte) = bytes.next() {
        if byte.is_ascii_alphanumeric() {
            continue;
        }
        let mut count = 1;
        while bytes.next_if_eq(&byte).is_some() {
            count += 1;
        }
        if !matches!((byte, count), (b'.', 1) | (b'_', 1 | 2) | (b'-', _))
            || !bytes.peek().is_some_and(u8::is_ascii_alphanumeric)
        {
            return false;
        }
    }
    true
}

fn valid_repository_segment(value: &str) -> bool {
    value.chars().all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || matches!(character, '-' | '_' | '.')
    })
}

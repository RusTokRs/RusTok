//! Deployment-selected Vault Transit implementation of the settings cipher port.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Method, Url, header::HeaderValue};
use rustok_secrets::{ExposeSecret, SecretResolver};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    ArtifactSettingsRecoveryCipher, ArtifactSettingsRecoveryCipherContext,
    ArtifactSettingsRecoveryCiphertext, ArtifactSettingsRecoveryError, MAX_CIPHERTEXT_BYTES,
};
use crate::trust::{is_sha256_digest, sha256_digest};

const DOMAIN: &str = "rustok.artifact-settings-recovery.vault-transit";
const MAX_PLAINTEXT_BYTES: usize = (MAX_CIPHERTEXT_BYTES - 64) / 4 * 3;
const MAX_RESPONSE_BYTES: usize = MAX_CIPHERTEXT_BYTES + 4096;
const DEADLINE: Duration = Duration::from_secs(15);

type CipherResult<T> = Result<T, ArtifactSettingsRecoveryError>;

/// An exact deployment-owned Vault Transit key at the standard transit mount.
/// The resolver and its fixed lookup key are trusted host configuration, not
/// artifact settings or caller input. Each call resolves the current token
/// without using a process secret cache. No key material is exported.
pub struct VaultSettingsRecoveryCipher {
    client: Client,
    endpoint: Url,
    key: String,
    authority: String,
    token_resolver: Arc<dyn SecretResolver>,
    token_key: String,
}

#[derive(Deserialize)]
struct VaultResponse<T> {
    data: T,
}

#[derive(Deserialize)]
struct VaultKey {
    name: String,
    #[serde(rename = "type")]
    key_type: String,
    derived: bool,
    convergent_encryption: bool,
    exportable: bool,
    allow_plaintext_backup: bool,
    deletion_allowed: bool,
    latest_version: u32,
}

#[derive(Deserialize)]
struct VaultCiphertext {
    ciphertext: String,
    key_version: u32,
}

#[derive(Deserialize)]
struct VaultPlaintext {
    plaintext: String,
}

fn integrity() -> ArtifactSettingsRecoveryError {
    ArtifactSettingsRecoveryError::CiphertextIntegrity
}

impl VaultSettingsRecoveryCipher {
    /// Constructs a TLS-only adapter with an exclusive deployment CA bundle.
    /// The stable deployment id distinguishes independently provisioned key
    /// authorities even when both use the same hostname and key name.
    /// Vault must have a pre-provisioned, derived, non-exportable AES-256-GCM
    /// key with no convergent encryption, deletion or plaintext backup.
    pub fn new(
        endpoint: &str,
        ca_pem: &[u8],
        key: &str,
        deployment_id: Uuid,
        token_resolver: Arc<dyn SecretResolver>,
        token_key: String,
    ) -> CipherResult<Self> {
        let endpoint = Url::parse(endpoint).map_err(|_| integrity())?;
        if endpoint.scheme() != "https"
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.path() != "/"
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || deployment_id.is_nil()
            || !valid_key(key)
            || token_key.trim().is_empty()
        {
            return Err(integrity());
        }
        let certs = reqwest::Certificate::from_pem_bundle(ca_pem).map_err(|_| integrity())?;
        if certs.is_empty() {
            return Err(integrity());
        }
        let client = Client::builder()
            .tls_certs_only(certs)
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(DEADLINE)
            .timeout(DEADLINE)
            .build()
            .map_err(|_| integrity())?;
        let authority = sha256_digest(
            &serde_json::to_vec(&(DOMAIN, deployment_id, endpoint.as_str(), "transit", key))
                .map_err(|_| integrity())?,
        );
        Ok(Self {
            client,
            endpoint,
            key: key.to_owned(),
            authority,
            token_resolver,
            token_key,
        })
    }

    fn context(&self, context: &ArtifactSettingsRecoveryCipherContext) -> CipherResult<String> {
        if [
            context.tenant_id,
            context.recovery_point_id,
            context.data_owner_id,
            context.settings_instance_id,
        ]
        .iter()
        .any(Uuid::is_nil)
            || [
                &context.schema_digest,
                &context.descriptor_digest,
                &context.value_digest,
                &context.secret_handle_digest,
            ]
            .iter()
            .any(|digest| !is_sha256_digest(digest))
        {
            return Err(integrity());
        }
        // The context is derived-key input, not a plaintext tag. Every exact
        // identity field and the authority commitment affect the derived key.
        let bytes =
            serde_json::to_vec(&(DOMAIN, &self.authority, context)).map_err(|_| integrity())?;
        Ok(STANDARD.encode(bytes))
    }

    async fn token(&self) -> CipherResult<HeaderValue> {
        let token = tokio::time::timeout(DEADLINE, self.token_resolver.resolve(&self.token_key))
            .await
            .map_err(|_| integrity())?
            .map_err(|_| integrity())?;
        let value = token.expose_secret().trim();
        if value.is_empty() || value.len() > 8192 || value.bytes().any(|b| !b.is_ascii_graphic()) {
            return Err(integrity());
        }
        let mut header = HeaderValue::from_str(value).map_err(|_| integrity())?;
        header.set_sensitive(true);
        Ok(header)
    }

    async fn request<T: DeserializeOwned>(
        &self,
        token: &HeaderValue,
        method: Method,
        action: &str,
        body: Option<Value>,
    ) -> CipherResult<T> {
        let url = self
            .endpoint
            .join(&format!("v1/transit/{action}/{}", self.key))
            .map_err(|_| integrity())?;
        let mut request = self
            .client
            .request(method, url)
            .header("X-Vault-Token", token.clone());
        if let Some(body) = body {
            request = request.json(&body);
        }
        let mut response = request.send().await.map_err(|_| integrity())?;
        // Redirects, provider diagnostics and error bodies may contain sensitive
        // information. No raw provider errors are returned to the owner.
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
        {
            return Err(integrity());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| integrity())? {
            if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
                return Err(integrity());
            }
            bytes.extend_from_slice(&chunk);
        }
        let envelope: VaultResponse<T> = serde_json::from_slice(&bytes).map_err(|_| integrity())?;
        Ok(envelope.data)
    }

    async fn key_version(&self, token: &HeaderValue) -> CipherResult<u32> {
        let key: VaultKey = self.request(token, Method::GET, "keys", None).await?;
        if key.name != self.key
            || key.key_type != "aes256-gcm96"
            || !key.derived
            || key.convergent_encryption
            || key.exportable
            || key.allow_plaintext_backup
            || key.deletion_allowed
            || key.latest_version == 0
        {
            return Err(integrity());
        }
        Ok(key.latest_version)
    }

    fn version_label(&self, version: u32) -> String {
        format!("vault-transit:{}:v{version}", self.authority)
    }

    fn checked_ciphertext<'a>(
        &self,
        value: &'a ArtifactSettingsRecoveryCiphertext,
    ) -> CipherResult<(&'a str, u32)> {
        let raw = std::str::from_utf8(&value.bytes).map_err(|_| integrity())?;
        let version = ciphertext_version(raw)?;
        if value.key_version != self.version_label(version) {
            return Err(integrity());
        }
        Ok((raw, version))
    }

    fn validate_vault_result(
        &self,
        result: VaultCiphertext,
        minimum_version: u32,
    ) -> CipherResult<ArtifactSettingsRecoveryCiphertext> {
        let version = ciphertext_version(&result.ciphertext)?;
        if version < minimum_version || result.key_version != version {
            return Err(integrity());
        }
        Ok(ArtifactSettingsRecoveryCiphertext {
            key_version: self.version_label(version),
            bytes: result.ciphertext.into_bytes(),
        })
    }
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn ciphertext_version(raw: &str) -> CipherResult<u32> {
    if raw.len() > MAX_CIPHERTEXT_BYTES {
        return Err(integrity());
    }
    let (version, payload) = raw
        .strip_prefix("vault:v")
        .and_then(|raw| raw.split_once(':'))
        .ok_or_else(integrity)?;
    let parsed = version.parse::<u32>().map_err(|_| integrity())?;
    if parsed == 0 || parsed.to_string() != version {
        return Err(integrity());
    }
    let bytes = STANDARD.decode(payload).map_err(|_| integrity())?;
    // AES-GCM: at least a 96-bit nonce and a 128-bit authentication tag.
    if bytes.len() < 28 || STANDARD.encode(&bytes) != payload {
        return Err(integrity());
    }
    Ok(parsed)
}

#[async_trait]
impl ArtifactSettingsRecoveryCipher for VaultSettingsRecoveryCipher {
    async fn encrypt(
        &self,
        context: &ArtifactSettingsRecoveryCipherContext,
        canonical_settings: &[u8],
    ) -> CipherResult<ArtifactSettingsRecoveryCiphertext> {
        if canonical_settings.is_empty() || canonical_settings.len() > MAX_PLAINTEXT_BYTES {
            return Err(integrity());
        }
        let context = self.context(context)?;
        let token = self.token().await?;
        let latest = self.key_version(&token).await?;
        let result = self
            .request(
                &token,
                Method::POST,
                "encrypt",
                Some(json!({"context": context, "plaintext": STANDARD.encode(canonical_settings)})),
            )
            .await?;
        self.validate_vault_result(result, latest)
    }

    async fn decrypt(
        &self,
        context: &ArtifactSettingsRecoveryCipherContext,
        ciphertext: &ArtifactSettingsRecoveryCiphertext,
    ) -> CipherResult<Vec<u8>> {
        let context = self.context(context)?;
        let (ciphertext, version) = self.checked_ciphertext(ciphertext)?;
        let token = self.token().await?;
        if self.key_version(&token).await? < version {
            return Err(integrity());
        }
        let result: VaultPlaintext = self
            .request(
                &token,
                Method::POST,
                "decrypt",
                Some(json!({"context": context, "ciphertext": ciphertext})),
            )
            .await?;
        let plaintext = STANDARD.decode(result.plaintext).map_err(|_| integrity())?;
        if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_BYTES {
            return Err(integrity());
        }
        Ok(plaintext)
    }

    async fn rewrap(
        &self,
        context: &ArtifactSettingsRecoveryCipherContext,
        ciphertext: &ArtifactSettingsRecoveryCiphertext,
    ) -> CipherResult<ArtifactSettingsRecoveryCiphertext> {
        let context = self.context(context)?;
        let (ciphertext, previous_version) = self.checked_ciphertext(ciphertext)?;
        let token = self.token().await?;
        let latest = self.key_version(&token).await?;
        if latest < previous_version {
            return Err(integrity());
        }
        let result = self
            .request(
                &token,
                Method::POST,
                "rewrap",
                Some(json!({"context": context, "ciphertext": ciphertext})),
            )
            .await?;
        self.validate_vault_result(result, latest)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn example_context() -> ArtifactSettingsRecoveryCipherContext {
        ArtifactSettingsRecoveryCipherContext {
            tenant_id: Uuid::new_v4(),
            recovery_point_id: Uuid::new_v4(),
            data_owner_id: Uuid::new_v4(),
            settings_instance_id: Uuid::new_v4(),
            schema_digest: sha256_digest(b"schema"),
            descriptor_digest: sha256_digest(b"descriptor"),
            value_digest: sha256_digest(b"value"),
            secret_handle_digest: sha256_digest(b"handles"),
        }
    }

    #[test]
    fn provider_ciphertext_requires_canonical_version_and_gcm_payload() {
        let payload = STANDARD.encode([0u8; 28]);
        assert_eq!(ciphertext_version(&format!("vault:v12:{payload}")), Ok(12));
        for value in [
            format!("vault:v0:{payload}"),
            format!("vault:v01:{payload}"),
            format!("vault:v+1:{payload}"),
            format!("vault:v4294967296:{payload}"),
            "vault:v1:abc".into(),
            format!("vault:v1:{}", STANDARD.encode([0u8; 27])),
            format!("vault:v1:{payload}\n"),
            "a".repeat(MAX_CIPHERTEXT_BYTES + 1),
        ] {
            assert_eq!(ciphertext_version(&value), Err(integrity()));
        }
    }

    #[test]
    fn transit_key_name_is_one_bounded_path_segment() {
        assert!(valid_key("recovery_KEY-1"));
        for key in ["", ".", "..", "a/b", "a%2fb", "a?b", "a#b", "a b", "é"] {
            assert!(!valid_key(key));
        }
        assert!(!valid_key(&"a".repeat(129)));
    }

    /// Fixture inputs are written by the disposable local Vault runner, never
    /// sourced from an ordinary deployment.
    pub(in super::super) fn fixture_cipher(
        key: &str,
        token_file: &str,
    ) -> VaultSettingsRecoveryCipher {
        use rustok_secrets::MountedFileResolver;
        let root = std::path::PathBuf::from(std::env::var("RUSTOK_SETTINGS_KMS_FIXTURE").unwrap());
        let endpoint = std::fs::read_to_string(root.join("endpoint")).unwrap();
        let ca = std::fs::read(root.join("ca.pem")).unwrap();
        VaultSettingsRecoveryCipher::new(
            &endpoint,
            &ca,
            key,
            Uuid::from_u128(1),
            Arc::new(MountedFileResolver::new(root)),
            token_file.into(),
        )
        .unwrap()
    }

    pub(in super::super) async fn rotate_fixture_key(key: &str) {
        let cipher = fixture_cipher(key, "rotate-token");
        let token = cipher.token().await.unwrap();
        let url = cipher
            .endpoint
            .join(&format!("v1/transit/keys/{key}/rotate"))
            .unwrap();
        let result = cipher
            .client
            .post(url)
            .header("X-Vault-Token", token)
            .send()
            .await
            .unwrap();
        assert!(result.status().is_success());
    }

    #[tokio::test]
    #[ignore = "requires isolated TLS Vault Transit fixture"]
    async fn live_vault_cipher_exact_context_rotation_and_denials() {
        let cipher = fixture_cipher("cipher", "cipher-token");
        let context = example_context();
        let plaintext = b"{\"theme\":\"dark\"}";
        let original = cipher.encrypt(&context, plaintext).await.unwrap();
        assert_eq!(original.key_version, cipher.version_label(1));
        assert_ne!(original.bytes, plaintext);
        assert_eq!(
            cipher.decrypt(&context, &original).await.unwrap(),
            plaintext
        );
        assert_ne!(
            cipher.encrypt(&context, plaintext).await.unwrap().bytes,
            original.bytes
        );

        // Every associated-data field is independently security-relevant.
        let mut foreign = context.clone();
        foreign.tenant_id = Uuid::new_v4();
        let mut variants = vec![foreign];
        let mut foreign = context.clone();
        foreign.recovery_point_id = Uuid::new_v4();
        variants.push(foreign);
        let mut foreign = context.clone();
        foreign.data_owner_id = Uuid::new_v4();
        variants.push(foreign);
        let mut foreign = context.clone();
        foreign.settings_instance_id = Uuid::new_v4();
        variants.push(foreign);
        let mut foreign = context.clone();
        foreign.schema_digest = sha256_digest(b"other");
        variants.push(foreign);
        let mut foreign = context.clone();
        foreign.descriptor_digest = sha256_digest(b"other");
        variants.push(foreign);
        let mut foreign = context.clone();
        foreign.value_digest = sha256_digest(b"other");
        variants.push(foreign);
        let mut foreign = context.clone();
        foreign.secret_handle_digest = sha256_digest(b"other");
        variants.push(foreign);
        for foreign in variants {
            assert_eq!(cipher.decrypt(&foreign, &original).await, Err(integrity()));
            assert_eq!(cipher.rewrap(&foreign, &original).await, Err(integrity()));
        }

        let mut corrupted = original.clone();
        let index = "vault:v1:".len();
        corrupted.bytes[index] = if corrupted.bytes[index] == b'A' {
            b'B'
        } else {
            b'A'
        };
        assert_eq!(cipher.decrypt(&context, &corrupted).await, Err(integrity()));
        let mut relabeled = original.clone();
        relabeled.key_version = cipher.version_label(2);
        assert_eq!(cipher.decrypt(&context, &relabeled).await, Err(integrity()));
        let other = fixture_cipher("owner", "owner-token");
        assert_eq!(other.decrypt(&context, &original).await, Err(integrity()));
        // Changing only deployment authority cannot be bypassed by rewriting
        // the persisted key-version label, even on the same Vault key.
        let root = std::path::PathBuf::from(std::env::var("RUSTOK_SETTINGS_KMS_FIXTURE").unwrap());
        let ca = std::fs::read(root.join("ca.pem")).unwrap();
        let other_deployment = VaultSettingsRecoveryCipher::new(
            cipher.endpoint.as_str(),
            &ca,
            "cipher",
            Uuid::from_u128(2),
            cipher.token_resolver.clone(),
            "cipher-token".into(),
        )
        .unwrap();
        relabeled.key_version = other_deployment.version_label(1);
        assert_eq!(
            other_deployment.decrypt(&context, &relabeled).await,
            Err(integrity())
        );

        for endpoint in [
            "http://localhost",
            "https://user@localhost",
            "https://localhost/other",
            "https://localhost?query=x",
            "https://localhost/#fragment",
        ] {
            assert!(
                VaultSettingsRecoveryCipher::new(
                    endpoint,
                    &ca,
                    "cipher",
                    Uuid::from_u128(1),
                    cipher.token_resolver.clone(),
                    "cipher-token".into(),
                )
                .is_err()
            );
        }
        assert!(
            VaultSettingsRecoveryCipher::new(
                cipher.endpoint.as_str(),
                b"no valid CA",
                "cipher",
                Uuid::from_u128(1),
                cipher.token_resolver.clone(),
                "cipher-token".into(),
            )
            .is_err()
        );
        assert_eq!(
            cipher
                .encrypt(&context, &vec![0; MAX_PLAINTEXT_BYTES + 1])
                .await,
            Err(integrity())
        );

        let denied = fixture_cipher("cipher", "denied-token");
        assert_eq!(denied.decrypt(&context, &original).await, Err(integrity()));
        assert_eq!(denied.encrypt(&context, plaintext).await, Err(integrity()));
        // The exact same already-used adapter must observe a mounted token
        // change, not keep authorization through a stale secret cache.
        let token_path = root.join("cipher-token");
        let saved_token = std::fs::read(&token_path).unwrap();
        std::fs::write(
            &token_path,
            std::fs::read(root.join("denied-token")).unwrap(),
        )
        .unwrap();
        assert_eq!(cipher.decrypt(&context, &original).await, Err(integrity()));
        std::fs::write(&token_path, saved_token).unwrap();
        assert_eq!(
            cipher.decrypt(&context, &original).await.unwrap(),
            plaintext
        );

        let insecure = fixture_cipher("nonderived", "nonderived-token");
        assert_eq!(
            insecure.encrypt(&context, plaintext).await,
            Err(integrity())
        );

        rotate_fixture_key("cipher").await;
        assert_eq!(
            cipher.decrypt(&context, &original).await.unwrap(),
            plaintext
        );
        let updated = cipher.rewrap(&context, &original).await.unwrap();
        assert_eq!(updated.key_version, cipher.version_label(2));
        assert_eq!(cipher.decrypt(&context, &updated).await.unwrap(), plaintext);
        assert_eq!(
            cipher
                .encrypt(&context, plaintext)
                .await
                .unwrap()
                .key_version,
            updated.key_version
        );
        assert_eq!(
            cipher.decrypt(&context, &original).await.unwrap(),
            plaintext
        );
    }
}

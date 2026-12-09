use std::{collections::BTreeMap, sync::Arc};

use aes_gcm::{
    Aes256Gcm, KeyInit,
    aead::{Aead, Generate, Nonce, Payload},
};
use hmac::{Hmac, Mac};
use rustok_api::HostRuntimeContext;
use rustok_secrets::{
    EnvResolver, ExposeSecret, SecretAccessPolicy, SecretRef, SecretResolverRegistry,
};
use serde::Deserialize;
use sha2::Sha256;
use uuid::Uuid;

use crate::{dto::label, error::DigitalKeyError};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keyring {
    active: String,
    encryption: BTreeMap<String, SecretRef>,
    fingerprint: SecretRef,
}

#[derive(Clone)]
pub(crate) struct Crypto {
    config: Arc<Keyring>,
    registry: SecretResolverRegistry,
}

pub(crate) struct Sealed {
    pub key_id: String,
    pub nonce: String,
    pub ciphertext: String,
}

impl Crypto {
    pub fn from_host(runtime: &HostRuntimeContext) -> Result<Option<Self>, DigitalKeyError> {
        let config = match std::env::var("RUSTOK_DIGITAL_KEY_KEYRING") {
            Ok(raw) => {
                serde_json::from_str::<Keyring>(&raw).map_err(|_| DigitalKeyError::Crypto)?
            }
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(_) => return Err(DigitalKeyError::Crypto),
        };
        if !config.encryption.contains_key(&config.active)
            || config.encryption.len() > 16
            || !config.encryption.keys().all(|id| label(id))
            || config
                .encryption
                .values()
                .any(|reference| reference == &config.fingerprint)
        {
            return Err(DigitalKeyError::Crypto);
        }
        let registry = match runtime.shared_get::<SecretResolverRegistry>() {
            Some(registry) => registry,
            None => {
                let references = config.encryption.values().chain([&config.fingerprint]);
                let keys = references
                    .map(|reference| {
                        if reference.resolver != "env" || !label(&reference.key) {
                            return Err(DigitalKeyError::Crypto);
                        }
                        Ok(reference.key.clone())
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                SecretResolverRegistry::builder()
                    .resolver("env", EnvResolver, SecretAccessPolicy::Exact(keys))
                    .build()
            }
        };
        Ok(Some(Self {
            config: Arc::new(config),
            registry,
        }))
    }

    async fn secret(
        &self,
        tenant: Uuid,
        reference: &SecretRef,
    ) -> Result<[u8; 32], DigitalKeyError> {
        let secret = self
            .registry
            .resolve_for_tenant(tenant, reference)
            .await
            .map_err(|_| DigitalKeyError::Crypto)?;
        let mut key = [0; 32];
        hex::decode_to_slice(secret.expose_secret(), &mut key)
            .map_err(|_| DigitalKeyError::Crypto)?;
        Ok(key)
    }

    pub async fn fingerprint_key(&self, tenant: Uuid) -> Result<[u8; 32], DigitalKeyError> {
        self.secret(tenant, &self.config.fingerprint).await
    }

    pub async fn active_cipher(&self, tenant: Uuid) -> Result<(&str, Aes256Gcm), DigitalKeyError> {
        Ok((
            &self.config.active,
            self.cipher(tenant, &self.config.active).await?,
        ))
    }

    async fn cipher(&self, tenant: Uuid, key_id: &str) -> Result<Aes256Gcm, DigitalKeyError> {
        let reference = self
            .config
            .encryption
            .get(key_id)
            .ok_or(DigitalKeyError::Crypto)?;
        let key = self.secret(tenant, reference).await?;
        Ok(Aes256Gcm::new((&key).into()))
    }

    pub async fn open(
        &self,
        tenant: Uuid,
        id: Uuid,
        batch: Uuid,
        key: Sealed,
    ) -> Result<String, DigitalKeyError> {
        let cipher = self.cipher(tenant, &key.key_id).await?;
        let mut nonce = [0; 12];
        hex::decode_to_slice(key.nonce, &mut nonce).map_err(|_| DigitalKeyError::Crypto)?;
        let ciphertext = hex::decode(key.ciphertext).map_err(|_| DigitalKeyError::Crypto)?;
        let aad = aad(tenant, id, batch, &key.key_id);
        let plaintext = cipher
            .decrypt(
                (&nonce).into(),
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| DigitalKeyError::Crypto)?;
        String::from_utf8(plaintext).map_err(|_| DigitalKeyError::Crypto)
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        struct TestResolver;
        #[async_trait::async_trait]
        impl rustok_secrets::SecretResolver for TestResolver {
            async fn resolve(
                &self,
                key: &str,
            ) -> Result<rustok_secrets::SecretString, rustok_secrets::SecretError> {
                let domain = if key == "fingerprint" { 0x11 } else { 0x22 };
                Ok(hex::encode([domain; 32]).into())
            }
        }
        let reference = |key: &str| SecretRef {
            resolver: "test".into(),
            key: key.into(),
        };
        Self {
            config: Arc::new(Keyring {
                active: "current".into(),
                encryption: BTreeMap::from([("current".into(), reference("encryption"))]),
                fingerprint: reference("fingerprint"),
            }),
            registry: SecretResolverRegistry::builder()
                .resolver(
                    "test",
                    TestResolver,
                    SecretAccessPolicy::Exact(vec!["fingerprint".into(), "encryption".into()]),
                )
                .build(),
        }
    }
}

pub(crate) fn seal(
    cipher: &Aes256Gcm,
    key_id: &str,
    tenant: Uuid,
    id: Uuid,
    batch: Uuid,
    plaintext: &str,
) -> Result<Sealed, DigitalKeyError> {
    let nonce = Nonce::<Aes256Gcm>::try_generate().map_err(|_| DigitalKeyError::Crypto)?;
    let aad = aad(tenant, id, batch, key_id);
    let ciphertext = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: plaintext.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| DigitalKeyError::Crypto)?;
    Ok(Sealed {
        key_id: key_id.into(),
        nonce: hex::encode(nonce),
        ciphertext: hex::encode(ciphertext),
    })
}

pub(crate) fn fingerprint(
    key: &[u8; 32],
    tenant: Uuid,
    domain: &[u8],
    value: &[u8],
) -> Result<String, DigitalKeyError> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).map_err(|_| DigitalKeyError::Crypto)?;
    mac.update(domain);
    mac.update(tenant.as_bytes());
    mac.update(value);
    Ok(hex::encode(mac.finalize().into_bytes()))
}

fn aad(tenant: Uuid, id: Uuid, batch: Uuid, key_id: &str) -> String {
    format!("digital_key:{tenant}:{id}:{batch}:{key_id}")
}

//! Auth-owned test composition of the public key-material fixture.
//! Included only by Auth and its host adapter tests. The production document
//! builder remains the authority; this fixture does not validate configuration.

use rustok_test_utils::jwt::{KeyGenerationError, RsaKeyPairFixture as KeyMaterial};
use serde_json::{Value, json};

/// Adds the Auth document's ring encoding to fresh, owner-neutral RSA material.
pub(crate) struct RsaKeyPairFixture(KeyMaterial);

impl RsaKeyPairFixture {
    pub(crate) fn generate() -> Result<Self, KeyGenerationError> {
        KeyMaterial::generate().map(Self)
    }

    pub(crate) fn private_pem(&self) -> &str {
        self.0.private_pem()
    }

    pub(crate) fn public_pem(&self) -> &str {
        self.0.public_pem()
    }

    pub(crate) fn ring(&self, kid: &str) -> Value {
        json!({
            "keyring": {"active_kid": kid},
            "rsa_private_key_pem": self.private_pem(),
            "rsa_public_key_pem": self.public_pem(),
        })
    }
}

/// One isolated Auth store's four independent RSA signing pairs.
pub(crate) struct JwtKeyringFixture {
    pub(crate) access: RsaKeyPairFixture,
    pub(crate) password_reset: RsaKeyPairFixture,
    pub(crate) email_verification: RsaKeyPairFixture,
    pub(crate) invite: RsaKeyPairFixture,
}

impl JwtKeyringFixture {
    pub(crate) fn generate() -> Result<Self, KeyGenerationError> {
        Ok(Self {
            access: RsaKeyPairFixture::generate()?,
            password_reset: RsaKeyPairFixture::generate()?,
            email_verification: RsaKeyPairFixture::generate()?,
            invite: RsaKeyPairFixture::generate()?,
        })
    }

    pub(crate) fn document(&self, generation: u64) -> Value {
        self.document_with_access(generation, "access", &self.access, None)
    }

    /// Replace only the Auth access ring, retaining independent other identities.
    pub(crate) fn document_with_access(
        &self,
        generation: u64,
        kid: &str,
        pair: &RsaKeyPairFixture,
        history: Option<(&str, &RsaKeyPairFixture, i64)>,
    ) -> Value {
        let mut access = pair.ring(kid);
        if let Some((kid, pair, until)) = history {
            access["keyring"]["verification_keys"] = json!([{
                "kid": kid, "material": pair.public_pem(), "verify_until": until,
            }]);
        }
        json!({
            "generation": generation,
            "access": access,
            "password_reset": self.password_reset.ring("password-reset"),
            "email_verification": self.email_verification.ring("email-verification"),
            "invite": self.invite.ring("invite"),
        })
    }
}

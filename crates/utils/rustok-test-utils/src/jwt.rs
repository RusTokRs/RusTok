//! Explicit in-memory RSA key material for caller-defined test fixtures.
//! Consumers choose purpose identities, rotation rules and document formats.
//! No production consumer, persistent fixture or implicit signing fallback.

use aws_lc_rs::{
    encoding::{AsDer, Pkcs8V1Der, PublicKeyX509Der},
    rsa::{KeyPair, KeySize},
    signature::KeyPair as _,
};
use std::fmt;

/// RSA fixture generation failed without exposing key material or backend details.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyGenerationError;

impl fmt::Display for KeyGenerationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("failed to generate isolated RSA fixture material")
    }
}

impl std::error::Error for KeyGenerationError {}

/// A fresh RSA pair for a single test purpose or rotation candidate.
/// Deliberately not Debug: private key material must not appear in logs.
pub struct RsaKeyPairFixture {
    private_pem: String,
    public_pem: String,
}

impl RsaKeyPairFixture {
    pub fn generate() -> Result<Self, KeyGenerationError> {
        let pair = KeyPair::generate(KeySize::Rsa2048).map_err(|_| KeyGenerationError)?;
        let private = AsDer::<Pkcs8V1Der>::as_der(&pair).map_err(|_| KeyGenerationError)?;
        let public =
            AsDer::<PublicKeyX509Der>::as_der(pair.public_key()).map_err(|_| KeyGenerationError)?;
        Ok(Self {
            private_pem: pem::encode(&pem::Pem::new("PRIVATE KEY", private.as_ref())),
            public_pem: pem::encode(&pem::Pem::new("PUBLIC KEY", public.as_ref())),
        })
    }

    /// Test-only access to the private encoding for negative key admission
    /// and explicit environment-source fixtures. Never log this value.
    pub fn private_pem(&self) -> &str {
        &self.private_pem
    }

    pub fn public_pem(&self) -> &str {
        &self.public_pem
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn independent_rsa_key_pairs_are_fresh_and_pem_encoded() {
        let pairs: Vec<_> = (0..4)
            .map(|_| RsaKeyPairFixture::generate().unwrap())
            .collect();
        assert_eq!(
            pairs
                .iter()
                .map(RsaKeyPairFixture::public_pem)
                .collect::<HashSet<_>>()
                .len(),
            4
        );
        for pair in &pairs {
            assert!(pair.public_pem().starts_with("-----BEGIN PUBLIC KEY-----"));
            assert!(
                pair.private_pem()
                    .starts_with("-----BEGIN PRIVATE KEY-----")
            );
        }
    }
}

//! Deployment-owned JWT key selection. Only the active key can sign.
use std::collections::{BTreeMap, HashMap, HashSet};

use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, crypto::aws_lc::DEFAULT_PROVIDER};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::{JwtKeyInputs, mac_root_is_valid, validate_jwt_key_pair};
use crate::error::{AuthError, Result};
use crate::jwt_fence::{KeyMetadata, RingMetadata};

const MAX_VERIFICATION_KEYS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum JwtSigningAlgorithm {
    #[default]
    Rs256,
    Es256,
}

impl JwtSigningAlgorithm {
    pub(crate) const ALL: [Self; 2] = [Self::Rs256, Self::Es256];
    pub(crate) fn jose(self) -> Algorithm {
        match self {
            Self::Rs256 => Algorithm::RS256,
            Self::Es256 => Algorithm::ES256,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Rs256 => "RS256",
            Self::Es256 => "ES256",
        }
    }

    pub(crate) fn permitted_for(self, purpose: JwtPurpose) -> bool {
        self == Self::Rs256 || purpose == JwtPurpose::Access
    }

    fn prepare_public(self, pem: &str) -> Result<DecodingKey> {
        match self {
            Self::Rs256 => verification_key(pem),
            Self::Es256 => es256_verification_key(pem),
        }
    }

    fn prepare_private(self, pem: &str, public_pem: &str) -> Result<EncodingKey> {
        match self {
            Self::Rs256 => rsa_signing_key(pem, public_pem),
            Self::Es256 if pem.trim().starts_with("-----BEGIN PRIVATE KEY-----") => {
                EncodingKey::from_ec_pem(pem.trim().as_bytes()).map_err(|_| invalid_config())
            }
            Self::Es256 => Err(invalid_config()),
        }
    }

    fn identities(self, key: &DecodingKey) -> Result<([u8; 32], [u8; 32])> {
        match self {
            Self::Rs256 => Ok((rsa_identity(key)?, rsa_verification_identity(key)?)),
            Self::Es256 => {
                let point = key.try_get_as_bytes().map_err(|_| invalid_config())?;
                // This binding is to the P-256 point, not to the PEM text or
                // the selected JWT algorithm name.
                let mut digest = Sha256::new();
                digest.update(b"EC-P256");
                digest.update(point);
                let identity = digest.finalize().into();
                Ok((identity, identity))
            }
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JwtKeyring {
    active_kid: String,
    #[serde(default)]
    verification_keys: Vec<VerificationKey>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct VerificationKey {
    kid: String,
    material: String,
    verify_until: i64,
    #[serde(default)]
    algorithm: JwtSigningAlgorithm,
}

impl std::fmt::Debug for JwtKeyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JwtKeyring")
            .field("verification_key_count", &self.verification_keys.len())
            .finish_non_exhaustive()
    }
}

pub(crate) fn invalid_config() -> AuthError {
    AuthError::Internal("Invalid JWT keyring configuration".to_string())
}

pub(crate) fn valid_kid(kid: &str) -> bool {
    !kid.is_empty()
        && kid.len() <= 64
        && kid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl JwtKeyring {
    pub(crate) fn validate(&self, active_material: &str) -> Result<()> {
        if !valid_kid(&self.active_kid) || self.verification_keys.len() > MAX_VERIFICATION_KEYS {
            return Err(invalid_config());
        }
        for (index, key) in self.verification_keys.iter().enumerate() {
            if !valid_kid(&key.kid)
                || key.kid == self.active_kid
                || key.verify_until <= 0
                || key.material == active_material
                || self.verification_keys[..index]
                    .iter()
                    .any(|other| other.kid == key.kid || other.material == key.material)
            {
                return Err(invalid_config());
            }
        }
        Ok(())
    }
}

/// Token purpose is selected by the trusted caller, never from unverified claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JwtPurpose {
    Access,
    PasswordReset,
    EmailVerification,
    Invite,
}

impl JwtPurpose {
    pub(crate) const ALL: [Self; 4] = [
        Self::Access,
        Self::PasswordReset,
        Self::EmailVerification,
        Self::Invite,
    ];

    pub(crate) fn typ(self) -> &'static str {
        match self {
            Self::Access => "JWT",
            Self::PasswordReset => "rustok-reset+jwt",
            Self::EmailVerification => "rustok-email-verification+jwt",
            Self::Invite => "rustok-invite+jwt",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SpecialJwtKeyring {
    pub(crate) keyring: JwtKeyring,
    pub(crate) rsa_private_key_pem: String,
    pub(crate) rsa_public_key_pem: String,
}

/// Independent internal-link signing configuration.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialJwtKeyrings {
    pub(crate) password_reset: SpecialJwtKeyring,
    pub(crate) email_verification: SpecialJwtKeyring,
    pub(crate) invite: SpecialJwtKeyring,
}

impl std::fmt::Debug for SpecialJwtKeyrings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpecialJwtKeyrings")
            .field("password_reset", &self.password_reset.keyring)
            .field("email_verification", &self.email_verification.keyring)
            .field("invite", &self.invite.keyring)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum AccessJwtKeyring {
    Rsa(SpecialJwtKeyring),
    Bound(KeyringInput),
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KeyringInput {
    keyring: JwtKeyring,
    algorithm: JwtSigningAlgorithm,
    private_key_pem: String,
    public_key_pem: String,
}

impl AccessJwtKeyring {
    pub(crate) fn into_input(self) -> KeyringInput {
        match self {
            Self::Rsa(rsa) => KeyringInput {
                keyring: rsa.keyring,
                algorithm: JwtSigningAlgorithm::Rs256,
                private_key_pem: rsa.rsa_private_key_pem,
                public_key_pem: rsa.rsa_public_key_pem,
            },
            Self::Bound(input) => input,
        }
    }
}

struct PurposeKeyringRef<'a> {
    ring: &'a JwtKeyring,
    algorithm: JwtSigningAlgorithm,
    private_pem: &'a str,
    public_pem: &'a str,
}

impl<'a> PurposeKeyringRef<'a> {
    fn for_inputs(inputs: &'a JwtKeyInputs, purpose: JwtPurpose) -> Self {
        let special = match purpose {
            JwtPurpose::Access => {
                let input = &inputs.access;
                return Self {
                    ring: &input.keyring,
                    algorithm: input.algorithm,
                    private_pem: &input.private_key_pem,
                    public_pem: &input.public_key_pem,
                };
            }
            JwtPurpose::PasswordReset => &inputs.special_jwt_keyrings.password_reset,
            JwtPurpose::EmailVerification => &inputs.special_jwt_keyrings.email_verification,
            JwtPurpose::Invite => &inputs.special_jwt_keyrings.invite,
        };
        Self {
            ring: &special.keyring,
            algorithm: JwtSigningAlgorithm::Rs256,
            private_pem: &special.rsa_private_key_pem,
            public_pem: &special.rsa_public_key_pem,
        }
    }
}

/// Compare canonical RSA moduli, not PEM/DER representations. Reusing a modulus
/// with a different exponent is also unsafe.
fn rsa_identity(key: &DecodingKey) -> Result<[u8; 32]> {
    let (modulus, _) = rsa_public_components(key)?;
    let mut digest = Sha256::new();
    digest.update(b"RS256");
    digest.update(modulus);
    let mut identity = [0_u8; 32];
    identity.copy_from_slice(&digest.finalize());
    Ok(identity)
}

/// Exact verification identity is stricter than the RSA modulus reuse identity.
fn rsa_verification_identity(key: &DecodingKey) -> Result<[u8; 32]> {
    let (modulus, exponent) = rsa_public_components(key)?;
    let mut digest = Sha256::new();
    digest.update(b"RS256-verification");
    digest.update((modulus.len() as u64).to_be_bytes());
    digest.update(modulus);
    digest.update((exponent.len() as u64).to_be_bytes());
    digest.update(exponent);
    let mut identity = [0_u8; 32];
    identity.copy_from_slice(&digest.finalize());
    Ok(identity)
}

/// Prepared key material never changes. History contains decoding keys only.
/// The active signer and its verification key are constructed together.
pub(crate) struct ValidatedJwtKeyring {
    active_kid: String,
    signing_key: EncodingKey,
    active_verification_key: DecodingKey,
    active_algorithm: JwtSigningAlgorithm,
    active_identity: [u8; 32],
    active_verification_identity: [u8; 32],
    history: HashMap<String, PreparedVerificationKey>,
}

struct PreparedVerificationKey {
    key: DecodingKey,
    algorithm: JwtSigningAlgorithm,
    identity: [u8; 32],
    verification_identity: [u8; 32],
    verify_until: i64,
}

impl ValidatedJwtKeyring {
    pub(crate) fn active_kid(&self) -> &str {
        &self.active_kid
    }

    pub(crate) fn signing_key(&self) -> &EncodingKey {
        &self.signing_key
    }

    pub(crate) fn signing_algorithm(&self) -> JwtSigningAlgorithm {
        self.active_algorithm
    }

    pub(crate) fn verification_history(
        &self,
        now: i64,
    ) -> impl Iterator<Item = (&str, JwtSigningAlgorithm, i64)> {
        self.history.iter().filter_map(move |(kid, key)| {
            (now < key.verify_until).then_some((kid.as_str(), key.algorithm, key.verify_until))
        })
    }

    /// Exact ID lookup; retirement remains a live clock check, never cached.
    pub(crate) fn select(
        &self,
        kid: &str,
        now: i64,
    ) -> Option<(&DecodingKey, JwtSigningAlgorithm, Option<i64>)> {
        if !valid_kid(kid) {
            return None;
        }
        if kid == self.active_kid {
            return Some((&self.active_verification_key, self.active_algorithm, None));
        }
        let previous = self.history.get(kid)?;
        let cutoff = previous.verify_until;
        (now < cutoff).then_some((&previous.key, previous.algorithm, Some(cutoff)))
    }

    fn prepare(
        inputs: &JwtKeyInputs,
        purpose: JwtPurpose,
        identities: &mut HashSet<[u8; 32]>,
    ) -> Result<Self> {
        let selected = PurposeKeyringRef::for_inputs(inputs, purpose);
        let active_algorithm = selected.algorithm;
        if !active_algorithm.permitted_for(purpose) {
            return Err(invalid_config());
        }
        selected.ring.validate(selected.public_pem)?;
        let active_verification_key = active_algorithm.prepare_public(selected.public_pem)?;
        let (active_identity, active_verification_identity) =
            active_algorithm.identities(&active_verification_key)?;
        if !identities.insert(active_identity) {
            return Err(invalid_config());
        }
        let signing_key =
            active_algorithm.prepare_private(selected.private_pem, selected.public_pem)?;
        validate_jwt_key_pair(active_algorithm, &signing_key, &active_verification_key)?;
        let mut history = HashMap::with_capacity(selected.ring.verification_keys.len());
        for previous in &selected.ring.verification_keys {
            if !previous.algorithm.permitted_for(purpose) {
                return Err(invalid_config());
            }
            let key = previous.algorithm.prepare_public(&previous.material)?;
            let (identity, verification_identity) = previous.algorithm.identities(&key)?;
            if !identities.insert(identity) {
                return Err(invalid_config());
            }
            if history
                .insert(
                    previous.kid.clone(),
                    PreparedVerificationKey {
                        key,
                        algorithm: previous.algorithm,
                        identity,
                        verification_identity,
                        verify_until: previous.verify_until,
                    },
                )
                .is_some()
            {
                return Err(invalid_config());
            }
        }
        Ok(Self {
            active_kid: selected.ring.active_kid.clone(),
            signing_key,
            active_verification_key,
            active_algorithm,
            active_identity,
            active_verification_identity,
            history,
        })
    }
}

/// All purposes are validated atomically before any purpose can be used.
/// There is no public constructor for an individual prepared ring.
pub(crate) struct ValidatedJwtKeyrings {
    access: ValidatedJwtKeyring,
    password_reset: ValidatedJwtKeyring,
    email_verification: ValidatedJwtKeyring,
    invite: ValidatedJwtKeyring,
}

impl ValidatedJwtKeyrings {
    pub(crate) fn prepare(inputs: &JwtKeyInputs, mac_root: &str) -> Result<Self> {
        if !mac_root_is_valid(mac_root) {
            return Err(invalid_config());
        }
        let mut identities = HashSet::new();
        let mut prepare = |purpose| ValidatedJwtKeyring::prepare(inputs, purpose, &mut identities);
        Ok(Self {
            access: prepare(JwtPurpose::Access)?,
            password_reset: prepare(JwtPurpose::PasswordReset)?,
            email_verification: prepare(JwtPurpose::EmailVerification)?,
            invite: prepare(JwtPurpose::Invite)?,
        })
    }

    /// Expose only canonical metadata with keyed identities to durable admission.
    pub(crate) fn fence_snapshot(
        &self,
        fingerprint: impl Fn(&[u8; 32]) -> Result<String>,
    ) -> Result<crate::jwt_fence::Snapshot> {
        let mut result = BTreeMap::new();
        for purpose in JwtPurpose::ALL {
            let ring = self.for_purpose(purpose);
            let mut keys = BTreeMap::new();
            keys.insert(
                ring.active_kid.clone(),
                KeyMetadata {
                    identity: fingerprint(&ring.active_identity)?,
                    verification_identity: fingerprint(&ring.active_verification_identity)?,
                    verify_until: None,
                    algorithm: ring.active_algorithm.as_str().to_string(),
                },
            );
            for (kid, history) in &ring.history {
                keys.insert(
                    kid.clone(),
                    KeyMetadata {
                        identity: fingerprint(&history.identity)?,
                        verification_identity: fingerprint(&history.verification_identity)?,
                        verify_until: Some(history.verify_until),
                        algorithm: history.algorithm.as_str().to_string(),
                    },
                );
            }
            result.insert(
                purpose.typ().to_string(),
                RingMetadata {
                    algorithm: ring.active_algorithm.as_str().to_string(),
                    keys,
                },
            );
        }
        Ok(result)
    }

    pub(crate) fn for_purpose(&self, purpose: JwtPurpose) -> &ValidatedJwtKeyring {
        match purpose {
            JwtPurpose::Access => &self.access,
            JwtPurpose::PasswordReset => &self.password_reset,
            JwtPurpose::EmailVerification => &self.email_verification,
            JwtPurpose::Invite => &self.invite,
        }
    }
}

/// Use the same crypto backend as the JWT verifier; no local ASN.1 parser.
/// AWS-LC returns the unsigned big-endian RSA components.
fn rsa_public_components(key: &DecodingKey) -> Result<(Vec<u8>, Vec<u8>)> {
    let der = key.try_get_as_bytes().map_err(|_| invalid_config())?;
    let (modulus, exponent) = (DEFAULT_PROVIDER
        .key_utils
        .rsa_pub_components_from_public_key)(der)
    .map_err(|_| invalid_config())?;
    let first = modulus.first().copied().ok_or_else(invalid_config)?;
    let bits = modulus
        .len()
        .saturating_mul(8)
        .saturating_sub(first.leading_zeros() as usize);
    if first == 0 || bits < 2048 || exponent.is_empty() {
        return Err(invalid_config());
    }
    Ok((modulus, exponent))
}

/// Verify the private key belongs to the exact public key selected for
/// isolation, including configurations constructed without the startup builder.
pub(crate) fn rsa_signing_key(private_pem: &str, public_pem: &str) -> Result<EncodingKey> {
    let pem = private_pem.trim();
    if !(pem.starts_with("-----BEGIN PRIVATE KEY-----")
        || pem.starts_with("-----BEGIN RSA PRIVATE KEY-----"))
    {
        return Err(invalid_config());
    }
    let encoding = EncodingKey::from_rsa_pem(pem.as_bytes()).map_err(|_| invalid_config())?;
    let decoding = verification_key(public_pem)?;
    let public = rsa_public_components(&decoding)?;
    let from_private = (DEFAULT_PROVIDER
        .key_utils
        .rsa_pub_components_from_private_key)(encoding.as_bytes())
    .map_err(|_| invalid_config())?;
    if from_private != public {
        return Err(invalid_config());
    }
    Ok(encoding)
}

pub(crate) fn verification_key(material: &str) -> Result<DecodingKey> {
    let pem = material.trim();
    if !(pem.starts_with("-----BEGIN PUBLIC KEY-----")
        || pem.starts_with("-----BEGIN RSA PUBLIC KEY-----")
        || pem.starts_with("-----BEGIN CERTIFICATE-----"))
        || pem.contains("PRIVATE KEY-----")
    {
        return Err(invalid_config());
    }
    let key = DecodingKey::from_rsa_pem(pem.as_bytes()).map_err(|_| invalid_config())?;
    rsa_public_components(&key)?;
    Ok(key)
}

fn es256_verification_key(material: &str) -> Result<DecodingKey> {
    let pem = material.trim();
    if !pem.starts_with("-----BEGIN PUBLIC KEY-----") || pem.contains("PRIVATE KEY-----") {
        return Err(invalid_config());
    }
    let object = pem::parse(pem).map_err(|_| invalid_config())?;
    if object.tag() != "PUBLIC KEY" {
        return Err(invalid_config());
    }
    let key = DecodingKey::from_ec_pem(pem.as_bytes()).map_err(|_| invalid_config())?;
    let point = key.try_get_as_bytes().map_err(|_| invalid_config())?;
    // Require canonical uncompressed points. Parse the full SPKI as well
    // so the curve declared in DER and the point are both checked.
    if point.len() != 65 || point.first() != Some(&4) {
        return Err(invalid_config());
    }
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, object.contents())
        .parse()
        .map_err(|_| invalid_config())?;
    Ok(key)
}

#[cfg(test)]
pub(crate) fn es256_test_access(kid: &str) -> serde_json::Value {
    use aws_lc_rs::{
        encoding::{AsDer, PublicKeyX509Der},
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let private = EcdsaKeyPair::generate_pkcs8(algorithm, &SystemRandom::new()).unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(algorithm, private.as_ref()).unwrap();
    let public: PublicKeyX509Der<'_> = pair.public_key().as_der().unwrap();
    let pem = |label: &str, der: &[u8]| {
        format!(
            "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
            STANDARD.encode(der)
        )
    };
    serde_json::json!({
        "algorithm": "ES256",
        "keyring": { "active_kid": kid },
        "private_key_pem": pem("PRIVATE KEY", private.as_ref()),
        "public_key_pem": pem("PUBLIC KEY", public.as_ref()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_cutoff_is_exclusive() {
        let fixture = rustok_test_utils::jwt::JwtKeyringFixture::generate().unwrap();
        let old = rustok_test_utils::jwt::RsaKeyPairFixture::generate().unwrap();
        let doc =
            fixture.document_with_access(1, "next", &fixture.access, Some(("old", &old, 200)));
        let config = crate::build_auth_config_from_document(
            "root-test-material-with-at-least-32-bytes".into(),
            900,
            Default::default(),
            doc.to_string().as_bytes(),
        )
        .unwrap()
        .1;
        let ring = config
            .prepared_jwt()
            .unwrap()
            .for_purpose(JwtPurpose::Access);
        assert_eq!(
            ring.select("old", 199).map(|(_, _, cutoff)| cutoff),
            Some(Some(200))
        );
        assert!(ring.select("old", 200).is_none());
        assert!(ring.select("", 149).is_none());
        assert!(ring.select("unknown", 149).is_none());
        assert_eq!(
            ring.select("next", 200).map(|(_, _, cutoff)| cutoff),
            Some(None)
        );
    }

    #[test]
    fn rsa_identity_uses_canonical_modulus_not_pem_formatting() {
        let pair = rustok_test_utils::jwt::RsaKeyPairFixture::generate().unwrap();
        let padded = format!(" \n{}\n", pair.public_pem());
        assert_eq!(
            rsa_identity(&verification_key(pair.public_pem()).unwrap()).unwrap(),
            rsa_identity(&verification_key(&padded).unwrap()).unwrap()
        );
    }

    #[test]
    fn symmetric_material_is_never_a_verification_key() {
        assert!(verification_key("not-an-rsa-public-key-and-not-a-jwt-secret").is_err());
    }
}

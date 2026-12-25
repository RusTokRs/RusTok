// The independent owner chooses its own claims, algorithm and key usage.
// The SDK only generates fresh RSA material.
use jsonwebtoken::{
    Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode, errors::ErrorKind,
};
use rustok_test_utils::jwt::RsaKeyPairFixture;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ObservationClaims {
    observation_id: u64,
    purpose: String,
    exp: u64,
}

#[test]
fn independent_consumer_signs_and_verifies_with_matching_key_only() {
    let signing = RsaKeyPairFixture::generate().unwrap();
    let other = RsaKeyPairFixture::generate().unwrap();
    let claims = ObservationClaims {
        observation_id: 42,
        purpose: "observation-export".into(),
        // A fixture-only expiry far in the future; no wall-clock sleeps or
        // assertions about production Auth token lifetime.
        exp: 4_102_444_800,
    };
    let token = encode(
        &Header::new(Algorithm::RS256),
        &claims,
        &EncodingKey::from_rsa_pem(signing.private_pem().as_bytes()).unwrap(),
    )
    .unwrap();
    let validation = Validation::new(Algorithm::RS256);
    let decoded = decode::<ObservationClaims>(
        &token,
        &DecodingKey::from_rsa_pem(signing.public_pem().as_bytes()).unwrap(),
        &validation,
    )
    .unwrap();
    assert_eq!(decoded.claims, claims);
    let wrong_key = decode::<ObservationClaims>(
        &token,
        &DecodingKey::from_rsa_pem(other.public_pem().as_bytes()).unwrap(),
        &validation,
    )
    .err()
    .expect("a different public key must not verify the signature");
    assert!(matches!(wrong_key.kind(), ErrorKind::InvalidSignature));
}

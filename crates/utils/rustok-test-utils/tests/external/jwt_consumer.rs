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

#[test]
fn independent_consumer_rejects_public_signing_malformed_key_and_tampered_algorithm() {
    let pair = RsaKeyPairFixture::generate().unwrap();
    let claims = ObservationClaims {
        observation_id: 84,
        purpose: "independent-negative-control".into(),
        exp: 4_102_444_800,
    };
    let signing_key = EncodingKey::from_rsa_pem(pair.private_pem().as_bytes())
        .unwrap_or_else(|_| panic!("fixture signing key is invalid"));
    let verification_key = DecodingKey::from_rsa_pem(pair.public_pem().as_bytes())
        .unwrap_or_else(|_| panic!("fixture verification key is invalid"));
    let token = encode(&Header::new(Algorithm::RS256), &claims, &signing_key)
        .unwrap_or_else(|_| panic!("fixture signing failed"));
    let validation = Validation::new(Algorithm::RS256);
    assert!(decode::<ObservationClaims>(&token, &verification_key, &validation).is_ok());

    // This library can parse public RSA bytes into an EncodingKey; attempting
    // an actual signature is the meaningful rejection witness.
    let public_signing_key = EncodingKey::from_rsa_pem(pair.public_pem().as_bytes())
        .unwrap_or_else(|_| panic!("expected parsed public RSA material"));
    let error = encode(&Header::new(Algorithm::RS256), &claims, &public_signing_key)
        .err()
        .expect("public-only material must not create a signature");
    assert!(matches!(error.kind(), ErrorKind::Signing(_)));

    let malformed = EncodingKey::from_rsa_pem(b"not a PEM key")
        .err()
        .expect("malformed PEM must not parse");
    assert!(matches!(malformed.kind(), ErrorKind::InvalidKeyFormat));

    let (message, signature) = token.rsplit_once('.').unwrap();
    let mut bytes = signature.as_bytes().to_vec();
    bytes[0] = if bytes[0] == b'A' { b'B' } else { b'A' };
    let tampered = format!("{message}.{}", String::from_utf8(bytes).unwrap());
    let error = decode::<ObservationClaims>(&tampered, &verification_key, &validation)
        .err()
        .expect("modified signature must not verify");
    assert!(matches!(error.kind(), ErrorKind::InvalidSignature));

    let error = decode::<ObservationClaims>(
        &token,
        &verification_key,
        &Validation::new(Algorithm::PS256),
    )
    .err()
    .expect("RS256 token must not pass a PS256-only policy");
    assert!(matches!(error.kind(), ErrorKind::InvalidAlgorithm));
}

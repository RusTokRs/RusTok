//! The concrete document is tested in its owner, not in the reusable utility.
#[path = "support/jwt_keyring.rs"]
mod jwt_fixture;

use jwt_fixture::JwtKeyringFixture;
use std::collections::HashSet;

#[test]
fn auth_fixture_keeps_independent_purpose_keys_and_rotates_only_access() {
    let first = JwtKeyringFixture::generate().unwrap();
    let second = JwtKeyringFixture::generate().unwrap();
    let keys = [
        first.access.public_pem(),
        first.password_reset.public_pem(),
        first.email_verification.public_pem(),
        first.invite.public_pem(),
        second.access.public_pem(),
        second.password_reset.public_pem(),
        second.email_verification.public_pem(),
        second.invite.public_pem(),
    ];
    assert_eq!(keys.into_iter().collect::<HashSet<_>>().len(), 8);
    let doc = first.document(9);
    assert_eq!(doc["generation"], 9);
    assert_eq!(doc["access"]["keyring"]["active_kid"], "access");
    let (generation, _) = rustok_auth::build_auth_config_from_document(
        "isolated-fixture-mac-root-at-least-32-bytes".to_owned(),
        900,
        Default::default(),
        doc.to_string().as_bytes(),
    )
    .expect("owner must admit its generated fixture");
    assert_eq!(generation, 9);
    let rotated = first.document_with_access(
        10,
        "next",
        &second.access,
        Some(("access", &first.access, 4_000_000_000)),
    );
    assert_eq!(rotated["generation"], 10);
    assert_eq!(rotated["access"]["keyring"]["active_kid"], "next");
    assert!(
        rotated["access"]["keyring"]["verification_keys"][0]["material"]
            == first.access.public_pem()
    );
    for purpose in ["password_reset", "email_verification", "invite"] {
        assert!(
            rotated[purpose] == doc[purpose],
            "special purpose changed: {purpose}"
        );
    }
    let (generation, _) = rustok_auth::build_auth_config_from_document(
        "isolated-fixture-mac-root-at-least-32-bytes".to_owned(),
        900,
        Default::default(),
        rotated.to_string().as_bytes(),
    )
    .expect("owner must admit the rotated fixture");
    assert_eq!(generation, 10);
}

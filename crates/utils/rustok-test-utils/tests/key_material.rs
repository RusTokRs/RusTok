#![cfg(feature = "jwt")]

use rustok_test_utils::jwt::RsaKeyPairFixture;

// A third-party consumer chooses arbitrary purpose identities and its own
// document format. The utility supplies only fresh cryptographic material.
#[test]
fn independent_consumer_chooses_key_purposes_and_document_shape() {
    let keys = [
        (
            "observation-signing",
            RsaKeyPairFixture::generate().unwrap(),
        ),
        ("remote-export", RsaKeyPairFixture::generate().unwrap()),
    ];
    let document = serde_json::json!({
        "public_material": keys.iter().map(|(purpose, pair)| {
            serde_json::json!({
                "name": purpose,
                "pem": pair.public_pem(),
            })
        }).collect::<Vec<_>>(),
    });
    let entries = document["public_material"].as_array().unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["name"], "observation-signing");
    assert_eq!(entries[1]["name"], "remote-export");
    assert!(entries[0]["pem"] != entries[1]["pem"]);
    assert!(
        keys[0]
            .1
            .private_pem()
            .starts_with("-----BEGIN PRIVATE KEY-----")
    );
    assert!(!document.to_string().contains("PRIVATE KEY"));
}

#[test]
fn generated_rsa_pair_round_trips_pkcs8_spki_and_rejects_invalid_private_material() {
    use aws_lc_rs::{
        encoding::{AsDer, PublicKeyX509Der},
        rsa::KeyPair,
        signature::KeyPair as _,
    };

    let pair = RsaKeyPairFixture::generate().unwrap();
    let private = pem::parse(pair.private_pem())
        .unwrap_or_else(|_| panic!("fixture private PEM could not be parsed"));
    let public = pem::parse(pair.public_pem())
        .unwrap_or_else(|_| panic!("fixture public PEM could not be parsed"));
    assert!(private.tag() == "PRIVATE KEY");
    assert!(public.tag() == "PUBLIC KEY");
    let decoded = KeyPair::from_pkcs8(private.contents())
        .unwrap_or_else(|_| panic!("fixture did not encode a valid RSA private PKCS#8 key"));
    assert_eq!(decoded.public_modulus_len(), 256);
    let derived = AsDer::<PublicKeyX509Der>::as_der(decoded.public_key())
        .unwrap_or_else(|_| panic!("fixture public SPKI derivation failed"));
    assert!(
        derived.as_ref() == public.contents(),
        "fixture pair public identities differ"
    );
    assert!(
        KeyPair::from_pkcs8(public.contents()).is_err(),
        "public SPKI must not be admitted as private material"
    );
    let truncated = &private.contents()[..private.contents().len() - 1];
    assert!(
        KeyPair::from_pkcs8(truncated).is_err(),
        "truncated private DER must reject"
    );
}

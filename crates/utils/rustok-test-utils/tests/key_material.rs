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

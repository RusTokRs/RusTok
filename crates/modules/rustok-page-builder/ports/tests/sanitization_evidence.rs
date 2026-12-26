use rustok_page_builder_ports::{
    publish_sanitization::{
        PAGE_BUILDER_STATIC_SANITIZATION_FORMAT, PageBuilderSanitizedStaticLandingProject,
        PageBuilderStaticLandingSanitizationError,
    },
    static_publish_policy::{
        PageBuilderStaticPublishPolicy, PageBuilderStaticPublishPolicyEvidence,
    },
    static_publish_resource_limits::{
        PageBuilderStaticPublishResourceEvidence, PageBuilderStaticPublishResourceLimits,
        PageBuilderStaticPublishResourceObservation,
    },
};
use serde_json::json;
use sha2::{Digest, Sha256};

fn sha(value: &impl serde::Serialize) -> String {
    Sha256::digest(serde_json::to_vec(value).expect("wire"))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn evidence() -> PageBuilderStaticPublishPolicyEvidence {
    let policy = PageBuilderStaticPublishPolicy::default();
    let policy_hash = policy.policy_hash().expect("policy hash");
    assert_eq!(policy_hash, sha(&policy));
    PageBuilderStaticPublishPolicyEvidence {
        format: policy.format,
        policy_hash,
    }
}

#[test]
fn retained_sanitization_wire_tuple_remains_exact_and_detects_changes() {
    let policy = evidence();
    let source = json!({"z":{"b":2,"a":1},"a":[{"d":4,"c":3}]});
    let canonical = json!({"a":[{"c":3,"d":4}],"z":{"a":1,"b":2}});
    let envelope =
        PageBuilderSanitizedStaticLandingProject::from_policy_evidence(source, policy.clone())
            .expect("envelope");
    assert_eq!(
        envelope.sanitized_hash,
        sha(&(
            PAGE_BUILDER_STATIC_SANITIZATION_FORMAT,
            &policy.format,
            &policy.policy_hash,
            &canonical,
        ))
    );
    let wire = serde_json::to_vec(&envelope).expect("wire");
    let mut decoded: PageBuilderSanitizedStaticLandingProject =
        serde_json::from_slice(&wire).expect("decode");
    assert_eq!(decoded, envelope);
    assert!(decoded.verify_envelope_integrity().is_ok());
    decoded.sanitized_project["a"][0]["c"] = json!(8);
    assert!(decoded.verify_envelope_integrity().is_err());
    let mut retired = policy;
    retired.format = "previous-policy".into();
    assert!(
        PageBuilderSanitizedStaticLandingProject::from_policy_evidence(canonical, retired).is_err()
    );
}

#[test]
fn portable_evidence_rejects_unbounded_json_before_hashing() {
    let mut nested = json!({});
    for _ in 0..=fly::MAXIMUM_DECODE_DEPTH {
        nested = json!([nested]);
    }
    let result = PageBuilderSanitizedStaticLandingProject::from_policy_evidence(
        json!({"extension": nested}),
        evidence(),
    );
    assert!(matches!(
        result,
        Err(PageBuilderStaticLandingSanitizationError::Integrity(_))
    ));
}

#[test]
fn resource_observation_verifies_fixed_limits_and_rejects_substitution() {
    let limit = PageBuilderStaticPublishResourceLimits::default();
    let mut observed = PageBuilderStaticPublishResourceEvidence {
        format: limit.format.clone(),
        limits_hash: limit.limits_hash().expect("resource hash"),
        observed: PageBuilderStaticPublishResourceObservation {
            project_bytes: 100,
            page_count: 1,
            component_count: 1,
            max_component_depth: 1,
            asset_count: 0,
            style_rule_count: 0,
        },
    };
    assert_eq!(observed.limits_hash, sha(&limit));
    assert!(observed.verify_integrity().is_ok());
    observed.observed.page_count = limit.max_pages + 1;
    assert!(observed.verify_integrity().is_err());
    observed.observed.page_count = 1;
    observed.limits_hash = "0".repeat(64);
    assert!(observed.verify_integrity().is_err());
}

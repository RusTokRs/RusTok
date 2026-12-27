use super::*;
#[cfg(all(target_os = "linux", feature = "native-owner-host"))]
use std::sync::Arc;

#[cfg(all(target_os = "linux", feature = "native-owner-host"))]
mod host_contract;
#[cfg(all(target_os = "linux", feature = "native-owner-host"))]
mod tls;

#[test]
fn native_owner_rejects_caller_supplied_actor_and_policy() {
    let json = serde_json::json!({
        "attempt_id":Uuid::new_v4(),"build_id":Uuid::new_v4(),"publication_id":Uuid::new_v4(),"release_request_id":Uuid::new_v4(),
        "build_evidence":{"artifact":{"registry":"registry.fixture.invalid","repository":"native/release","digest":format!("sha256:{}","a".repeat(64))},"signature":{"registry":"registry.fixture.invalid","repository":"native/release","digest":format!("sha256:{}","b".repeat(64))}},
        "test_evidence":{"artifact":{"registry":"registry.fixture.invalid","repository":"native/release","digest":format!("sha256:{}","c".repeat(64))},"signature":{"registry":"registry.fixture.invalid","repository":"native/release","digest":format!("sha256:{}","d".repeat(64))}},
    });
    let request: NativeOwnerReleaseRequest = serde_json::from_value(json.clone()).unwrap();
    request.validate().unwrap();
    let mut absent = json.clone();
    absent.as_object_mut().unwrap().remove("attempt_id");
    assert!(serde_json::from_value::<NativeOwnerReleaseRequest>(absent).is_err());
    let mut nil = request.clone();
    nil.attempt_id = Uuid::nil();
    assert!(nil.validate().is_err());
    for field in [
        "actor_id",
        "context",
        "worker_id",
        "required_roles",
        "policy_revision",
        "verification_success",
    ] {
        let mut forged = json.clone();
        forged[field] = serde_json::json!("worker-selected");
        assert!(
            serde_json::from_value::<NativeOwnerReleaseRequest>(forged).is_err(),
            "{field}"
        );
    }
    assert!(
        server::decode::<NativeOwnerReleaseRequest>(&vec![b' '; NATIVE_OWNER_MAX_MESSAGE_BYTES])
            .is_err()
    );
}

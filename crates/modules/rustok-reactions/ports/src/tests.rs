use super::*;
use rustok_api::PortContext;
use serde_json::json;
use uuid::Uuid;

fn subject(revision: u64) -> ReactionSubjectRef {
    ReactionSubjectRef::new(
        Uuid::from_u128(1),
        ReactionSourceSlug::new("blog").unwrap(),
        ReactionSubjectKind::new("post").unwrap(),
        Uuid::from_u128(2),
        revision,
    )
    .unwrap()
}

fn catalog() -> ReactionCatalog {
    ReactionCatalog::try_new(
        ReactionSelectionPolicy::Single,
        vec![ReactionKey::new("like").unwrap()],
    )
    .unwrap()
}

#[test]
fn wire_identity_and_catalog_are_bounded() {
    let original = subject(3);
    let mut encoded = serde_json::to_value(&original).unwrap();
    assert_eq!(encoded["source"], "blog");
    assert_eq!(
        serde_json::from_value::<ReactionSubjectRef>(encoded.clone()).unwrap(),
        original
    );
    encoded["subject_revision"] = json!(0);
    assert!(serde_json::from_value::<ReactionSubjectRef>(encoded).is_err());
    assert!(serde_json::from_value::<ReactionKey>(json!("BAD")).is_err());
    assert!(
        serde_json::from_value::<ReactionCatalog>(json!({
            "selection": {"mode":"single"}, "keys":["like","like"]
        }))
        .is_err()
    );
    assert!(ReactionSelectionPolicy::multiple(1).is_err());
}

#[test]
fn exact_subject_and_revision_are_required_on_both_boundaries() {
    let request = ReactionSubjectRequest {
        subject: subject(3),
        access: ReactionSubjectAccess::Apply {
            command: ApplyReactionCommand::new(
                ReactionCommandIdentity::new(Uuid::from_u128(4), Uuid::from_u128(5)).unwrap(),
                subject(2),
                ReactionKey::new("like").unwrap(),
                ReactionAction::Add,
            ),
        },
    };
    assert_eq!(
        request.validate(),
        Err(ReactionContractError::ProviderSubjectMismatch)
    );
    let read = ReactionSubjectRequest {
        subject: subject(3),
        access: ReactionSubjectAccess::Read { actor_id: None },
    };
    assert!(read.validate().is_ok());
    let stale = ReactionSubjectAuthorization::Allowed {
        canonical_subject: subject(2),
        catalog: catalog(),
    };
    assert_eq!(
        stale.validate_for(&read),
        Err(ReactionContractError::ProviderSubjectMismatch)
    );
    let eligible = ReactionSubjectAuthorization::Allowed {
        canonical_subject: subject(3),
        catalog: catalog(),
    };
    assert!(eligible.validate_for(&read).is_ok());
}

struct Provider(Vec<ReactionSubjectKind>);
#[async_trait::async_trait]
impl ReactionSubjectProvider for Provider {
    fn source(&self) -> ReactionSourceSlug {
        ReactionSourceSlug::new("blog").unwrap()
    }
    fn display_name(&self) -> &'static str {
        "Blog"
    }
    fn supported_kinds(&self) -> Vec<ReactionSubjectKind> {
        self.0.clone()
    }
    async fn authorize(
        &self,
        _: PortContext,
        _: ReactionSubjectRequest,
    ) -> ReactionProviderResult<ReactionSubjectAuthorization> {
        Ok(ReactionSubjectAuthorization::Unavailable)
    }
}

#[test]
fn registry_rejects_invalid_kinds_and_duplicate_source_without_replacing_provider() {
    let post = ReactionSubjectKind::new("post").unwrap();
    let mut registry = ReactionSubjectRegistry::default();
    assert!(matches!(
        registry.register(Provider(vec![])),
        Err(ReactionSubjectRegistryError::InvalidKinds { .. })
    ));
    assert!(matches!(
        registry.register(Provider(vec![post.clone(), post.clone()])),
        Err(ReactionSubjectRegistryError::InvalidKinds { .. })
    ));
    assert!(registry.is_empty());
    registry.register(Provider(vec![post.clone()])).unwrap();
    assert!(matches!(
        registry.register(Provider(vec![post.clone()])),
        Err(ReactionSubjectRegistryError::DuplicateSource(_))
    ));
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.entries()[0].supported_kinds, vec![post]);
}

#[test]
fn provider_error_wire_codes_and_retry_policy_are_stable() {
    let error = ReactionProviderError::CapabilityUnavailable { retryable: true };
    assert_eq!(
        serde_json::to_value(error).unwrap(),
        json!({"code":"capability_unavailable","retryable":true})
    );
    assert!(error.is_retryable());
    assert!(ReactionProviderError::Conflict.is_retryable());
    assert!(!ReactionProviderError::Unavailable.is_retryable());
}

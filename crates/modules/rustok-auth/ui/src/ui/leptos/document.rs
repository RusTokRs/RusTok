//! Comparison-only continuity of a protected SSR document. This is not a
//! credential, an RBAC decision, or permission to replay a server resource.
#[cfg(any(test, target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::prelude::*;
use sha2::{Digest, Sha256};

use super::AuthContext;
#[cfg(any(test, target_arch = "wasm32"))]
use crate::model::ClientAuthScope;
use crate::{
    core::{
        access_expiry_from_token, canonical_session_id, direct_access_matches,
        session_id_from_access_token, tenant_id_from_access_token,
    },
    model::{AuthSession, AuthUser, ProtectedRouteStatus, access_session_is_usable},
    transport::now_unix_secs,
};

/// An opaque, document-specific comparison value that may be included in HTML.
/// Never transmit it as authorization, accept it in place of a cookie exchange,
/// or persist it in browser storage. The raw session lineage is deliberately
/// omitted: some existing document protocols use that UUID as secret material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentAuthBinding(String);

impl DocumentAuthBinding {
    /// Parse only the canonical lowercase SHA-256 representation. Parsing
    /// does not prove that the document was authorized.
    pub fn parse(value: &str) -> Option<Self> {
        (value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
        .then(|| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn from_verified_projection(
        session: &AuthSession,
        user: &AuthUser,
        document_nonce: &str,
        now: i64,
    ) -> Option<Self> {
        if document_nonce.is_empty()
            || document_nonce.len() > 256
            || now <= 0
            || session.tenant.trim().is_empty()
            || !canonical_session_id(&user.id)
            || !access_session_is_usable(session, user, now)
            || access_expiry_from_token(&session.token)
                .is_none_or(|exp| now >= exp.saturating_sub(60))
        {
            return None;
        }
        let tenant_id = tenant_id_from_access_token(&session.token)?;
        let lineage = session_id_from_access_token(&session.token)?;
        if !canonical_session_id(&tenant_id)
            || !direct_access_matches(&session.token, &tenant_id, &user.id)
        {
            return None;
        }
        // Permissions have set semantics. All other projected user fields
        // are included so an account/profile change cannot reuse old HTML.
        // Exclude the rotating bearer and its expiry: a new, usable access
        // receipt for the same direct lineage can match the original document.
        let mut user = user.clone();
        user.permissions.sort_unstable();
        user.permissions.dedup();
        let data = serde_json::to_vec(&(
            document_nonce,
            session.tenant.as_str(),
            tenant_id,
            lineage,
            user,
        ))
        .ok()?;
        let mut digest = Sha256::new();
        digest.update(b"rustok/auth/document-binding\0");
        digest.update(data);
        Some(Self(hex::encode(digest.finalize())))
    }
}

/// A local, one-generation observation of a matching document binding.
/// Retire on the first invalid observation, even if a later scope looks
/// identical. It must not be used to authorize native calls or owner reads.
#[cfg(any(test, target_arch = "wasm32"))]
pub struct DocumentAuthAdmission {
    auth: AuthContext,
    scope: ClientAuthScope,
    document_nonce: String,
    binding: DocumentAuthBinding,
    retired: AtomicBool,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl DocumentAuthAdmission {
    /// Tracked check for a visible/in-flight initial document projection.
    /// Hosts must discard that projection upon false, and independently
    /// recheck module admission, record revision and current owner policy.
    pub fn is_current(&self) -> bool {
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        if self.auth.client_scope() != self.scope
            || self.auth.document_binding(&self.document_nonce).as_ref() != Some(&self.binding)
            || self.auth.client_scope() != self.scope
        {
            self.retire();
            return false;
        }
        !self.retired.load(Ordering::Acquire)
    }

    /// Discard this handoff permanently, e.g. if module admission changed.
    pub fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }
}

/// The one-shot browser decision for an initial document. This says only
/// whether the Auth projection matched; it does not admit any owner data.
#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentAuthHandoffStatus {
    Pending,
    Admitted,
    Retired,
}

#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Clone)]
enum HandoffState {
    Pending,
    Admitted(std::sync::Arc<DocumentAuthAdmission>),
    Retired,
}

/// Document-local observation owned by the existing Auth provider. A failed
/// or subsequently invalidated handoff is terminal: a later matching Auth
/// generation can fetch new data, but cannot reactivate the initial document.
#[cfg(any(test, target_arch = "wasm32"))]
#[derive(Clone)]
pub struct DocumentAuthHandoff {
    auth: AuthContext,
    expected: Option<DocumentAuthBinding>,
    nonce: String,
    state: RwSignal<HandoffState>,
}

#[cfg(any(test, target_arch = "wasm32"))]
impl DocumentAuthHandoff {
    /// Start observing under the document's owner after installing the
    /// canonical Auth provider. No credential restore is initiated here.
    pub fn start(auth: AuthContext, marker: &str, nonce: &str) -> Self {
        let expected = DocumentAuthBinding::parse(marker);
        let state = RwSignal::new(if expected.is_some() {
            HandoffState::Pending
        } else {
            HandoffState::Retired
        });
        let handoff = Self {
            auth,
            expected,
            nonce: nonce.to_owned(),
            state,
        };
        #[cfg(target_arch = "wasm32")]
        {
            let observe = handoff.clone();
            Effect::new(move |_| observe.observe());
            let retire = handoff.clone();
            on_cleanup(move || retire.retire());
        }
        handoff
    }

    /// Keep the terminal decision in the owner, not in an HTML attribute.
    pub(super) fn observe(&self) {
        let Some(state) = self.state.try_get_untracked() else {
            return;
        };
        match state {
            HandoffState::Pending => {
                if self.auth.protected_route_status() == ProtectedRouteStatus::Checking {
                    return;
                }
                let admission = self
                    .expected
                    .as_ref()
                    .and_then(|expected| self.auth.admit_document_binding(expected, &self.nonce));
                self.state.set(match admission {
                    Some(admission) => HandoffState::Admitted(std::sync::Arc::new(admission)),
                    None => HandoffState::Retired,
                });
            }
            HandoffState::Admitted(admission) if !admission.is_current() => self.retire(),
            _ => {}
        }
    }

    /// Compare the live Auth generation even before the next reactive tick.
    /// No consumer may infer admission from the diagnostic DOM or store it.
    pub fn status(&self) -> DocumentAuthHandoffStatus {
        match self.state.try_get() {
            Some(HandoffState::Pending) => DocumentAuthHandoffStatus::Pending,
            Some(HandoffState::Admitted(admission)) if admission.is_current() => {
                DocumentAuthHandoffStatus::Admitted
            }
            _ => DocumentAuthHandoffStatus::Retired,
        }
    }

    /// The matching Auth observation, not permission to reuse owner records.
    /// Fresh owner policy and data revisions still need separate admission.
    pub fn admission(&self) -> Option<std::sync::Arc<DocumentAuthAdmission>> {
        match self.state.try_get() {
            Some(HandoffState::Admitted(admission)) if admission.is_current() => Some(admission),
            _ => None,
        }
    }

    /// Retire the document observation on owner policy/data mismatch too.
    /// Do not log out, change credentials, or retry initial-data admission.
    pub fn retire(&self) {
        if let Some(HandoffState::Admitted(admission)) = self.state.try_get_untracked() {
            admission.retire();
        }
        let _ = self
            .state
            .try_update(|state| *state = HandoffState::Retired);
    }
}

impl AuthContext {
    /// Compute the comparison value from the existing verified provider.
    /// The SSR host must supply its server-verified request snapshot and its
    /// own document nonce. The browser must independently restore the cookie
    /// using the same Auth owner; the marker never supplies identity.
    pub fn document_binding(&self, document_nonce: &str) -> Option<DocumentAuthBinding> {
        let scope = self.client_scope();
        if self.protected_route_status() != ProtectedRouteStatus::Admitted {
            return None;
        }
        let session = self.session().try_get().flatten()?;
        let user = self.user().try_get().flatten()?;
        let binding = DocumentAuthBinding::from_verified_projection(
            &session,
            &user,
            document_nonce,
            now_unix_secs(),
        )?;
        (self.client_scope() == scope && scope.is_ready()).then_some(binding)
    }

    /// Admit initial HTML only after verification and an exact comparison
    /// against the current Auth projection. A mismatch is not a logout or a
    /// new identity; the host must discard the initial projection. Call
    /// once for a given document after restoration has settled; never
    /// re-admit its discarded initial data with a later matching scope.
    #[cfg(any(test, target_arch = "wasm32"))]
    pub fn admit_document_binding(
        &self,
        expected: &DocumentAuthBinding,
        document_nonce: &str,
    ) -> Option<DocumentAuthAdmission> {
        let scope = self.client_scope();
        if self.document_binding(document_nonce).as_ref() != Some(expected)
            || self.client_scope() != scope
        {
            return None;
        }
        Some(DocumentAuthAdmission {
            auth: self.clone(),
            scope,
            document_nonce: document_nonce.to_owned(),
            binding: expected.clone(),
            retired: AtomicBool::new(false),
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::ui::leptos::ServerAuthSnapshot;

    const ACTOR: &str = "33333333-3333-4333-8333-333333333333";
    const TENANT: &str = "22222222-2222-4222-8222-222222222222";
    const LINEAGE: &str = "11111111-1111-4111-8111-111111111111";
    const NONCE: &str = "document-nonce";
    const NOW: i64 = 1_800_000_000;
    const EXP: i64 = 4_102_444_800;

    // These are synthetic projections, not signed credentials. The public
    // comparison is consumed only after the actual owner's verification.
    const DIRECT: &str = "eyJ0ZW5hbnRfaWQiOiIyMjIyMjIyMi0yMjIyLTQyMjItODIyMi0yMjIyMjIyMjIyMjIiLCJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIiwic3ViIjoiMzMzMzMzMzMtMzMzMy00MzMzLTgzMzMtMzMzMzMzMzMzMzMzIiwiZ3JhbnRfdHlwZSI6ImRpcmVjdCIsImV4cCI6NDEwMjQ0NDgwMH0";
    const ROTATED: &str = "eyJ0ZW5hbnRfaWQiOiIyMjIyMjIyMi0yMjIyLTQyMjItODIyMi0yMjIyMjIyMjIyMjIiLCJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIiwic3ViIjoiMzMzMzMzMzMtMzMzMy00MzMzLTgzMzMtMzMzMzMzMzMzMzMzIiwiZ3JhbnRfdHlwZSI6ImRpcmVjdCIsImV4cCI6NDEwMjQ0NDcwMCwiZGlyZWN0X25vbmNlIjoicm90YXRlZC1ub25jZSJ9";
    const OTHER_LINEAGE: &str = "eyJ0ZW5hbnRfaWQiOiIyMjIyMjIyMi0yMjIyLTQyMjItODIyMi0yMjIyMjIyMjIyMjIiLCJzZXNzaW9uX2lkIjoiNDQ0NDQ0NDQtNDQ0NC00NDQ0LTg0NDQtNDQ0NDQ0NDQ0NDQ0Iiwic3ViIjoiMzMzMzMzMzMtMzMzMy00MzMzLTgzMzMtMzMzMzMzMzMzMzMzIiwiZ3JhbnRfdHlwZSI6ImRpcmVjdCIsImV4cCI6NDEwMjQ0NDgwMH0";
    const OTHER_TENANT: &str = "eyJ0ZW5hbnRfaWQiOiI1NTU1NTU1NS01NTU1LTQ1NTUtODU1NS01NTU1NTU1NTU1NTUiLCJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIiwic3ViIjoiMzMzMzMzMzMtMzMzMy00MzMzLTgzMzMtMzMzMzMzMzMzMzMzIiwiZ3JhbnRfdHlwZSI6ImRpcmVjdCIsImV4cCI6NDEwMjQ0NDgwMH0";
    const OTHER_ACTOR: &str = "eyJ0ZW5hbnRfaWQiOiIyMjIyMjIyMi0yMjIyLTQyMjItODIyMi0yMjIyMjIyMjIyMjIiLCJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIiwic3ViIjoiNjY2NjY2NjYtNjY2Ni00NjY2LTg2NjYtNjY2NjY2NjY2NjY2IiwiZ3JhbnRfdHlwZSI6ImRpcmVjdCIsImV4cCI6NDEwMjQ0NDgwMH0";
    const OAUTH: &str = "eyJ0ZW5hbnRfaWQiOiIyMjIyMjIyMi0yMjIyLTQyMjItODIyMi0yMjIyMjIyMjIyMjIiLCJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIiwic3ViIjoiMzMzMzMzMzMtMzMzMy00MzMzLTgzMzMtMzMzMzMzMzMzMzMzIiwiZ3JhbnRfdHlwZSI6Im9hdXRoIiwiZXhwIjo0MTAyNDQ0ODAwfQ";

    fn bearer(payload: &str, signature: &str) -> String {
        format!("header.{payload}.{signature}")
    }

    pub(in crate::ui::leptos) fn snapshot() -> ServerAuthSnapshot {
        ServerAuthSnapshot {
            session: Some(AuthSession {
                token: bearer(DIRECT, "original-credential"),
                expires_at: EXP,
                tenant: "shop".into(),
            }),
            user: Some(AuthUser {
                id: ACTOR.into(),
                email: "private@example.test".into(),
                name: Some("Private name".into()),
                role: "admin".into(),
                email_verification_required: false,
                permissions: vec!["records:read".into(), "records:update".into()],
            }),
        }
    }

    fn binding(session: &AuthSession, user: &AuthUser) -> Option<DocumentAuthBinding> {
        DocumentAuthBinding::from_verified_projection(session, user, NONCE, NOW)
    }

    #[test]
    fn only_a_document_specific_digest_crosses_the_boundary() {
        let snapshot = snapshot();
        let session = snapshot.session.unwrap();
        let user = snapshot.user.unwrap();
        let marker = binding(&session, &user).unwrap();
        assert_eq!(
            DocumentAuthBinding::parse(marker.as_str()),
            Some(marker.clone())
        );
        assert_ne!(
            DocumentAuthBinding::from_verified_projection(&session, &user, "another-document", NOW)
                .unwrap(),
            marker
        );
        for value in [
            session.token.as_str(),
            DIRECT,
            LINEAGE,
            TENANT,
            ACTOR,
            user.email.as_str(),
            user.name.as_deref().unwrap(),
            session.tenant.as_str(),
            user.role.as_str(),
            "records:read",
        ] {
            assert!(!marker.as_str().contains(value));
        }
        for malformed in [
            "",
            "wrong",
            &"G".repeat(64),
            &"A".repeat(64),
            &"a".repeat(65),
        ] {
            assert!(DocumentAuthBinding::parse(malformed).is_none());
        }
    }

    #[test]
    fn matching_lineage_allows_rotated_bearer_and_permission_set_reordering() {
        let snapshot = snapshot();
        let mut session = snapshot.session.unwrap();
        let mut user = snapshot.user.unwrap();
        let original = binding(&session, &user).unwrap();
        session.token = bearer(ROTATED, "rotated-credential");
        session.expires_at -= 100;
        user.permissions.reverse();
        user.permissions.push("records:read".into());
        assert_eq!(binding(&session, &user), Some(original));
    }

    #[test]
    fn foreign_tenant_lineage_actor_and_policy_do_not_match() {
        let snapshot = snapshot();
        let session = snapshot.session.unwrap();
        let user = snapshot.user.unwrap();
        let original = binding(&session, &user).unwrap();
        for payload in [OTHER_LINEAGE, OTHER_TENANT] {
            let changed = AuthSession {
                token: bearer(payload, "original-credential"),
                ..session.clone()
            };
            assert_ne!(binding(&changed, &user).unwrap(), original);
        }
        let foreign = AuthUser {
            id: "66666666-6666-4666-8666-666666666666".into(),
            ..user.clone()
        };
        let foreign_session = AuthSession {
            token: bearer(OTHER_ACTOR, "original-credential"),
            ..session.clone()
        };
        assert_ne!(binding(&foreign_session, &foreign), Some(original.clone()));
        assert!(binding(&foreign_session, &user).is_none());
        let slug_changed = AuthSession {
            tenant: "other".into(),
            ..session.clone()
        };
        assert_ne!(binding(&slug_changed, &user).unwrap(), original);
        for changed in [
            AuthUser {
                permissions: vec!["records:read".into()],
                ..user.clone()
            },
            AuthUser {
                role: "viewer".into(),
                ..user.clone()
            },
            AuthUser {
                email: "new@example.test".into(),
                ..user.clone()
            },
            AuthUser {
                name: None,
                ..user.clone()
            },
        ] {
            assert_ne!(binding(&session, &changed).unwrap(), original);
        }
    }

    #[test]
    fn incomplete_expired_or_non_direct_projections_cannot_bind() {
        let snapshot = snapshot();
        let session = snapshot.session.unwrap();
        let user = snapshot.user.unwrap();
        for token in ["invalid".into(), bearer(OAUTH, "original-credential")] {
            assert!(
                binding(
                    &AuthSession {
                        token,
                        ..session.clone()
                    },
                    &user
                )
                .is_none()
            );
        }
        assert!(
            binding(
                &session,
                &AuthUser {
                    email_verification_required: true,
                    ..user.clone()
                }
            )
            .is_none()
        );
        assert!(
            binding(
                &AuthSession {
                    expires_at: NOW + 60,
                    ..session.clone()
                },
                &user
            )
            .is_none()
        );
        // The signed claim's own safety window is also respected, even if a
        // host projection claims a longer duration.
        let longer = AuthSession {
            expires_at: i64::MAX,
            ..session
        };
        assert!(
            DocumentAuthBinding::from_verified_projection(&longer, &user, NONCE, EXP - 60)
                .is_none()
        );
        assert!(DocumentAuthBinding::from_verified_projection(&longer, &user, "", NOW).is_none());
        assert!(
            DocumentAuthBinding::from_verified_projection(&longer, &user, &"a".repeat(257), NOW)
                .is_none()
        );
        assert!(DocumentAuthBinding::from_verified_projection(&longer, &user, NONCE, 0).is_none());
        assert!(
            binding(
                &AuthSession {
                    tenant: String::new(),
                    ..longer.clone()
                },
                &user
            )
            .is_none()
        );
        assert!(
            binding(
                &longer,
                &AuthUser {
                    id: String::new(),
                    ..user
                }
            )
            .is_none()
        );
    }
}

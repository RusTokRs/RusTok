//! External-consumer contract for the Auth-owned FFA layers.

use rustok_auth_ui::core::{ADMIN_REFRESH_COOKIE, inspect_refresh_cookie_headers};
use rustok_auth_ui::model::{AuthSession, AuthUser, ClientAuthScope};
use rustok_auth_ui::ui::leptos::{AuthContext, ServerAuthSnapshot};

#[test]
fn owner_model_is_the_single_framework_neutral_session_contract() {
    let session = AuthSession {
        token: "not-a-real-token".into(),
        expires_at: 100,
        tenant: "tenant-a".into(),
    };
    let user = AuthUser {
        id: "user-a".into(),
        email: "user@example.test".into(),
        name: None,
        role: "member".into(),
        permissions: vec![],
        email_verification_required: false,
    };
    // Assigning across package boundaries would fail if Auth had forked the model.
    let _session: rustok_ui_auth::AuthSession = session.clone();
    let _user: rustok_ui_auth::AuthUser = user.clone();
    let snapshot = ServerAuthSnapshot {
        session: Some(session),
        user: Some(user),
    };
    assert_eq!(snapshot.session.unwrap().tenant, "tenant-a");
    assert_eq!(snapshot.user.unwrap().id, "user-a");
}

#[test]
fn provider_and_consumers_share_the_same_scope_type_and_wire_cookie() {
    let _: fn(&AuthContext) -> ClientAuthScope = AuthContext::client_scope_untracked;
    assert!(ClientAuthScope::new(true).is_ready());
    assert!(!ClientAuthScope::new(false).is_ready());
    assert_eq!(ADMIN_REFRESH_COOKIE, "rustok-admin-refresh-v1");
    assert_eq!(inspect_refresh_cookie_headers([]), Ok(None));
    let header = format!(
        "{ADMIN_REFRESH_COOKIE}=tenant-a.{}.{}",
        "a1".repeat(32),
        "b2".repeat(32)
    );
    assert!(inspect_refresh_cookie_headers([header.as_str(), header.as_str()]).is_err());
}

// Exercise the public provider and hooks as an external SSR consumer. The host is
// responsible for validating each snapshot; this test does not validate cookies or hydration.
#[cfg(all(feature = "ssr", not(target_arch = "wasm32")))]
mod ssr {
    use super::*;
    use leptos::prelude::*;
    use rustok_auth_ui::ui::leptos::{
        AuthProvider, provide_server_auth_snapshot, use_auth, use_current_user, use_tenant,
        use_token,
    };

    #[component]
    fn SnapshotConsumer() -> impl IntoView {
        let user = use_current_user()
            .get_untracked()
            .map(|user| user.id)
            .unwrap_or_else(|| "anonymous".to_string());
        let tenant = use_tenant()
            .get_untracked()
            .unwrap_or_else(|| "none".to_string());
        let has_token = use_token().get_untracked().is_some();
        let authenticated = use_auth().is_authenticated();
        view! { <output>{format!("{user}:{tenant}:{has_token}:{authenticated}")}</output> }
    }

    fn render(snapshot: ServerAuthSnapshot) -> String {
        let owner = Owner::new();
        owner.with(|| {
            provide_server_auth_snapshot(snapshot);
            view! { <AuthProvider><SnapshotConsumer /></AuthProvider> }.to_html()
        })
    }

    // A public SSR consumer can build the comparison-only marker without
    // serializing a session, subject, role, or permission list. The host
    // still owns the actual verified request snapshot.
    #[test]
    fn protected_document_binding_is_opaque_and_requires_a_verified_server_snapshot() {
        use rustok_auth_ui::ui::leptos::DocumentAuthBinding;

        const NONCE: &str = "unique-document-nonce";
        const CLAIMS: &str = "eyJ0ZW5hbnRfaWQiOiIyMjIyMjIyMi0yMjIyLTQyMjItODIyMi0yMjIyMjIyMjIyMjIiLCJzZXNzaW9uX2lkIjoiMTExMTExMTEtMTExMS00MTExLTgxMTEtMTExMTExMTExMTExIiwic3ViIjoiMzMzMzMzMzMtMzMzMy00MzMzLTgzMzMtMzMzMzMzMzMzMzMzIiwiZ3JhbnRfdHlwZSI6ImRpcmVjdCIsImV4cCI6NDEwMjQ0NDgwMH0";
        let snapshot = ServerAuthSnapshot {
            session: Some(AuthSession {
                token: format!("header.{CLAIMS}.server-credential"),
                expires_at: 4_102_444_800,
                tenant: "tenant-a".into(),
            }),
            user: Some(AuthUser {
                id: "33333333-3333-4333-8333-333333333333".into(),
                email: "private@example.test".into(),
                name: Some("private-name".into()),
                role: "admin".into(),
                permissions: vec!["records:read".into()],
                email_verification_required: false,
            }),
        };
        let document = Owner::new();
        let marker = document.with(|| {
            provide_server_auth_snapshot(snapshot.clone());
            let auth = AuthContext::new();
            let marker = auth.document_binding(NONCE).unwrap();
            let html =
                view! { <output data-document-binding=marker.as_str().to_owned()/> }.to_html();
            assert!(html.contains(marker.as_str()));
            for secret in [
                CLAIMS,
                "server-credential",
                "11111111-1111-4111-8111-111111111111",
                "33333333-3333-4333-8333-333333333333",
                "private@example.test",
                "private-name",
                "records:read",
            ] {
                assert!(!html.contains(secret));
            }
            DocumentAuthBinding::parse(marker.as_str()).unwrap()
        });
        document.cleanup();

        let fresh = Owner::new();
        fresh.with(|| {
            let mut observed = snapshot.clone();
            observed.session.as_mut().unwrap().token =
                format!("header.{CLAIMS}.fresh-cookie-receipt");
            provide_server_auth_snapshot(observed);
            let restored = AuthContext::new();
            assert_eq!(restored.document_binding(NONCE), Some(marker.clone()));
            assert_ne!(
                restored.document_binding("other-document"),
                Some(marker.clone())
            );
        });
        fresh.cleanup();
        let denied = Owner::new();
        denied.with(|| {
            provide_server_auth_snapshot(ServerAuthSnapshot::default());
            let auth = AuthContext::new();
            assert!(auth.document_binding(NONCE).is_none());
            assert!(auth.get_token().is_none());
        });
        denied.cleanup();
    }

    #[test]
    fn provider_reads_each_host_snapshot_in_a_fresh_owner() {
        let authenticated = render(ServerAuthSnapshot {
            session: Some(AuthSession {
                token: "not-a-real-token".into(),
                expires_at: i64::MAX,
                tenant: "tenant-a".into(),
            }),
            user: Some(AuthUser {
                id: "user-a".into(),
                email: "user@example.test".into(),
                name: None,
                role: "member".into(),
                permissions: vec![],
                email_verification_required: false,
            }),
        });
        assert!(authenticated.contains("user-a:tenant-a:true:true"));
        assert!(!authenticated.contains("not-a-real-token"));

        let anonymous = render(ServerAuthSnapshot::default());
        assert!(anonymous.contains("anonymous:none:false:false"));
        assert!(!anonymous.contains("user-a"));
    }
}

const STOREFRONT_TRANSPORT: &str = include_str!("../src/transport.rs");
const STOREFRONT_UI: &str = include_str!("../src/ui/leptos.rs");

#[test]
fn bootstrap_source_tracks_reactive_auth_transport_context() {
    for marker in [
        "pub fn current_notification_storefront_transport_context",
        "use_context::<AuthContext>()",
        "AuthContext::get_token",
        "AuthContext::get_tenant",
        "let transport_context =",
        "let scope = auth.client_scope();",
        "ScopedNotificationsView auth=auth.clone() scope=scope",
        "move || refresh_nonce.get()",
        "load_inbox_snapshot(context.get_value(), auth, scope).await",
    ] {
        assert!(
            STOREFRONT_TRANSPORT.contains(marker) || STOREFRONT_UI.contains(marker),
            "auth-reactive bootstrap source is missing `{marker}`"
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn auth_context_exposes_reactive_read_only_session_projections() {
    use leptos::prelude::*;
    use rustok_auth_ui::ui::leptos::{
        AuthContext, ServerAuthSnapshot, provide_server_auth_snapshot,
    };

    let owner = Owner::new();
    owner.with(|| {
        let session = serde_json::from_value(serde_json::json!({
            "token": "test-access",
            "expires_at": i64::MAX,
            "tenant": "shop"
        }))
        .unwrap();
        provide_server_auth_snapshot(ServerAuthSnapshot {
            session: Some(session),
            user: None,
        });
        let auth = AuthContext::new();
        // Type-check the owner boundary instead of requiring a writable signal or source spelling.
        let _: ReadSignal<_> = auth.user();
        let session: ReadSignal<_> = auth.session();
        let auth_for_memo = auth.clone();
        let token = Memo::new(move |_| auth_for_memo.get_token());
        // A session without a verified user is not usable authorization.
        assert_eq!(token.get(), None);
        assert!(!auth.is_authenticated());
        assert!(auth.get_token().is_none());
        let _ = session.get();
    });
}

#[test]
fn bootstrap_reuses_one_exact_context_snapshot_and_clears_scope_feedback() {
    for marker in [
        "async fn load_inbox_snapshot(",
        "context: NotificationStorefrontTransportContext",
        "load_notification_unread_count_selected(context.clone())",
        "load_notification_group_summaries_selected(",
        "notification_scope_is_current(auth, scope)",
        "auth.client_scope_untracked() == scope",
        "summary_busy.try_get_untracked().is_some()",
        "let initial_feedback = refresh_feedback.get();",
        "set_refresh_nonce.update",
        "on_refresh.run(feedback)",
    ] {
        assert!(
            STOREFRONT_UI.contains(marker),
            "bootstrap context/refresh behavior is missing `{marker}`"
        );
    }

    let bootstrap = STOREFRONT_UI
        .split("async fn load_inbox_snapshot(")
        .nth(1)
        .and_then(|source| source.split("fn item_state_label").next())
        .expect("bootstrap helper should exist");
    assert!(!bootstrap.contains("load_notification_unread_count().await?"));
    assert!(!bootstrap.contains("current_notification_storefront_transport_context()"));
}

#[test]
fn auth_reactivity_adds_no_polling_storage_or_identity_rendering() {
    let production = STOREFRONT_UI
        .split("#[cfg(test)]")
        .next()
        .expect("storefront UI production source should exist");
    for forbidden in [
        "use_interval_fn",
        "set_interval",
        "localStorage",
        "gloo_storage",
        "data-access-token",
        "data-tenant-id",
        "data-recipient-id",
    ] {
        assert!(
            !production.contains(forbidden),
            "auth-reactive bootstrap must not add `{forbidden}`"
        );
    }
    assert!(STOREFRONT_TRANSPORT.contains("execute_selected_transport"));
    assert!(!STOREFRONT_TRANSPORT.contains("fallback_failed"));
}

#[test]
fn retired_workspace_cannot_publish_or_navigate() {
    for marker in [
        "if !is_current()",
        "if is_current() && items_request_nonce.get() == request_nonce",
        "authorize_notification_open_selected(",
        "apply_notification_group_state_selected(",
    ] {
        assert!(
            STOREFRONT_UI.contains(marker),
            "missing scope fence: {marker}"
        );
    }
    let open = STOREFRONT_UI
        .split("let open_notification =")
        .nth(1)
        .unwrap();
    let after_response = open.split(".await;").nth(1).unwrap();
    assert!(
        after_response.find("if !is_current()").unwrap()
            < after_response.find("navigate_to_route(").unwrap()
    );
}

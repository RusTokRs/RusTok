use std::sync::{Arc, Mutex};

use rustok_api::{
    AuthContext, HostRuntimeContext, Permission, PortActor, PortContext, PortError, RequestContext,
    TenantContext,
};
use rustok_channel_ports::{
    AdminChannelOption, CHANNEL_ADMIN_OPTIONS_READ_CLAIM, ChannelAdminOptionsReadPort,
};
use uuid::Uuid;

use crate::transport::native_server_adapter::list_admin_channel_options_native_with_context;

struct SelectedDirectory {
    calls: Arc<Mutex<Vec<PortContext>>>,
    answer: Result<Vec<AdminChannelOption>, PortError>,
}

#[async_trait::async_trait]
impl ChannelAdminOptionsReadPort for SelectedDirectory {
    async fn list_admin_channel_options(
        &self,
        context: PortContext,
    ) -> Result<Vec<AdminChannelOption>, PortError> {
        self.calls.lock().unwrap().push(context);
        self.answer.clone()
    }
}

#[tokio::test]
async fn pricing_admin_channel_directory_authorizes_before_using_selected_port() {
    // No Channel schema: reading via a locally constructed implementation cannot pass.
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    let tenant = TenantContext {
        id: Uuid::new_v4(),
        name: "Test".into(),
        slug: "test".into(),
        domain: None,
        settings: Default::default(),
        default_locale: "en".into(),
        is_active: true,
    };
    let user_id = Uuid::new_v4();
    let mut auth = AuthContext {
        user_id,
        session_id: Uuid::new_v4(),
        tenant_id: tenant.id,
        permissions: vec![],
        client_id: None,
        scopes: vec![CHANNEL_ADMIN_OPTIONS_READ_CLAIM.into()],
        grant_type: "session".into(),
    };
    let request = RequestContext {
        tenant_id: tenant.id,
        user_id: Some(user_id),
        channel_id: Some(Uuid::new_v4()),
        channel_slug: Some("browser".into()),
        channel_resolution_source: None,
        locale: "de".into(),
        correlation_id: "admin-directory-test".into(),
    };
    let inactive = Uuid::new_v4();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let host_with = |answer| {
        let provider: Arc<dyn ChannelAdminOptionsReadPort> = Arc::new(SelectedDirectory {
            calls: calls.clone(),
            answer,
        });
        HostRuntimeContext::new(db.clone()).with_shared_value(provider)
    };
    let host = host_with(Ok(vec![AdminChannelOption {
        id: inactive,
        slug: "closed".into(),
        name: "Abgeschaltet".into(),
        is_active: false,
        is_default: false,
    }]));
    // An incoming scope with the same spelling is not an authorization grant.
    assert!(
        list_admin_channel_options_native_with_context(&host, &auth, &tenant, &request)
            .await
            .unwrap_err()
            .to_string()
            .contains("Permission denied")
    );
    auth.permissions.push(Permission::PRODUCTS_READ);
    auth.scopes.push("do-not-forward".into());
    for bad_request in [
        RequestContext {
            tenant_id: Uuid::new_v4(),
            ..request.clone()
        },
        RequestContext {
            user_id: Some(Uuid::new_v4()),
            ..request.clone()
        },
    ] {
        assert!(
            list_admin_channel_options_native_with_context(&host, &auth, &tenant, &bad_request)
                .await
                .is_err()
        );
    }
    assert!(calls.lock().unwrap().is_empty());

    let rows = list_admin_channel_options_native_with_context(&host, &auth, &tenant, &request)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, inactive.to_string());
    assert_eq!(rows[0].slug, "closed");
    assert_eq!(rows[0].name, "Abgeschaltet");
    assert!(!rows[0].is_active);
    assert_eq!(rows[0].status, "inactive");
    let observed = calls.lock().unwrap().clone();
    assert_eq!(observed.len(), 1);
    assert_eq!(observed[0].actor, PortActor::user(user_id.to_string()));
    assert_eq!(observed[0].tenant_id, tenant.id.to_string());
    assert_eq!(observed[0].claims, [CHANNEL_ADMIN_OPTIONS_READ_CLAIM]);
    assert_eq!(observed[0].locale, "de");
    assert_eq!(observed[0].correlation_id, "admin-directory-test");
    assert_eq!(observed[0].channel, None);
    assert_eq!(observed[0].deadline_ms, Some(2_000));

    for runtime in [
        HostRuntimeContext::new(db.clone()),
        host_with(Err(PortError::unavailable(
            "private.code",
            "private details",
        ))),
    ] {
        let error =
            list_admin_channel_options_native_with_context(&runtime, &auth, &tenant, &request)
                .await
                .unwrap_err()
                .to_string();
        assert!(error.contains("Pricing channel directory is temporarily unavailable"));
        assert!(!error.contains("private"));
    }
}

#![recursion_limit = "512"]

use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
use rustok_api::{
    AuthContext, HostRuntimeContext, ModuleEffectivePolicyDecisionView,
    ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, Permission, RequestContext,
    TenantContext,
    graphql::GraphqlRuntimeInputs,
    module_policy::{
        ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
        SharedModuleEffectivePolicyReader,
    },
};
use rustok_forum::ForumQuery;
use sea_orm::{ConnectOptions, ConnectionTrait, Database};
use std::sync::Arc;
use uuid::Uuid;

struct EnabledForum(Uuid);

#[async_trait::async_trait]
impl ModuleEffectivePolicyReader for EnabledForum {
    async fn resolve(
        &self,
        tenant_id: Uuid,
    ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
        assert_eq!(tenant_id, self.0);
        Ok(ModuleEffectivePolicyView {
            policy_revision: "test".into(),
            decisions: vec![ModuleEffectivePolicyDecisionView {
                module_slug: "forum".into(),
                enabled: true,
                selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                denial_reasons: Vec::new(),
                policy_revision: "test".into(),
            }],
        })
    }
}

#[tokio::test]
async fn disabled_or_foreign_channel_cannot_disclose_storefront_pages_to_any_viewer() {
    // A single SQLite connection and one statement per call make the fixture
    // deterministic across SQLx versions. There are deliberately no Forum
    // content tables: failing the channel gate must precede all owner reads.
    let mut options = ConnectOptions::new(format!(
        "sqlite:file:forum_storefront_channel_scope_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    ));
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options).await.expect("sqlite");
    let tenant = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let foreign_channel = Uuid::new_v4();
    let binding = Uuid::new_v4();

    for statement in [
        "CREATE TABLE channels (\
            id TEXT PRIMARY KEY, tenant_id TEXT, slug TEXT, \
            is_active INTEGER, is_default INTEGER, settings TEXT, \
            created_at TEXT, updated_at TEXT)",
        "CREATE TABLE channel_translations (tenant_id TEXT, channel_id TEXT, locale TEXT, name TEXT)",
        "CREATE TABLE channel_module_bindings (\
            id TEXT PRIMARY KEY, channel_id TEXT, module_slug TEXT, is_enabled INTEGER, \
            settings TEXT, created_at TEXT, updated_at TEXT)",
    ] {
        db.execute_unprepared(statement)
            .await
            .expect("channel policy table");
    }
    for statement in [
        format!(
            "INSERT INTO channels VALUES (\
            '{channel}', '{tenant}', 'web', 1, 1, '{{}}', \
            '2026-10-15T00:00:00+00:00', '2026-10-15T00:00:00+00:00')"
        ),
        format!(
            "INSERT INTO channels VALUES (\
            '{foreign_channel}', '{foreign}', 'foreign', 1, 1, '{{}}', \
            '2026-10-15T00:00:00+00:00', '2026-10-15T00:00:00+00:00')"
        ),
        format!(
            "INSERT INTO channel_module_bindings VALUES (\
            '{binding}', '{channel}', 'forum', 0, '{{}}', \
            '2026-10-15T00:00:00+00:00', '2026-10-15T00:00:00+00:00')"
        ),
    ] {
        db.execute_unprepared(&statement)
            .await
            .expect("channel policy row");
    }

    let host = HostRuntimeContext::new(db.clone()).with_shared_value(
        SharedModuleEffectivePolicyReader(Arc::new(EnabledForum(tenant))),
    );
    let tenant_context = TenantContext {
        id: tenant,
        name: "Tenant".into(),
        slug: "tenant".into(),
        domain: None,
        settings: serde_json::json!({}),
        default_locale: "en".into(),
        is_active: true,
    };
    let schema_with = |host| {
        Schema::build(ForumQuery::default(), EmptyMutation, EmptySubscription)
            .data(db.clone())
            .data(tenant_context.clone())
            .data(GraphqlRuntimeInputs::new(host))
            .finish()
    };
    let schema = schema_with(host.clone().with_shared_value(
        rustok_channel::in_process_public_module_read_port(db.clone()),
    ));
    let request_context = |channel_id, user_id| RequestContext {
        tenant_id: tenant,
        user_id,
        channel_id: Some(channel_id),
        channel_slug: Some("web".into()),
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: Uuid::new_v4().to_string(),
    };
    let query =
        "{ forumStorefrontAudienceTopics(locale: \"en\", perPage: 1) { items { id } nextCursor } }";

    let guest = schema
        .execute(Request::new(query).data(request_context(channel, None)))
        .await;
    assert_eq!(guest.data, async_graphql::Value::Null);
    assert_eq!(guest.errors.len(), 1);
    assert!(
        guest.errors[0]
            .message
            .contains("not enabled for this channel")
    );

    let auth = AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: tenant,
        permissions: vec![Permission::FORUM_TOPICS_LIST, Permission::FORUM_TOPICS_READ],
        client_id: None,
        scopes: Vec::new(),
        grant_type: "user".into(),
    };
    let signed_in = schema
        .execute(
            Request::new(query)
                .data(request_context(channel, Some(auth.user_id)))
                .data(auth.clone()),
        )
        .await;
    assert_eq!(signed_in.data, async_graphql::Value::Null);
    assert_eq!(signed_in.errors.len(), 1);
    assert!(
        signed_in.errors[0]
            .message
            .contains("not enabled for this channel")
    );

    let unread = schema.execute(Request::new(
        "{ forumStorefrontUnreadTopics(locale: \"en\", limit: 1) { items { id } nextCursor } }"
    ).data(request_context(channel, Some(auth.user_id))).data(auth.clone())).await;
    assert_eq!(unread.data, async_graphql::Value::Null);
    assert_eq!(unread.errors.len(), 1);
    assert!(
        unread.errors[0]
            .message
            .contains("not enabled for this channel")
    );

    // A local database with valid Channel tables is not a fallback when the
    // serving host did not register a port.
    let unavailable = schema_with(host)
        .execute(Request::new(query).data(request_context(channel, None)))
        .await;
    assert_eq!(unavailable.errors.len(), 1);
    assert_eq!(
        unavailable.errors[0].message,
        "Forum channel availability is temporarily unavailable"
    );

    // Neither a channel owned by another tenant nor an unknown channel may
    // bypass or identify the local Forum. Both receive the same denial as a
    // disabled local binding, without attempting to read Forum rows.
    for other_channel in [foreign_channel, Uuid::new_v4()] {
        let rejected = schema
            .execute(
                Request::new(query)
                    .data(request_context(other_channel, Some(auth.user_id)))
                    .data(auth.clone()),
            )
            .await;
        assert_eq!(rejected.data, async_graphql::Value::Null);
        assert_eq!(rejected.errors.len(), 1);
        assert_eq!(rejected.errors[0].message, signed_in.errors[0].message);
    }
}

struct IndependentChannelProvider {
    tenant: Uuid,
    channel: Uuid,
}

#[async_trait::async_trait]
impl rustok_channel_ports::ChannelPublicModuleReadPort for IndependentChannelProvider {
    async fn is_public_module_available(
        &self,
        context: rustok_api::PortContext,
        request: rustok_channel_ports::ReadChannelPublicModule,
    ) -> Result<bool, rustok_api::PortError> {
        use rustok_channel_ports::{CHANNEL_PUBLIC_MODULE_READ_CLAIM, ChannelPublicModuleSelector};
        assert_eq!(context.tenant_id, self.tenant.to_string());
        assert_eq!(context.locale, "en");
        assert_eq!(context.correlation_id, "forum-test-trace");
        assert_eq!(context.actor.kind, rustok_api::PortActorKind::Service);
        assert_eq!(context.actor.id, "forum");
        assert_eq!(context.deadline_ms, Some(2_000));
        assert!(
            context
                .claims
                .iter()
                .any(|claim| claim == CHANNEL_PUBLIC_MODULE_READ_CLAIM)
        );
        assert_eq!(
            request.channel,
            ChannelPublicModuleSelector::Id(self.channel)
        );
        assert_eq!(request.module_slug, "forum");
        Ok(true)
    }
}

#[tokio::test]
async fn identical_public_channel_client_uses_the_host_selected_provider_without_sql() {
    use rustok_forum::ForumChannelAvailability;

    let db = Database::connect("sqlite::memory:").await.expect("sqlite");
    let tenant = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let port: Arc<dyn rustok_channel_ports::ChannelPublicModuleReadPort> =
        Arc::new(IndependentChannelProvider { tenant, channel });
    let host = HostRuntimeContext::new(db).with_shared_value(port);
    let reader = ForumChannelAvailability::from_host(&host);
    let request = RequestContext {
        tenant_id: tenant,
        user_id: None,
        channel_id: Some(channel),
        channel_slug: Some("web".into()),
        channel_resolution_source: None,
        locale: "en".into(),
        correlation_id: "forum-test-trace".into(),
    };
    assert!(reader.for_request(tenant, &request).await.unwrap());
    assert!(!reader.for_request(Uuid::new_v4(), &request).await.unwrap());
    let unscoped = RequestContext {
        channel_id: None,
        channel_slug: None,
        ..request
    };
    assert!(
        ForumChannelAvailability::default()
            .for_request(tenant, &unscoped)
            .await
            .unwrap()
    );
}

//! Loopback TCP evidence for the actual GraphQL WebSocket upgrade and
//! connection_init/operation authority flow, with real native Channel CAS.
use super::{GRAPHQL_WS_PATH, WS_AUTHORITY_CHANGED_REASON, WS_CLOSE_UNAUTHORIZED};
use crate::{
    auth::{encode_access_token, test_auth_config},
    common::settings::RustokSettings,
    graphql::schema::{AppSchema, Mutation, Query, Subscription},
    middleware::{locale, tenant},
    models::{sessions, tenants, users},
    services::{
        server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
        stop_handle::HttpShutdown,
    },
};
use async_graphql::Schema;
use axum::Extension;
use futures_util::{SinkExt, StreamExt};
use rustok_api::{PortActor, PortContext, RuntimeLocale};
use rustok_cache::CacheService;
use rustok_channel::{ChannelService, CreateChannelInput, CreateChannelTargetInput};
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_WRITE_CLAIM, ChannelLocalePolicy, ReplaceChannelLocalePolicy,
    SharedChannelLocalePolicyPort,
};
use rustok_core::{ModuleRegistry, UserRole, UserStatus};
use rustok_migrations::SqliteTestMigrator;
use rustok_tenant_ports::TenantLocalePolicyPort;
use sea_orm::{ActiveModelTrait, Set};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use uuid::Uuid;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
const QUERY: &str =
    "{ currentTenant { id siteLanguageSelection { defaultLocale enabledLanguages { locale } } } }";
const IO_BUDGET: Duration = Duration::from_secs(10);

#[derive(Clone, Copy)]
struct Protocol {
    wire: &'static str,
    start: &'static str,
    data: &'static str,
}
const MODERN: Protocol = Protocol {
    wire: "graphql-transport-ws",
    start: "subscribe",
    data: "next",
};
const LEGACY: Protocol = Protocol {
    wire: "graphql-ws",
    start: "start",
    data: "data",
};

async fn send(socket: &mut Socket, value: Value) {
    tokio::time::timeout(
        IO_BUDGET,
        socket.send(Message::Text(value.to_string().into())),
    )
    .await
    .expect("bounded WebSocket send")
    .unwrap();
}

async fn receive(socket: &mut Socket) -> Message {
    tokio::time::timeout(IO_BUDGET, socket.next())
        .await
        .expect("bounded WebSocket receive")
        .expect("peer ended without expected frame")
        .expect("valid WebSocket frame")
}

async fn receive_json(socket: &mut Socket) -> Value {
    let message = receive(socket).await;
    let Message::Text(text) = message else {
        panic!("expected GraphQL JSON frame, observed {message:?}");
    };
    serde_json::from_str(text.as_str()).unwrap()
}

async fn connect(
    address: SocketAddr,
    host: &str,
    protocol: Protocol,
    tenant: &str,
    token: &str,
) -> Socket {
    let mut request = format!("ws://{address}{GRAPHQL_WS_PATH}")
        .into_client_request()
        .unwrap();
    // Connect to the private loopback listener but use the real host selector.
    request.headers_mut().insert("host", host.parse().unwrap());
    request
        .headers_mut()
        .insert("sec-websocket-protocol", protocol.wire.parse().unwrap());
    let (mut socket, response) = tokio::time::timeout(IO_BUDGET, connect_async(request))
        .await
        .expect("bounded WebSocket upgrade")
        .unwrap();
    assert_eq!(response.status().as_u16(), 101);
    assert_eq!(response.headers()["sec-websocket-protocol"], protocol.wire);
    send(
        &mut socket,
        json!({"type":"connection_init","payload":{
            "tenantSlug": tenant, "token": token, "locale": "fr-FR"
        }}),
    )
    .await;
    let ack = receive_json(&mut socket).await;
    assert_eq!(ack["type"], "connection_ack", "actual JWT init: {ack}");
    socket
}

fn operation(protocol: Protocol, id: &str) -> Value {
    json!({"type":protocol.start,"id":id,"payload":{"query":QUERY}})
}

async fn expect_selection(
    socket: &mut Socket,
    protocol: Protocol,
    id: &str,
    tenant_id: Uuid,
    locale: &str,
) {
    send(socket, operation(protocol, id)).await;
    let frame = receive_json(socket).await;
    assert_eq!(
        frame["type"], protocol.data,
        "actual GraphQL result: {frame}"
    );
    assert_eq!(frame["id"], id);
    assert_eq!(
        frame["payload"]["data"],
        json!({"currentTenant":{"id":tenant_id,"siteLanguageSelection":{
            "defaultLocale":locale,"enabledLanguages":[{"locale":locale}]
        }}}),
        "host's selected owner language snapshot"
    );
    assert!(
        frame["payload"].get("errors").is_none(),
        "unexpected GraphQL errors: {frame}"
    );
    let completed = receive_json(socket).await;
    assert_eq!(completed["type"], "complete");
    assert_eq!(completed["id"], id);
}

async fn expect_closed(socket: &mut Socket, protocol: Protocol) {
    // The authority may already have closed the connection while idle. If
    // not, this attempt must yield a close instead of any old projection.
    let _ = tokio::time::timeout(
        IO_BUDGET,
        socket.send(Message::Text(
            operation(protocol, "after-cas").to_string().into(),
        )),
    )
    .await;
    let frame = receive(socket).await;
    let Message::Close(Some(close)) = frame else {
        panic!("old WebSocket must close instead of yielding stale locale data: {frame:?}");
    };
    assert_eq!(u16::from(close.code), WS_CLOSE_UNAUTHORIZED);
    assert_eq!(close.reason.as_str(), WS_AUTHORITY_CHANGED_REASON);
}

#[tokio::test]
#[serial_test::serial]
async fn real_graphql_ws_channel_policy_change_closes_and_readmits() {
    let db = rustok_test_utils::db::setup_test_db_with_migrations::<SqliteTestMigrator>().await;
    let tenant =
        tenants::ActiveModel::new("Socket locale", &format!("ws-locale-{}", Uuid::new_v4()))
            .insert(&db)
            .await
            .unwrap();
    let tenant_id = tenant.id;
    let mut user = users::ActiveModel::new(
        tenant_id,
        &format!("{}@example.test", Uuid::new_v4()),
        "hash",
    );
    user.status = Set(UserStatus::Active);
    let user = user.insert(&db).await.unwrap();
    let session = sessions::ActiveModel::new(
        tenant_id,
        user.id,
        "fixture-refresh-hash".into(),
        chrono::Utc::now() + chrono::Duration::hours(1),
        None,
        None,
    )
    .insert(&db)
    .await
    .unwrap();
    rustok_rbac::RbacRoleAssignmentDbWriter::assign_role_on(
        &db,
        tenant_id,
        user.id,
        UserRole::Customer,
    )
    .await
    .unwrap();

    let owner = ChannelService::new(db.clone());
    let port =
        rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
    let write_context = || {
        PortContext::new(
            tenant_id.to_string(),
            PortActor::user(user.id.to_string()),
            "en",
            "socket-locale-fixture",
        )
        .with_claim(CHANNEL_LOCALE_POLICY_WRITE_CLAIM)
        .with_deadline(Duration::from_secs(5))
    };
    let policy = |value| ChannelLocalePolicy::single(RuntimeLocale::new(value).unwrap());
    let mut configured = Vec::new();
    for (slug, host, language) in [
        ("web-fr", "fr.example.test", "fr-FR"),
        ("web-sr", "sr.example.test", "sr-Latn-RS"),
    ] {
        let channel = owner
            .create_channel(CreateChannelInput {
                tenant_id,
                slug: slug.into(),
                name: slug.into(),
                settings: None,
            })
            .await
            .unwrap();
        owner
            .add_target(
                channel.id,
                CreateChannelTargetInput {
                    target_type: "web_domain".into(),
                    value: host.into(),
                    is_primary: true,
                    settings: None,
                },
            )
            .await
            .unwrap();
        let projection = port
            .replace_publication_locale_policy(
                write_context(),
                channel.id,
                ReplaceChannelLocalePolicy {
                    expected_revision: 0,
                    policy: policy(language),
                },
            )
            .await
            .unwrap();
        configured.push(projection);
    }

    let mut settings = RustokSettings::default();
    settings.cache.mode = rustok_cache::CacheDeploymentMode::Memory;
    settings.rate_limit.enabled = false;
    let runtime = ServerRuntimeContext::new(db.clone(), settings);
    tenant::init_tenant_cache_infrastructure(&runtime, &CacheService::from_url(None))
        .await
        .unwrap();
    // No tenant locale fallback or fixture publication admission. The actual
    // owner selects the connection's language; Tenant is only project scope.
    runtime.shared_insert::<Option<Arc<dyn TenantLocalePolicyPort>>>(None);
    runtime.shared_insert::<Option<SharedChannelLocalePolicyPort>>(Some(port.clone()));
    let auth_config = test_auth_config("fixture-socket-locale-signing-key".into());
    let token = encode_access_token(
        &auth_config,
        user.id,
        tenant_id,
        UserRole::Customer,
        session.id,
    )
    .unwrap();
    let auth = ServerAuthRuntime::new(runtime.clone(), auth_config);

    // Use the real merged schema and currentTenant resolver, but no unrelated
    // module initialization or HTTP credential middleware: WS connection_init
    // performs the real signed-token/session/RBAC admission.
    let schema: AppSchema = Schema::build(
        Query::default(),
        Mutation::default(),
        Subscription::default(),
    )
    .finish();
    let router = super::router()
        .layer(Extension(ModuleRegistry::new()))
        .layer(Extension(Arc::new(schema)))
        .with_state(auth);
    let shutdown = HttpShutdown::ensure(&runtime);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let stopping = shutdown.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move { stopping.wait().await })
        .await
        .unwrap();
    });

    let mut fr = connect(address, "fr.example.test", MODERN, &tenant.slug, &token).await;
    let mut sr = connect(address, "sr.example.test", LEGACY, &tenant.slug, &token).await;
    expect_selection(&mut fr, MODERN, "before", tenant_id, "fr-FR").await;
    expect_selection(&mut sr, LEGACY, "before", tenant_id, "sr-Latn-RS").await;

    let generation = rustok_channel::read_resolution_invalidation_generation(&db)
        .await
        .unwrap();
    // The native CAS intentionally has NO local notification; this models a
    // missed/remote notification without bypassing the actual durable writer.
    // The socket must enforce the durable authority before sending more data.
    let replacement = ReplaceChannelLocalePolicy {
        expected_revision: configured[0].configuration.revision,
        policy: policy("ja"),
    };
    let changed = port
        .replace_publication_locale_policy(
            write_context(),
            configured[0].channel_id,
            replacement.clone(),
        )
        .await
        .unwrap();
    changed
        .verify_replacement(tenant_id, configured[0].channel_id, &replacement)
        .unwrap();
    assert!(
        rustok_channel::read_resolution_invalidation_generation(&db)
            .await
            .unwrap()
            > generation
    );
    // The generation fence is global, so both old sockets may not continue,
    // even though the second Channel's policy is unchanged.
    expect_closed(&mut fr, MODERN).await;
    expect_closed(&mut sr, LEGACY).await;
    drop(fr);
    drop(sr);

    let mut fr = connect(address, "fr.example.test", MODERN, &tenant.slug, &token).await;
    let mut sr = connect(address, "sr.example.test", LEGACY, &tenant.slug, &token).await;
    expect_selection(&mut fr, MODERN, "fresh", tenant_id, "ja").await;
    expect_selection(&mut sr, LEGACY, "fresh", tenant_id, "sr-Latn-RS").await;
    assert_eq!(
        locale::tenant_locale_cache_stats(&runtime).await.db_queries,
        0
    );

    // A failed stale CAS is not a new authority generation. The new sockets
    // must still serve the correct policy on a subsequent operation.
    let stale = port
        .replace_publication_locale_policy(write_context(), configured[0].channel_id, replacement)
        .await
        .unwrap_err();
    assert_eq!(stale.code, "channel.locale_policy_stale");
    expect_selection(&mut fr, MODERN, "after-denied", tenant_id, "ja").await;
    expect_selection(&mut sr, LEGACY, "after-denied", tenant_id, "sr-Latn-RS").await;

    // Real close/drain, no detached connection tasks.
    fr.close(None).await.unwrap();
    sr.close(None).await.unwrap();
    drop(fr);
    drop(sr);
    assert!(shutdown.drain_websockets(IO_BUDGET).await);
    tokio::time::timeout(IO_BUDGET, server)
        .await
        .expect("bounded loopback server shutdown")
        .unwrap();
}

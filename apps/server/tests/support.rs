use rustok_auth::{AuthConfig, build_auth_config_from_document};
#[path = "../../../crates/modules/rustok-auth/tests/support/jwt_keyring.rs"]
mod auth_jwt_fixture;
use self::auth_jwt_fixture::JwtKeyringFixture;

/// Build a fresh four-purpose RSA runtime for one isolated server test store.
/// The MAC root is fixed test-only material and is independent of all RSA keys.
pub fn test_auth_config() -> AuthConfig {
    let fixture = JwtKeyringFixture::generate().expect("generate isolated RSA JWT fixture");
    let document = fixture.document(1).to_string();
    let (_, config) = build_auth_config_from_document(
        "test-only-independent-mac-root-with-at-least-32-bytes".to_string(),
        900,
        Default::default(),
        document.as_bytes(),
    )
    .expect("prepare four independent RS256 purpose rings");
    config
}

#[allow(
    dead_code,
    reason = "only some integration fixtures exercise event writes"
)]
pub fn outbox_test_context(
    db: sea_orm::DatabaseConnection,
    settings: rustok_server::common::settings::RustokSettings,
) -> rustok_server::services::server_runtime_context::ServerRuntimeContext {
    let transport: std::sync::Arc<dyn rustok_core::events::EventTransport> =
        std::sync::Arc::new(rustok_outbox::OutboxTransport::new(db.clone()));
    let ctx =
        rustok_server::services::server_runtime_context::ServerRuntimeContext::new(db, settings);
    ctx.shared_insert(transport);
    ctx
}

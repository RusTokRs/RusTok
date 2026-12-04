use chrono::{Duration, Utc};
use rustok_auth::CredentialAuthority;
use sea_orm::{ActiveModelTrait, DatabaseConnection, EntityTrait, Set};
use uuid::Uuid;

use crate::auth::{AuthConfig, hash_refresh_token};
use crate::models::{_entities::session_refresh_history, sessions, users};

// These isolated SQLite tests intentionally simulate elapsed time without
// waiting for the replay grace period. Restore the exact production
// trigger within the fixture transaction; no runtime bypass exists.
pub(super) async fn age_history_fixture(
    db: &sea_orm::DatabaseConnection,
    history: session_refresh_history::ActiveModel,
) {
    let tx = db.begin().await.unwrap();
    let trigger = tx.query_one_raw(sea_orm::Statement::from_string(
        sea_orm::DatabaseBackend::Sqlite,
        "SELECT sql FROM sqlite_master WHERE type = 'trigger' AND name = 'trg_session_history_immutable_update'",
    )).await.unwrap().unwrap().try_get::<String>("", "sql").unwrap();
    tx.execute_unprepared("DROP TRIGGER trg_session_history_immutable_update")
        .await
        .unwrap();
    history.update(&tx).await.unwrap();
    tx.execute_unprepared(&trigger).await.unwrap();
    tx.commit().await.unwrap();
}

// Fixtures use the same storage rotation effect as production, even
// when deliberately constructing historical or future clock evidence.
pub(super) async fn rotated_session_fixture(
    db: &sea_orm::DatabaseConnection,
    user: &users::Model,
    previous_digest: String,
    current_digest: String,
    at: chrono::DateTime<Utc>,
) -> sessions::Model {
    let mut birth = sessions::ActiveModel::new(
        user.tenant_id,
        user.id,
        previous_digest.clone(),
        Utc::now() + Duration::hours(1),
        None,
        None,
    );
    birth.created_at = Set((at.min(Utc::now()) - Duration::minutes(1)).into());
    birth.updated_at = birth.created_at.clone();
    let original = birth.insert(db).await.expect("session birth");
    let mut next: sessions::ActiveModel = original.into();
    next.token_hash = Set(current_digest);
    next.previous_token_hash = Set(Some(previous_digest));
    next.previous_token_revoked_at = Set(Some(at.into()));
    next.last_used_at = Set(Some(at.into()));
    next.updated_at = Set(at.into());
    next.update(db).await.expect("fixture rotation")
}

pub(super) fn test_auth_config(
    secret: &str,
    access_expiration: u64,
    refresh_expiration: u64,
) -> AuthConfig {
    // Each isolated test gets independent RSA purpose keys and a distinct
    // independent MAC root; tests sharing a runtime clone this config.
    crate::auth::test_auth_config(format!("{secret}:test-only-secret-padding-for-length"))
        .with_expiration(access_expiration, refresh_expiration)
        .expect("valid test expiration policy")
        .with_issuer("rustok-test")
        .expect("valid test issuer")
        .with_audience("rustok-test")
        .expect("valid test audience")
}

pub(super) fn unleased_test_auth_config(secret: &str) -> AuthConfig {
    let (config, _publisher) = test_auth_config(secret, 3600, 3600)
        .into_cluster_jwt(1)
        .expect("prepare valid RS256 runtime without granting a lease");
    config
}

pub(super) async fn profile_authority(
    db: &sea_orm::DatabaseConnection,
    user: &users::Model,
) -> rustok_auth::CredentialAuthority {
    let session = sessions::ActiveModel::new(
        user.tenant_id,
        user.id,
        crate::auth::hash_refresh_token(&Uuid::new_v4().to_string()),
        Utc::now() + Duration::hours(1),
        None,
        None,
    )
    .insert(db)
    .await
    .expect("profile session");
    rustok_auth::CredentialAuthority::DirectSession {
        session_id: session.id,
        expires_at: Utc::now() + Duration::minutes(5),
        recovery_revision: user.recovery_revision,
    }
}

pub(super) fn revocation_authority(
    user: &users::Model,
    session_id: Uuid,
) -> rustok_auth::CredentialAuthority {
    rustok_auth::CredentialAuthority::DirectSession {
        session_id,
        expires_at: Utc::now() + Duration::minutes(5),
        recovery_revision: user.recovery_revision,
    }
}

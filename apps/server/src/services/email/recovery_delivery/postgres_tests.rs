//! Explicit acceptance candidates using disposable PostgreSQL databases.
use super::*;
use crate::common::settings::RustokSettings;
use crate::models::tenants;
use crate::services::event_bus::outbox_test_context;
use futures_util::FutureExt;
use rustok_api::locale::RuntimeLocale;
use rustok_auth::recovery_email::{
    RecoveryEmailListener, RecoveryEmailListenerBinding, RecoveryEmailRecoveryCursor,
    RecoveryEmailRequest, admit_recovery_email_intent,
};
use rustok_core::events::{EventHandler, TransactionalEventBus};
use rustok_events::{AuthRecoveryEmailEvent, ContractEventEnvelope, ContractEventPayload};
use rustok_migrations::Migrator;
use rustok_test_utils::{
    assert_postgres_url, connect_postgres, create_postgres_database,
    drop_postgres_database_if_exists, postgres_database_url, unique_postgres_database_name,
};
use sea_orm::{ActiveModelTrait, ConnectionTrait, DatabaseConnection, DbBackend, EntityTrait, Statement};
use sea_orm_migration::MigratorTrait;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

async fn with_database<F, Fut>(test: F) -> TestResult<()>
where
    F: FnOnce(DatabaseConnection, DatabaseConnection) -> Fut,
    Fut: Future<Output = TestResult<()>>,
{
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")
        .map_err(|_| "set RUSTOK_MIGRATION_SMOKE_ADMIN_URL to an isolated PostgreSQL server")?;
    assert_postgres_url(&admin_url);
    let admin = connect_postgres(&admin_url).await?;
    let name = unique_postgres_database_name("rustok_recovery_email");
    let url = postgres_database_url(&admin_url, &name);
    create_postgres_database(&admin, &name).await?;
    let run = async {
        let writer = connect_postgres(&url).await?;
        Migrator::up(&writer, None).await?;
        let reader = connect_postgres(&url).await?;
        let result = AssertUnwindSafe(test(writer.clone(), reader.clone())).catch_unwind().await;
        writer.close().await?;
        reader.close().await?;
        match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    };
    let result = AssertUnwindSafe(run).catch_unwind().await;
    let cleanup = drop_postgres_database_if_exists(&admin, &name).await;
    admin.close().await?;
    cleanup?;
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

async fn subject(db: &DatabaseConnection, address: &str) -> TestResult<users::Model> {
    let tenant = tenants::ActiveModel::new("Recovery acceptance", "recovery-acceptance")
        .insert(db).await?;
    Ok(users::ActiveModel::new(tenant.id, address, "test-only-password-hash")
        .insert(db).await?)
}

async fn request(
    db: &DatabaseConnection,
    user: &users::Model,
    purpose: RecoveryEmailPurpose,
) -> TestResult<RecoveryEmailRequest> {
    Ok(RecoveryEmailRequest {
        tenant_id: user.tenant_id,
        user_id: user.id,
        recovery_revision: user.recovery_revision,
        purpose,
        locale: RuntimeLocale::new("ru-RU")?,
        requested_at: rustok_auth::application_clock::admit_now(db).await?
            - chrono::Duration::seconds(120),
    })
}

async fn admit(
    ctx: &ServerRuntimeContext,
    user: &users::Model,
    purpose: RecoveryEmailPurpose,
) -> TestResult<Uuid> {
    let events = crate::services::event_bus::transactional_event_bus_from_context(ctx);
    let request = request(ctx.db(), user, purpose).await?;
    Ok(admit_recovery_email_intent(ctx.db(), &events, request)
        .await?.ok_or("eligible intent was not admitted")?)
}

async fn envelope(db: &DatabaseConnection, id: Uuid) -> TestResult<ContractEventEnvelope> {
    let row = rustok_outbox::SysEvents::find_by_id(id).one(db).await?
        .ok_or("committed intent has no matching Events row")?;
    let envelope: ContractEventEnvelope = serde_json::from_value(row.payload)?;
    assert_eq!(envelope.id(), id);
    assert!(matches!(envelope.payload()?, ContractEventPayload::AuthRecoveryEmail(
        AuthRecoveryEmailEvent { intent_id }
    ) if intent_id == id));
    Ok(envelope)
}

async fn state(db: &DatabaseConnection, id: Uuid) -> TestResult<(String, i32)> {
    let row = db.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT status, attempt FROM auth_recovery_email_intents WHERE id = $1",
        [id.into()],
    )).await?.ok_or("missing committed recovery intent")?;
    Ok((row.try_get("", "status")?, row.try_get("", "attempt")?))
}

#[derive(Default)]
struct UnknownDelivery(AtomicUsize);

#[async_trait]
impl RecoveryEmailDelivery for UnknownDelivery {
    async fn deliver(&self, _: &RecoveryEmailAttempt) -> RecoveryEmailOutcome {
        self.0.fetch_add(1, Ordering::SeqCst);
        RecoveryEmailOutcome::Unknown
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated PostgreSQL admin URL"]
async fn recovery_postgres_acceptance_atomic_restart_and_duplicate() -> TestResult<()> {
    with_database(|writer, reader| async move {
        let user = subject(&writer, "recovery@example.test").await?;
        let producer = outbox_test_context(writer.clone(), RustokSettings::default());
        let denied = request(&writer, &user, RecoveryEmailPurpose::PasswordReset).await?;
        assert!(admit_recovery_email_intent(&writer, &TransactionalEventBus::read_only(), denied)
            .await.is_err());
        let row = reader.query_one_raw(Statement::from_string(
            DbBackend::Postgres, "SELECT COUNT(*) AS total FROM auth_recovery_email_intents",
        )).await?.ok_or("missing count")?;
        assert_eq!(row.try_get::<i64>("", "total")?, 0);

        let pending = admit(&producer, &user, RecoveryEmailPurpose::EmailVerification).await?;
        let uncertain = admit(&producer, &user, RecoveryEmailPurpose::PasswordReset).await?;
        let pending_event = envelope(&reader, pending).await?;
        let unknown_event = envelope(&reader, uncertain).await?;
        assert_eq!(pending_event.tenant_id(), user.tenant_id);
        assert_eq!(state(&reader, pending).await?, ("pending".into(), 0));
        drop(producer);

        let delivery = Arc::new(UnknownDelivery::default());
        let first = RecoveryEmailListener::new(writer.clone(), RecoveryEmailListenerBinding(delivery.clone()));
        let second = RecoveryEmailListener::new(reader.clone(), RecoveryEmailListenerBinding(delivery.clone()));
        let (a, b) = tokio::join!(first.handle_contract(&unknown_event), second.handle_contract(&unknown_event));
        a?;
        b?;
        assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
        assert_eq!(state(&reader, uncertain).await?, ("reconciliation_required".into(), 1));
        drop(first);
        drop(second);

        let consumer = ServerRuntimeContext::new(reader.clone(), RustokSettings::default());
        let config = crate::auth::test_auth_config("postgres-recovery-acceptance-test".to_string());
        let listener = RecoveryEmailListener::new(reader.clone(), recovery_email_listener_binding(&consumer, config));
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        assert!(listener.recover_one(&mut cursor).await?);
        assert_eq!(state(&reader, pending).await?, ("cancelled".into(), 1));
        listener.handle_contract(&pending_event).await?;
        listener.handle_contract(&unknown_event).await?;
        assert!(!listener.recover_one(&mut cursor).await?);
        assert_eq!(state(&reader, uncertain).await?, ("reconciliation_required".into(), 1));
        assert_eq!(state(&reader, pending).await?, ("cancelled".into(), 1));
        Ok(())
    }).await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL and explicitly configured controlled TLS SMTP sink"]
async fn recovery_postgres_acceptance_real_smtp() -> TestResult<()> {
    // Do not inherit production mail settings or silently skip missing inputs.
    let recipient = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_RECIPIENT")?;
    let mut settings = RustokSettings::default();
    settings.email.enabled = true;
    settings.email.smtp.host = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_HOST")?;
    settings.email.smtp.port = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_PORT")?.parse()?;
    settings.email.smtp.username = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_USERNAME").unwrap_or_default();
    settings.email.smtp.password = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_PASSWORD").unwrap_or_default();
    settings.email.from = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_FROM")?;
    settings.email.reset_base_url = "https://recovery.example.test/reset-password".into();
    with_database(|writer, reader| async move {
        let user = subject(&writer, &recipient).await?;
        let producer = outbox_test_context(writer, RustokSettings::default());
        let reset = admit(&producer, &user, RecoveryEmailPurpose::PasswordReset).await?;
        let verify = admit(&producer, &user, RecoveryEmailPurpose::EmailVerification).await?;
        let reset_event = envelope(&reader, reset).await?;
        let verify_event = envelope(&reader, verify).await?;
        drop(producer);

        let consumer = ServerRuntimeContext::new(reader.clone(), settings);
        let config = crate::auth::test_auth_config("smtp-recovery-acceptance-test".to_string());
        let listener = RecoveryEmailListener::new(reader.clone(), recovery_email_listener_binding(&consumer, config));
        let mut cursor = RecoveryEmailRecoveryCursor::default();
        assert!(listener.recover_one(&mut cursor).await?);
        assert!(listener.recover_one(&mut cursor).await?);
        for (id, event) in [(reset, reset_event), (verify, verify_event)] {
            assert_eq!(state(&reader, id).await?, ("accepted".into(), 1));
            listener.handle_contract(&event).await?;
            assert_eq!(state(&reader, id).await?, ("accepted".into(), 1));
        }
        assert!(!listener.recover_one(&mut cursor).await?);
        Ok(())
    }).await
}

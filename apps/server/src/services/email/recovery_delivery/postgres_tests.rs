//! Explicit acceptance candidates using disposable PostgreSQL databases.
use super::*;
use crate::common::settings::RustokSettings;
use crate::models::tenants;
use crate::services::app_lifecycle::start_events_acceptance_delivery;
use crate::services::event_bus::with_events_acceptance_runtime;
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
    assert_postgres_url, connect_postgres,
    postgres_fixture::{PostgresDatabase, with_postgres_database},
    unique_postgres_database_name,
};
use sea_orm::{
    ActiveModelTrait, ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait,
};
use sea_orm_migration::MigratorTrait;
use std::collections::HashSet;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

type TestResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

async fn with_database<F, Fut>(test: F) -> TestResult<()>
where
    F: FnOnce(DatabaseConnection, DatabaseConnection, String, Option<PostgresDatabase>) -> Fut
        + Send
        + 'static,
    Fut: Future<Output = TestResult<()>> + Send + 'static,
{
    // A selected Events profile can require externally prepared durable
    // infrastructure. The same tests accept a fresh, explicitly dedicated
    // database for that fixture; never migrate or drop it here.
    if let Some(url) = std::env::var_os("RUSTOK_EVENTS_ACCEPTANCE_DATABASE_URL") {
        let url = url
            .into_string()
            .map_err(|_| "invalid Events acceptance database URL")?;
        assert_postgres_url(&url);
        let writer = connect_postgres(&url).await?;
        let row = writer
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_database() AS name",
            ))
            .await?
            .ok_or("missing database identity")?;
        let name: String = row.try_get("", "name")?;
        if !name.starts_with("rustok_recovery_email") {
            return Err(
                "Events acceptance database must be dedicated and named rustok_recovery_email*"
                    .into(),
            );
        }
        let count = writer
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS total FROM auth_recovery_email_intents",
            ))
            .await?
            .ok_or("missing recovery intent count")?;
        if count.try_get::<i64>("", "total")? != 0 {
            return Err("prepare a fresh Events acceptance database for each invocation".into());
        }
        let reader = connect_postgres(&url).await?;
        let result = AssertUnwindSafe(test(writer.clone(), reader.clone(), url, None))
            .catch_unwind()
            .await;
        writer.close().await?;
        reader.close().await?;
        return match result {
            Ok(result) => result,
            Err(panic) => std::panic::resume_unwind(panic),
        };
    }
    let admin_url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")
        .map_err(|_| "set RUSTOK_MIGRATION_SMOKE_ADMIN_URL to an isolated PostgreSQL server")?;
    assert_postgres_url(&admin_url);
    let name = unique_postgres_database_name("rustok_recovery_email");
    with_postgres_database(&admin_url, &name, move |fixture| async move {
        let writer = fixture.connection();
        Migrator::up(&writer, None).await?;
        let reader = fixture.connect().await?;
        let completion = fixture.require_external_completion();
        test(
            writer,
            reader,
            fixture.url().to_owned(),
            Some(fixture.clone()),
        )
        .await?;
        // Every successful acceptance callback completed its owner-runtime shutdown.
        completion.confirm();
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    })
    .await?;
    Ok(())
}

async fn subject(db: &DatabaseConnection, address: &str) -> TestResult<users::Model> {
    let tenant = tenants::ActiveModel::new("Recovery acceptance", "recovery-acceptance")
        .insert(db)
        .await?;
    Ok(
        users::ActiveModel::new(tenant.id, address, "test-only-password-hash")
            .insert(db)
            .await?,
    )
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
        .await?
        .ok_or("eligible intent was not admitted")?)
}

// Duplicate wakeup stimulus only. Initial delivery is always observed from
// the selected Events runtime, never reconstructed from a transport table.
fn duplicate_envelope(tenant: Uuid, id: Uuid) -> TestResult<ContractEventEnvelope> {
    Ok(ContractEventEnvelope::new_with_envelope_id(
        id,
        tenant,
        None,
        AuthRecoveryEmailEvent { intent_id: id },
    )?)
}

fn events_settings(mut settings: RustokSettings) -> TestResult<RustokSettings> {
    if let Some(path) = std::env::var_os("RUSTOK_EVENTS_ACCEPTANCE_SETTINGS_PATH") {
        settings.events = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    }
    settings.runtime.host_mode = crate::common::settings::RuntimeHostMode::Worker;
    Ok(settings)
}

type Observed = Arc<Mutex<HashSet<(Uuid, Uuid)>>>;

struct ObservedRecovery {
    inner: RecoveryEmailListener,
    observed: Observed,
}

#[async_trait]
impl EventHandler for ObservedRecovery {
    fn name(&self) -> &'static str {
        self.inner.name()
    }
    fn handles(&self, event: &rustok_events::DomainEvent) -> bool {
        self.inner.handles(event)
    }
    async fn handle(
        &self,
        event: &rustok_events::EventEnvelope,
    ) -> rustok_core::events::HandlerResult {
        self.inner.handle(event).await
    }
    fn handles_contract(&self, payload: &ContractEventPayload) -> bool {
        self.inner.handles_contract(payload)
    }
    async fn handle_contract(
        &self,
        event: &ContractEventEnvelope,
    ) -> rustok_core::events::HandlerResult {
        let ContractEventPayload::AuthRecoveryEmail(payload) = event
            .payload()
            .map_err(|_| rustok_core::Error::External("invalid recovery envelope".into()))?
        else {
            return Err(rustok_core::Error::External(
                "unexpected recovery event family".into(),
            ));
        };
        if event.id() != payload.intent_id {
            return Err(rustok_core::Error::External(
                "recovery event identity mismatch".into(),
            ));
        }
        self.inner.handle_contract(event).await?;
        self.observed
            .lock()
            .expect("acceptance observation lock")
            .insert((event.tenant_id(), event.id()));
        Ok(())
    }
}

async fn start_delivery(
    ctx: &ServerRuntimeContext,
    binding: RecoveryEmailListenerBinding,
) -> TestResult<Observed> {
    let observed = Observed::default();
    start_events_acceptance_delivery(
        ctx,
        ObservedRecovery {
            inner: RecoveryEmailListener::new(ctx.db_clone(), binding),
            observed: observed.clone(),
        },
    )
    .await?;
    Ok(observed)
}

async fn await_delivery(observed: &Observed, tenant: Uuid, id: Uuid) -> TestResult<()> {
    tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            if observed
                .lock()
                .expect("acceptance observation lock")
                .contains(&(tenant, id))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .map_err(|_| "selected Events runtime did not complete the recovery wakeup")?;
    Ok(())
}

async fn state(db: &DatabaseConnection, id: Uuid) -> TestResult<(String, i32)> {
    let row = db
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT status, attempt FROM auth_recovery_email_intents WHERE id = $1",
            [id.into()],
        ))
        .await?
        .ok_or("missing committed recovery intent")?;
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
#[ignore = "requires isolated PostgreSQL and selected Events fixture"]
async fn recovery_postgres_acceptance_atomic_restart_and_duplicate() -> TestResult<()> {
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, "recovery@example.test").await?;
        let ctx =
            ServerRuntimeContext::new(writer.clone(), events_settings(RustokSettings::default())?);
        with_events_acceptance_runtime(&ctx, || async {
            let denied = request(&writer, &user, RecoveryEmailPurpose::PasswordReset).await?;
            assert!(
                admit_recovery_email_intent(&writer, &TransactionalEventBus::read_only(), denied)
                    .await
                    .is_err()
            );
            let row = reader
                .query_one_raw(Statement::from_string(
                    DbBackend::Postgres,
                    "SELECT COUNT(*) AS total FROM auth_recovery_email_intents",
                ))
                .await?
                .ok_or("missing count")?;
            assert_eq!(row.try_get::<i64>("", "total")?, 0);

            let pending = admit(&ctx, &user, RecoveryEmailPurpose::EmailVerification).await?;
            let uncertain = admit(&ctx, &user, RecoveryEmailPurpose::PasswordReset).await?;
            assert_eq!(state(&reader, pending).await?, ("pending".into(), 0));
            assert_eq!(state(&reader, uncertain).await?, ("pending".into(), 0));

            // Duplicate owner observations race on independent DB pools.
            let event = duplicate_envelope(user.tenant_id, uncertain)?;
            let delivery = Arc::new(UnknownDelivery::default());
            let first = RecoveryEmailListener::new(
                writer.clone(),
                RecoveryEmailListenerBinding(delivery.clone()),
            );
            let second = RecoveryEmailListener::new(
                reader.clone(),
                RecoveryEmailListenerBinding(delivery.clone()),
            );
            let (a, b) = tokio::join!(
                first.handle_contract(&event),
                second.handle_contract(&event)
            );
            a?;
            b?;
            assert_eq!(delivery.0.load(Ordering::SeqCst), 1);
            assert_eq!(
                state(&reader, uncertain).await?,
                ("reconciliation_required".into(), 1)
            );

            // The original committed events still travel through Events.
            let config = crate::auth::test_auth_config("postgres-recovery-acceptance-test".into());
            let binding = recovery_email_listener_binding(&ctx, config);
            let observed = start_delivery(&ctx, binding.clone()).await?;
            await_delivery(&observed, user.tenant_id, pending).await?;
            await_delivery(&observed, user.tenant_id, uncertain).await?;
            assert_eq!(state(&reader, pending).await?, ("cancelled".into(), 1));
            assert_eq!(
                state(&reader, uncertain).await?,
                ("reconciliation_required".into(), 1)
            );
            let listener = RecoveryEmailListener::new(reader.clone(), binding);
            let mut cursor = RecoveryEmailRecoveryCursor::default();
            assert!(!listener.recover_one(&mut cursor).await?);
            Ok(())
        })
        .await
    })
    .await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL, selected Events fixture and controlled TLS SMTP sink"]
async fn recovery_postgres_acceptance_real_smtp() -> TestResult<()> {
    let (settings, recipient) = controlled_smtp_settings()?;
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, &recipient).await?;
        let ctx = ServerRuntimeContext::new(writer, events_settings(settings)?);
        with_events_acceptance_runtime(&ctx, || async {
            let reset = admit(&ctx, &user, RecoveryEmailPurpose::PasswordReset).await?;
            let verify = admit(&ctx, &user, RecoveryEmailPurpose::EmailVerification).await?;
            let config = crate::auth::test_auth_config("smtp-recovery-acceptance-test".into());
            let binding = recovery_email_listener_binding(&ctx, config);
            let observed = start_delivery(&ctx, binding.clone()).await?;
            let listener = RecoveryEmailListener::new(reader.clone(), binding);
            for id in [reset, verify] {
                await_delivery(&observed, user.tenant_id, id).await?;
                assert_eq!(state(&reader, id).await?, ("accepted".into(), 1));
                listener
                    .handle_contract(&duplicate_envelope(user.tenant_id, id)?)
                    .await?;
                assert_eq!(state(&reader, id).await?, ("accepted".into(), 1));
            }
            let mut cursor = RecoveryEmailRecoveryCursor::default();
            assert!(!listener.recover_one(&mut cursor).await?);
            Ok(())
        })
        .await
    })
    .await
}

fn controlled_smtp_settings() -> TestResult<(RustokSettings, String)> {
    // Do not inherit production mail settings or silently skip missing inputs.
    let recipient = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_RECIPIENT")?;
    let mut settings = RustokSettings::default();
    settings.email.enabled = true;
    settings.email.smtp.host = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_HOST")?;
    settings.email.smtp.port = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_PORT")?.parse()?;
    settings.email.smtp.username =
        std::env::var("RUSTOK_RECOVERY_TEST_SMTP_USERNAME").unwrap_or_default();
    settings.email.smtp.password =
        std::env::var("RUSTOK_RECOVERY_TEST_SMTP_PASSWORD").unwrap_or_default();
    settings.email.from = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_FROM")?;
    settings.email.reset_base_url = "https://recovery.example.test/reset-password".into();
    Ok((settings, recipient))
}

// Start the production owner worker, owned and drained by the same host
// lifecycle as the selected Events runtime. No manually driven recovery loop.
fn start_owner_recovery(
    ctx: &ServerRuntimeContext,
    binding: RecoveryEmailListenerBinding,
) -> TestResult<()> {
    use crate::services::email::{RecoveryEmailWorkerHandle, spawn_recovery_email_worker};
    use crate::services::stop_handle::StopHandle;
    if ctx.shared_contains::<RecoveryEmailWorkerHandle>() {
        return Err("owner recovery worker already started".into());
    }
    ctx.require_runtime_worker::<RecoveryEmailWorkerHandle>();
    let stop = StopHandle::ensure(ctx);
    ctx.shared_insert(spawn_recovery_email_worker(
        ctx.db_clone(),
        binding,
        stop.subscribe(),
    ));
    Ok(())
}

async fn await_owner_recovery(
    ctx: &ServerRuntimeContext,
    db: &DatabaseConnection,
    id: Uuid,
    expected: (&str, i32),
    budget: Duration,
) -> TestResult<()> {
    use crate::services::email::RecoveryEmailWorkerHandle;
    tokio::time::timeout(budget, async {
        loop {
            if ctx
                .shared_map::<RecoveryEmailWorkerHandle, _>(RecoveryEmailWorkerHandle::is_finished)
                != Some(false)
            {
                return Err("owner recovery worker is missing or stopped".into());
            }
            if state(db, id).await? == (expected.0.to_owned(), expected.1) {
                return Ok::<(), Box<dyn std::error::Error + Send + Sync>>(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .map_err(|_| "owner recovery worker did not reach the expected state before deadline")?
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL, selected Events fixture and controlled TLS SMTP fault mode"]
async fn recovery_postgres_acceptance_smtp_faults_through_events() -> TestResult<()> {
    let mode = std::env::var("RUSTOK_RECOVERY_TEST_SMTP_FAULT")?;
    let expected = match mode.as_str() {
        "temporary_refusal" => "retryable_refusal",
        "permanent_refusal" => "terminal_refusal",
        "lost_ack" => "reconciliation_required",
        _ => return Err("invalid RUSTOK_RECOVERY_TEST_SMTP_FAULT".into()),
    };
    let (settings, recipient) = controlled_smtp_settings()?;
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, &recipient).await?;
        let ctx = ServerRuntimeContext::new(writer, events_settings(settings)?);
        with_events_acceptance_runtime(&ctx, || async {
            let id = admit(&ctx, &user, RecoveryEmailPurpose::PasswordReset).await?;
            let binding = recovery_email_listener_binding(
                &ctx, crate::auth::test_auth_config("smtp-fault-acceptance-test".into()),
            );
            let observed = start_delivery(&ctx, binding.clone()).await?;
            await_delivery(&observed, user.tenant_id, id).await?;
            assert_eq!(state(&reader, id).await?, (expected.into(), 1));
            let listener = RecoveryEmailListener::new(reader.clone(), binding.clone());
            listener.handle_contract(&duplicate_envelope(user.tenant_id, id)?).await?;
            assert_eq!(state(&reader, id).await?, (expected.into(), 1));
            if mode == "temporary_refusal" {
                let row = reader.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT next_attempt_at - settled_at AS delay FROM auth_recovery_email_intents WHERE id = $1",
                    [id.into()],
                )).await?.ok_or("missing retry schedule")?;
                assert_eq!(row.try_get::<i64>("", "delay")?, 30);
                start_owner_recovery(&ctx, binding)?;
                await_owner_recovery(&ctx, &reader, id, (expected, 2), Duration::from_secs(55)).await?;
            } else {
                let mut cursor = RecoveryEmailRecoveryCursor::default();
                assert!(!listener.recover_one(&mut cursor).await?);
            }
            Ok(())
        }).await
    }).await
}

// Test-only process exit after real SMTP acceptance, before owner settlement.
struct ExitAfterSmtpAcceptance {
    inner: RecoveryEmailListenerBinding,
    tenant: Uuid,
    intent: Uuid,
}

#[async_trait]
impl RecoveryEmailDelivery for ExitAfterSmtpAcceptance {
    async fn deliver(&self, attempt: &RecoveryEmailAttempt) -> RecoveryEmailOutcome {
        // A foreign/stale event or a retry must not count as evidence that
        // the intended first submission reached the SMTP boundary.
        if attempt.tenant_id() != self.tenant
            || attempt.intent_id() != self.intent
            || attempt.ordinal() != 1
        {
            std::process::exit(75);
        }
        let code = if self.inner.0.deliver(attempt).await == RecoveryEmailOutcome::SmtpAccepted {
            73
        } else {
            74
        };
        std::process::exit(code);
    }
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL, selected Events fixture and accepting TLS SMTP; spawns a subprocess"]
async fn recovery_postgres_acceptance_process_loss_after_smtp() -> TestResult<()> {
    let (settings, recipient) = controlled_smtp_settings()?;
    let settings = events_settings(settings)?;
    if let Some(url) = std::env::var_os("RUSTOK_RECOVERY_TEST_CHILD_DATABASE_URL") {
        let url = url
            .into_string()
            .map_err(|_| "invalid child database URL")?;
        let id: Uuid = std::env::var("RUSTOK_RECOVERY_TEST_CHILD_INTENT")?.parse()?;
        let tenant: Uuid = std::env::var("RUSTOK_RECOVERY_TEST_CHILD_TENANT")?.parse()?;
        assert_postgres_url(&url);
        let db = connect_postgres(&url).await?;
        let row = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_database() AS name",
            ))
            .await?
            .ok_or("missing child database identity")?;
        if !row
            .try_get::<String>("", "name")?
            .starts_with("rustok_recovery_email")
        {
            return Err("SMTP acceptance subprocess requires a dedicated recovery database".into());
        }
        let row = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT tenant_id FROM auth_recovery_email_intents WHERE id = $1",
                [id.into()],
            ))
            .await?
            .ok_or("missing child recovery intent")?;
        assert_eq!(row.try_get::<Uuid>("", "tenant_id")?, tenant);
        assert_eq!(state(&db, id).await?, ("pending".into(), 0));
        let ctx = ServerRuntimeContext::new(db, settings);
        return with_events_acceptance_runtime(&ctx, || async {
            let binding = recovery_email_listener_binding(
                &ctx,
                crate::auth::test_auth_config("smtp-process-loss-acceptance-test".into()),
            );
            let observed = start_delivery(
                &ctx,
                RecoveryEmailListenerBinding(Arc::new(ExitAfterSmtpAcceptance {
                    inner: binding,
                    tenant,
                    intent: id,
                })),
            )
            .await?;
            await_delivery(&observed, tenant, id).await?;
            Err("child returned without reaching the SMTP acceptance boundary".into())
        })
        .await;
    }

    with_database(move |writer, reader, url, fixture| async move {
        let user = subject(&writer, &recipient).await?;
        let producer = ServerRuntimeContext::new(writer, settings.clone());
        let admitted = Mutex::new(None);
        with_events_acceptance_runtime(&producer, || async {
            let intent = admit(&producer, &user, RecoveryEmailPurpose::PasswordReset).await?;
            *admitted.lock().expect("admitted intent lock") = Some(intent);
            Ok(())
        })
        .await?;
        let id = admitted
            .into_inner()
            .expect("admitted intent lock")
            .ok_or("missing admitted intent")?;
        drop(producer);

        let module = module_path!()
            .split_once("::")
            .ok_or("invalid test module path")?
            .1;
        let name = format!("{module}::recovery_postgres_acceptance_process_loss_after_smtp");
        let mut command = tokio::process::Command::new(std::env::current_exe()?);
        command
            .args(["--ignored", "--exact", &name, "--test-threads=1"])
            .env("RUSTOK_RECOVERY_TEST_CHILD_DATABASE_URL", &url)
            .env("RUSTOK_RECOVERY_TEST_CHILD_INTENT", id.to_string())
            .env(
                "RUSTOK_RECOVERY_TEST_CHILD_TENANT",
                user.tenant_id.to_string(),
            )
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let exit = match fixture {
            Some(fixture) => {
                let child = fixture.spawn_child(&mut command)?;
                match tokio::time::timeout(Duration::from_secs(180), child.wait()).await {
                    Ok(exit) => exit?,
                    Err(_) => {
                        child.terminate().await?;
                        return Err("SMTP acceptance subprocess exceeded deadline".into());
                    }
                }
            }
            None => {
                // Borrowed Events acceptance databases are never dropped here.
                let mut child = command.kill_on_drop(true).spawn()?;
                match tokio::time::timeout(Duration::from_secs(180), child.wait()).await {
                    Ok(exit) => exit?,
                    Err(_) => {
                        child.kill().await?;
                        return Err("SMTP acceptance subprocess exceeded deadline".into());
                    }
                }
            }
        };
        assert_eq!(
            exit.code(),
            Some(73),
            "child did not reach confirmed SMTP acceptance"
        );
        assert_eq!(state(&reader, id).await?, ("admitted".into(), 1));

        let ctx = ServerRuntimeContext::new(reader.clone(), settings);
        with_events_acceptance_runtime(&ctx, || async {
            let binding = recovery_email_listener_binding(
                &ctx,
                crate::auth::test_auth_config("smtp-process-loss-acceptance-test".into()),
            );
            start_owner_recovery(&ctx, binding.clone())?;
            await_owner_recovery(
                &ctx,
                &reader,
                id,
                ("reconciliation_required", 1),
                Duration::from_secs(85),
            )
            .await?;
            // Reopen the selected Events route only after owner recovery.
            // A transport replay cannot resend the quarantined attempt.
            let observed = start_delivery(&ctx, binding).await?;
            await_delivery(&observed, user.tenant_id, id).await?;
            assert_eq!(
                state(&reader, id).await?,
                ("reconciliation_required".into(), 1)
            );
            Ok(())
        })
        .await
    })
    .await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL and selected Events fixture"]
async fn recovery_postgres_acceptance_owner_worker_without_event_delivery() -> TestResult<()> {
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, "recovery@example.test").await?;
        let ctx =
            ServerRuntimeContext::new(writer.clone(), events_settings(RustokSettings::default())?);
        with_events_acceptance_runtime(&ctx, || async {
            // Events publication is real but delivery workers are deliberately
            // stopped. The aged pending intent must be recovered by Auth.
            let aged = admit(&ctx, &user, RecoveryEmailPurpose::PasswordReset).await?;
            assert_eq!(state(&reader, aged).await?, ("pending".into(), 0));
            let config = crate::auth::test_auth_config("recovery-owner-worker-acceptance".into());
            let binding = recovery_email_listener_binding(&ctx, config);
            start_owner_recovery(&ctx, binding)?;
            await_owner_recovery(
                &ctx,
                &reader,
                aged,
                ("cancelled", 1),
                Duration::from_secs(15),
            )
            .await?;

            // Fresh pending work is not due yet, but inactive tenants must
            // cancel immediately without granting an SMTP attempt.
            let mut fresh =
                request(&writer, &user, RecoveryEmailPurpose::EmailVerification).await?;
            fresh.requested_at = rustok_auth::application_clock::admit_now(&writer).await?;
            let events = crate::services::event_bus::transactional_event_bus_from_context(&ctx);
            let id = admit_recovery_email_intent(&writer, &events, fresh)
                .await?
                .ok_or("fresh intent was not admitted")?;
            assert_eq!(state(&reader, id).await?, ("pending".into(), 0));
            writer
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "UPDATE tenants SET is_active = FALSE WHERE id = $1",
                    [user.tenant_id.into()],
                ))
                .await?;
            await_owner_recovery(&ctx, &reader, id, ("cancelled", 0), Duration::from_secs(15))
                .await?;
            Ok(())
        })
        .await
    })
    .await
}

fn compose_recovery_host(
    ctx: &ServerRuntimeContext,
    config: &crate::auth::AuthConfig,
) -> TestResult<()> {
    use crate::services::email::{DurableRecoveryEmailAdmission, RecoveryEmailWorkerHandle};
    use crate::services::module_event_dispatcher::{
        ModuleEventDispatcherHandle, install_configured_recovery_email_binding,
        spawn_module_event_dispatcher,
    };
    use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};

    // Exercise the real switch election and module-owned listener registration.
    // Do not insert the durable marker or manually spawn Auth recovery here.
    let registry = ModuleRegistry::new().register(rustok_auth::AuthModule);
    let mut extensions = ModuleRuntimeExtensions::default();
    install_configured_recovery_email_binding(ctx, &registry, &mut extensions, config)?;
    assert!(extensions.get::<RecoveryEmailListenerBinding>().is_some());
    spawn_module_event_dispatcher(ctx, &registry, Arc::new(extensions))?;
    assert!(ctx.shared_contains::<DurableRecoveryEmailAdmission>());
    let local = ctx.settings().runtime.runs_background_workers();
    assert_eq!(ctx.shared_contains::<ModuleEventDispatcherHandle>(), local);
    assert_eq!(
        ctx.runtime_worker_required::<RecoveryEmailWorkerHandle>(),
        local
    );
    assert_eq!(ctx.shared_contains::<RecoveryEmailWorkerHandle>(), local);
    if local {
        assert_eq!(
            ctx.shared_map::<RecoveryEmailWorkerHandle, _>(RecoveryEmailWorkerHandle::is_finished),
            Some(false)
        );
    }
    Ok(())
}

async fn admit_public_recovery_requests(
    ctx: &ServerRuntimeContext,
    config: &crate::auth::AuthConfig,
    user: &users::Model,
) -> TestResult<Vec<Uuid>> {
    // Public request and post-registration verification use the real request
    // boundary, rather than calling the owner admission service directly.
    crate::services::email::request_recovery_email_runtime(
        ctx,
        config,
        user.tenant_id,
        &user.email,
        "en",
        RecoveryEmailPurpose::PasswordReset,
    )
    .await
    .map_err(|_| "public recovery request failed")?;
    crate::services::email::spawn_email_verification(ctx, config, user, "en").await;
    assert!(!ctx.shared_contains::<Arc<crate::services::email::AuthEmailTaskRegistry>>());
    let rows = ctx.db().query_all_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT id, purpose FROM auth_recovery_email_intents WHERE tenant_id = $1 AND user_id = $2 ORDER BY purpose",
        [user.tenant_id.into(), user.id.into()],
    )).await?;
    assert_eq!(
        rows.len(),
        2,
        "both public requests must have durable owner rows"
    );
    assert_eq!(
        rows[0].try_get::<String>("", "purpose")?,
        "email_verification"
    );
    assert_eq!(rows[1].try_get::<String>("", "purpose")?, "password_reset");
    Ok(vec![rows[0].try_get("", "id")?, rows[1].try_get("", "id")?])
}

async fn start_composed_events_workers(ctx: &ServerRuntimeContext) -> TestResult<()> {
    use crate::services::app_lifecycle::start_event_delivery_workers;
    use crate::services::stop_handle::StopHandle;
    start_event_delivery_workers(ctx, &StopHandle::ensure(ctx)).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL, selected Events fixture and accepting TLS SMTP"]
async fn recovery_postgres_acceptance_full_host_composition() -> TestResult<()> {
    use crate::common::settings::RuntimeHostMode;
    let (settings, recipient) = controlled_smtp_settings()?;
    let mut settings = events_settings(settings)?;
    settings.email.durable_auth_recovery_enabled = true;
    settings.runtime.host_mode = RuntimeHostMode::Full;
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, &recipient).await?;
        let ctx = ServerRuntimeContext::new(writer, settings);
        let config = crate::auth::test_auth_config("recovery-composition-acceptance".into());
        with_events_acceptance_runtime(&ctx, || async {
            compose_recovery_host(&ctx, &config)?;
            start_composed_events_workers(&ctx).await?;
            let ids = admit_public_recovery_requests(&ctx, &config, &user).await?;
            for id in ids {
                await_owner_recovery(&ctx, &reader, id, ("accepted", 1), Duration::from_secs(180))
                    .await?;
            }
            Ok(())
        })
        .await
    })
    .await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL, selected Events fixture and accepting TLS SMTP"]
async fn recovery_postgres_acceptance_split_api_worker_composition() -> TestResult<()> {
    use crate::common::settings::RuntimeHostMode;
    let (settings, recipient) = controlled_smtp_settings()?;
    let mut settings = events_settings(settings)?;
    settings.email.durable_auth_recovery_enabled = true;
    settings.runtime.host_mode = RuntimeHostMode::Worker;
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, &recipient).await?;
        let mut api_settings = settings.clone();
        api_settings.runtime.host_mode = RuntimeHostMode::Api;
        let api = ServerRuntimeContext::new(writer, api_settings);
        let worker = ServerRuntimeContext::new(reader.clone(), settings);
        let config = crate::auth::test_auth_config("recovery-composition-acceptance".into());
        // Prepare the authoritative Events writer on the worker host first
        // (some profiles require journal admission). No module listener or
        // owner recovery worker is started before the API commits its work.
        with_events_acceptance_runtime(&worker, || async {
            let ids = Mutex::new(Vec::new());
            with_events_acceptance_runtime(&api, || async {
                compose_recovery_host(&api, &config)?;
                let admitted = admit_public_recovery_requests(&api, &config, &user).await?;
                for id in &admitted {
                    assert_eq!(state(&reader, *id).await?, ("pending".into(), 0));
                }
                *ids.lock().expect("admitted intents lock") = admitted;
                Ok(())
            })
            .await?;
            let ids = ids.into_inner().expect("admitted intents lock");
            // API has shut down; independent worker context owns all effects.
            compose_recovery_host(&worker, &config)?;
            start_composed_events_workers(&worker).await?;
            for id in ids {
                await_owner_recovery(
                    &worker,
                    &reader,
                    id,
                    ("accepted", 1),
                    Duration::from_secs(180),
                )
                .await?;
            }
            Ok(())
        })
        .await
    })
    .await
}

// Historical owner fixtures model time passing without changing the real
// host/database clocks or disabling the immutable identity/transition guards.
async fn historical_pending(
    db: &impl ConnectionTrait,
    user: &users::Model,
    created: i64,
) -> TestResult<Uuid> {
    let id = Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO auth_recovery_email_intents
         (id, tenant_id, user_id, purpose, recovery_revision, locale, created_at, expires_at)
         VALUES ($1, $2, $3, 'password_reset', $4, 'en', $5, $6)",
        [
            id.into(),
            user.tenant_id.into(),
            user.id.into(),
            user.recovery_revision.into(),
            created.into(),
            (created + 900).into(),
        ],
    ))
    .await?;
    Ok(id)
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL and selected Events fixture"]
async fn recovery_postgres_acceptance_revision_and_expiry() -> TestResult<()> {
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, "recovery@example.test").await?;
        let ctx =
            ServerRuntimeContext::new(writer.clone(), events_settings(RustokSettings::default())?);
        with_events_acceptance_runtime(&ctx, || async {
            let stale = admit(&ctx, &user, RecoveryEmailPurpose::PasswordReset).await?;
            let verify = admit(&ctx, &user, RecoveryEmailPurpose::EmailVerification).await?;
            let now = rustok_auth::application_clock::admit_now(&writer)
                .await?
                .timestamp();
            let tx = writer.begin().await?;
            let expired = historical_pending(&tx, &user, now - 1000).await?;
            let events = crate::services::event_bus::transactional_event_bus_from_context(&ctx);
            assert_eq!(
                events
                    .publish_contract_once_in_tx(&tx, duplicate_envelope(user.tenant_id, expired)?)
                    .await
                    .map_err(|error| format!("publish expired recovery email event: {error:?}"))?,
                expired
            );
            tx.commit().await?;

            // Update a real credential, not the database-owned revision.
            writer
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "UPDATE users SET password_hash = $1 WHERE id = $2",
                    ["changed-test-only-password-hash".into(), user.id.into()],
                ))
                .await?;
            let row = reader
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT recovery_revision FROM users WHERE id = $1",
                    [user.id.into()],
                ))
                .await?
                .ok_or("missing subject")?;
            assert_eq!(
                row.try_get::<i64>("", "recovery_revision")?,
                user.recovery_revision + 1
            );

            // A separate expired fixture with the CURRENT revision isolates
            // expiry from revision invalidation.
            let mut current = user.clone();
            current.recovery_revision += 1;
            let tx = writer.begin().await?;
            let expired_current = historical_pending(&tx, &current, now - 1000).await?;
            assert_eq!(
                events
                    .publish_contract_once_in_tx(
                        &tx,
                        duplicate_envelope(user.tenant_id, expired_current)?,
                    )
                    .await
                    .map_err(|error| format!(
                        "publish current expired recovery email event: {error:?}"
                    ))?,
                expired_current
            );
            tx.commit().await?;
            let delivery = Arc::new(UnknownDelivery::default());
            let binding = RecoveryEmailListenerBinding(delivery.clone());
            let observed = start_delivery(&ctx, binding.clone()).await?;
            for id in [stale, verify, expired, expired_current] {
                await_delivery(&observed, user.tenant_id, id).await?;
                assert_eq!(state(&reader, id).await?, ("cancelled".into(), 0));
                let listener = RecoveryEmailListener::new(reader.clone(), binding.clone());
                listener
                    .handle_contract(&duplicate_envelope(user.tenant_id, id)?)
                    .await?;
            }
            assert_eq!(delivery.0.load(Ordering::SeqCst), 0);
            Ok(())
        })
        .await
    })
    .await
}

async fn historical_attempt(
    db: &DatabaseConnection,
    user: &users::Model,
    created: i64,
    outcome: &str,
) -> TestResult<Uuid> {
    let id = historical_pending(db, user, created).await?;
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "UPDATE auth_recovery_email_intents SET status = 'admitted', attempt = 1,
         attempt_started_at = $1 WHERE id = $2",
        [(created + 1).into(), id.into()],
    ))
    .await?;
    if outcome != "admitted" {
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "UPDATE auth_recovery_email_intents SET status = $1, settled_at = $2 WHERE id = $3",
            [outcome.into(), (created + 2).into(), id.into()],
        ))
        .await?;
    }
    Ok(id)
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL with canonical migrations; no SMTP"]
async fn recovery_postgres_acceptance_reconciliation_and_retention() -> TestResult<()> {
    use rustok_auth::recovery_email::{
        RecoveryEmailReconciliation, RecoveryEmailReconciliationDecision as Decision,
        reconcile_recovery_email_attempt,
    };
    with_database(move |writer, reader, _url, _fixture| async move {
        let user = subject(&writer, "recovery@example.test").await?;
        let now = rustok_auth::application_clock::admit_now(&writer)
            .await?
            .timestamp();
        let old = now - 40 * 86_400;
        let old_accepted = historical_attempt(&writer, &user, old, "accepted").await?;
        let unresolved = historical_attempt(&writer, &user, old, "reconciliation_required").await?;
        let admitted = historical_attempt(&writer, &user, old, "admitted").await?;
        let pending = historical_pending(&writer, &user, old).await?;
        let recent_decision =
            historical_attempt(&writer, &user, old, "reconciliation_required").await?;
        let live = historical_attempt(&writer, &user, now - 120, "reconciliation_required").await?;
        let request = RecoveryEmailReconciliation {
            tenant_id: user.tenant_id,
            intent_id: recent_decision,
            ordinal: 1,
            operator_id: Uuid::new_v4(),
            evidence_id: Uuid::new_v4(),
            decision: Decision::SmtpNotAccepted,
        };
        for wrong in [
            RecoveryEmailReconciliation {
                tenant_id: Uuid::new_v4(),
                ..request
            },
            RecoveryEmailReconciliation {
                ordinal: 2,
                ..request
            },
            RecoveryEmailReconciliation {
                intent_id: live,
                ..request
            },
        ] {
            assert!(
                reconcile_recovery_email_attempt(&writer, wrong)
                    .await?
                    .is_none()
            );
        }
        // Independent pools race on the same evidence. Both must observe
        // the one terminal receipt, not authorize any subsequent attempt.
        let (a, b) = tokio::join!(
            reconcile_recovery_email_attempt(&writer, request),
            reconcile_recovery_email_attempt(&reader, request),
        );
        let receipt = a?.ok_or("operator decision refused")?;
        assert_eq!(b?, Some(receipt.clone()));
        assert_eq!(receipt.request, request);
        assert_eq!(
            reconcile_recovery_email_attempt(&reader, request).await?,
            Some(receipt)
        );
        assert!(
            reconcile_recovery_email_attempt(
                &reader,
                RecoveryEmailReconciliation {
                    evidence_id: Uuid::new_v4(),
                    ..request
                }
            )
            .await?
            .is_none()
        );
        assert!(
            reconcile_recovery_email_attempt(
                &reader,
                RecoveryEmailReconciliation {
                    decision: Decision::SmtpAccepted,
                    ..request
                }
            )
            .await?
            .is_none()
        );

        // Positive SMTP evidence may close an unexpired quarantine.
        let positive = RecoveryEmailReconciliation {
            intent_id: live,
            decision: Decision::SmtpAccepted,
            evidence_id: Uuid::new_v4(),
            ..request
        };
        assert!(
            reconcile_recovery_email_attempt(&reader, positive)
                .await?
                .is_some()
        );

        for id in [unresolved, admitted, pending, recent_decision, live] {
            assert!(
                writer
                    .execute_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        "DELETE FROM auth_recovery_email_intents WHERE id = $1",
                        [id.into()],
                    ))
                    .await
                    .is_err()
            );
        }
        for (table, id) in [("users", user.id), ("tenants", user.tenant_id)] {
            assert!(
                writer
                    .execute_raw(Statement::from_sql_and_values(
                        DbBackend::Postgres,
                        format!("DELETE FROM {table} WHERE id = $1"),
                        [id.into()],
                    ))
                    .await
                    .is_err()
            );
        }
        let report = crate::services::auth_retention::purge_expired_auth_artifacts(&writer).await?;
        assert_eq!(report.recovery_email_intents, 1);
        assert_eq!(report.recovery_email_cancelled, 1);
        assert!(
            reader
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT id FROM auth_recovery_email_intents WHERE id = $1",
                    [old_accepted.into()],
                ))
                .await?
                .is_none()
        );
        for (id, status, ordinal) in [
            (unresolved, "reconciliation_required", 1),
            (admitted, "admitted", 1),
            (pending, "cancelled", 0),
            (recent_decision, "terminal_refusal", 1),
            (live, "accepted", 1),
        ] {
            assert_eq!(state(&reader, id).await?, (status.into(), ordinal));
        }
        // Late Events replay after evidence settlement cannot resend;
        // after retention, a missing owner row must refuse, never recreate.
        let delivery = Arc::new(UnknownDelivery::default());
        let listener = RecoveryEmailListener::new(
            reader.clone(),
            RecoveryEmailListenerBinding(delivery.clone()),
        );
        for id in [recent_decision, live, unresolved, pending] {
            listener
                .handle_contract(&duplicate_envelope(user.tenant_id, id)?)
                .await?;
        }
        assert!(
            listener
                .handle_contract(&duplicate_envelope(user.tenant_id, old_accepted)?)
                .await
                .is_err()
        );
        assert_eq!(delivery.0.load(Ordering::SeqCst), 0);
        let again = crate::services::auth_retention::purge_expired_auth_artifacts(&writer).await?;
        assert_eq!(again.recovery_email_intents, 0);
        assert_eq!(again.recovery_email_cancelled, 0);
        Ok(())
    })
    .await
}

#[tokio::test]
#[ignore = "requires isolated PostgreSQL; no SMTP or Events workers"]
async fn recovery_postgres_acceptance_refuses_unadmitted_events_runtime() -> TestResult<()> {
    use crate::common::settings::RuntimeHostMode;
    use crate::services::module_event_dispatcher::install_configured_recovery_email_binding;
    use rustok_core::{ModuleRegistry, ModuleRuntimeExtensions};
    with_database(move |writer, _reader, _url, _fixture| async move {
        let mut settings = RustokSettings::default();
        settings.email.durable_auth_recovery_enabled = true;
        settings.runtime.host_mode = RuntimeHostMode::Api;
        settings.runtime.background_workers.auth_retention_enabled = true;
        let ctx = ServerRuntimeContext::new(writer, settings);
        let registry = ModuleRegistry::new().register(rustok_auth::AuthModule);
        let config = crate::auth::test_auth_config("recovery-writer-preflight".into());
        let mut extensions = ModuleRuntimeExtensions::default();
        let error =
            install_configured_recovery_email_binding(&ctx, &registry, &mut extensions, &config)
                .expect_err("no Events graph is admitted");
        assert!(
            error
                .to_string()
                .contains("durable owner-transaction Events writer")
        );
        assert!(extensions.get::<RecoveryEmailListenerBinding>().is_none());
        assert!(!ctx.shared_contains::<crate::services::email::DurableRecoveryEmailAdmission>());
        Ok(())
    })
    .await
}

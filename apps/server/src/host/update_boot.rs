//! Managed successor boot and one-use worker admission. After consumption,
//! start the common host on loopback. Business routes require an independent,
//! expiring owner decision; this mode never publishes external ingress.

use std::{
    io::{Read, Write},
    path::Path,
    time::Duration,
};

use rustok_installer_persistence::{CoreInstallTarget, CoreUpdateLaunch, CoreUpdateLaunchTrust};
use rustok_modules::{
    ModuleCommandContext, ModuleStaticDistributionRolloutError,
    ModuleStaticNativeLaunchBootCommand, ModuleStaticNativeLaunchBootReceipt,
    ModuleStaticNativeServingLease, ModuleStaticNativeTrafficCommand,
    ModuleStaticNativeTrafficWindow, ModuleStaticNativeWorkerConsumeCommand,
    confirm_native_recovery_serving_continuity, confirm_native_serving_continuity,
    consume_native_recovery_traffic, consume_native_recovery_worker_admission,
    consume_native_traffic, consume_native_worker_admission, record_native_launch_boot,
    record_native_recovery_launch_boot, revalidate_native_recovery_traffic,
    revalidate_native_traffic, verify_native_recovery_serving_lease, verify_native_serving_lease,
};
use rustok_runtime::{
    InstanceLayout, ManagedUpdateServingAdmission, ManagedUpdateTrafficAdmission,
    ManagedUpdateWorkerAdmission,
};
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};
use uuid::Uuid;

use super::{
    CoreAdmission, read_managed_shutdown, read_optional_env, run_with_shutdown,
    wait_for_shutdown_signal,
};
use crate::error::{Error, Result};

use rustok_runtime::{
    MANAGED_CORE_UPDATE_DISPATCH_ENV as DISPATCH, MANAGED_CORE_UPDATE_EVIDENCE_ENV as EVIDENCE,
    MANAGED_CORE_UPDATE_LAUNCH_FILE_ENV as PROOF_FILE, MANAGED_CORE_UPDATE_OPS_ENV as OPS_RELEASE,
    MANAGED_CORE_UPDATE_ROLLOUT_ENV as ROLLOUT, MANAGED_CORE_UPDATE_SIGNER_ENV as SIGNER_KEY,
};

pub(super) fn has_update_configuration() -> bool {
    [
        PROOF_FILE,
        SIGNER_KEY,
        ROLLOUT,
        DISPATCH,
        OPS_RELEASE,
        EVIDENCE,
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
}

/// Reads one worker request, an independent temporary traffic decision, and
/// optionally one independently issued serving lease. Renewals come from the
/// owner, not from more pipe frames. None of these transitions marks Active.
pub async fn run_managed_update() -> Result<()> {
    let (request, incoming) = tokio::sync::oneshot::channel();
    let (traffic_request, incoming_traffic) = tokio::sync::oneshot::channel();
    let (serving_request, incoming_serving) = tokio::sync::oneshot::channel();
    let (finished, ended) = tokio::sync::oneshot::channel();
    let (permit, admission) = tokio::sync::watch::channel(CoreAdmission::Waiting);
    let pipe_permit = permit.clone();
    std::thread::Builder::new()
        .name("rustok-successor-stdin".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let result = (|| {
                let Some(frame) = ManagedUpdateWorkerAdmission::read(&mut input)? else {
                    return Ok(());
                };
                if request.send(frame).is_err() {
                    return Ok(());
                }
                let Some(frame) = ManagedUpdateTrafficAdmission::read(&mut input)? else {
                    return Ok(());
                };
                if traffic_request.send(frame).is_err() {
                    return Ok(());
                }
                let Some(frame) = ManagedUpdateServingAdmission::read(&mut input)? else {
                    return Ok(());
                };
                if serving_request.send(frame).is_err() {
                    return Ok(());
                }
                read_managed_shutdown(input)
            })();
            pipe_permit.send_replace(CoreAdmission::Closed);
            if finished.send(result).is_err() {
                tracing::debug!("Managed update pipe completion receiver closed");
            }
        })?;
    let shutdown = async {
        tokio::select! {
            biased;
            result = ended => {
                result.map_err(|_| Error::Message("Successor control watcher exited".into()))??;
                Ok(())
            },
            signal = wait_for_shutdown_signal() => signal,
        }
    };
    tokio::pin!(shutdown);
    let verified = tokio::select! {
        biased;
        signal = &mut shutdown => return signal,
        result = verify_and_record_boot(false) => result?,
    };
    {
        let mut pipe = std::io::stdout().lock();
        serde_json::to_writer(&mut pipe, &verified.receipt)
            .map_err(|_| Error::Message("cannot encode managed successor boot receipt".into()))?;
        pipe.write_all(b"\n")?;
        pipe.flush()?;
    }
    let frame = tokio::select! {
        biased;
        signal = &mut shutdown => return signal,
        result = incoming => match result {
            Ok(frame) => frame,
            Err(_) => return shutdown.await,
        }
    };
    tokio::select! {
        biased;
        signal = &mut shutdown => return signal,
        result = verified.consume_workers(&frame, false) => result?,
    }
    {
        let mut pipe = std::io::stdout().lock();
        pipe.write_all(&frame.encode()?)?;
        pipe.flush()?;
    }
    if !permit.send_if_modified(|phase| {
        if *phase != CoreAdmission::Waiting {
            return false;
        }
        *phase = CoreAdmission::Workers;
        true
    }) {
        return shutdown.await;
    }
    let startup = AdmittedWorkerStartup {
        database_uri: verified.database_uri.clone(),
        target: verified.launch.payload.target.clone(),
        launch_expires_at: verified.launch.payload.expires_at,
    };
    // Independent, single-connection control-plane pool. The app runs with
    // its normal worker pool; saturation cannot keep business routes open.
    let lifetime = async {
        let traffic = async {
            match incoming_traffic.await {
                Ok(decision) => {
                    verified
                        .serve_local_traffic(decision, &frame, incoming_serving, &permit)
                        .await
                }
                Err(_) => Ok(()),
            }
        };
        let result = tokio::select! {
            biased;
            result = &mut shutdown => result,
            result = traffic => match result {
                Ok(()) => shutdown.await,
                Err(err) => Err(err),
            }
        };
        permit.send_replace(CoreAdmission::Closed);
        result
    };
    run_with_shutdown(true, Some(admission), Some(startup), lifetime).await
}

/// Recovery accepts only its own worker, temporary traffic and renewable
/// serving frames. The original diagnostic hold can be superseded only by
/// an exact live owner acknowledgement, never by an Update frame.
pub async fn run_managed_recovery() -> Result<()> {
    let (request, incoming) = tokio::sync::oneshot::channel();
    let (traffic_request, incoming_traffic) = tokio::sync::oneshot::channel();
    let (serving_request, incoming_serving) = tokio::sync::oneshot::channel();
    let (adopted, adoption) = tokio::sync::oneshot::channel();
    let (finished, ended) = tokio::sync::oneshot::channel();
    let (permit, admission) = tokio::sync::watch::channel(CoreAdmission::Waiting);
    let pipe_permit = permit.clone();
    std::thread::Builder::new()
        .name("rustok-recovery-stdin".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let result = (|| {
                let Some(frame) = ManagedUpdateWorkerAdmission::read_recovery(&mut input)? else {
                    return Ok(());
                };
                if request.send(frame).is_err() {
                    return Ok(());
                }
                let Some(frame) = ManagedUpdateTrafficAdmission::read_recovery(&mut input)? else {
                    return Ok(());
                };
                if traffic_request.send(frame).is_err() {
                    return Ok(());
                }
                let Some(frame) = ManagedUpdateServingAdmission::read_recovery(&mut input)? else {
                    return Ok(());
                };
                if serving_request.send(frame).is_err() {
                    return Ok(());
                }
                read_managed_shutdown(input)
            })();
            pipe_permit.send_replace(CoreAdmission::Closed);
            if finished.send(result).is_err() {
                tracing::debug!("Managed update pipe completion receiver closed");
            }
        })?;
    let shutdown = async {
        tokio::select! {
            biased;
            result = ended => {
                result.map_err(|_| Error::Message("Recovery control watcher exited".into()))??;
                Ok(())
            },
            signal = wait_for_shutdown_signal() => signal,
        }
    };
    tokio::pin!(shutdown);
    let verified = tokio::select! {
        biased;
        result = &mut shutdown => return result,
        result = verify_and_record_boot(true) => result?,
    };
    let launch_expires_at = verified.launch.payload.expires_at;
    let remaining = (launch_expires_at - chrono::Utc::now())
        .to_std()
        .map_err(|_| Error::BadRequest("managed Recovery launch expired".into()))?;
    let deadline = Instant::now() + remaining;
    {
        let mut pipe = std::io::stdout().lock();
        serde_json::to_writer(&mut pipe, &verified.receipt)
            .map_err(|_| Error::Message("cannot encode managed Recovery boot receipt".into()))?;
        pipe.write_all(b"\n")?;
        pipe.flush()?;
    }
    let lifetime = async {
        let result = tokio::select! {
            biased;
            result = &mut shutdown => result,
            _ = sleep_until(deadline) => Ok(()),
            accepted = adoption => {
                if accepted.is_ok() {
                    shutdown.await
                } else {
                    tokio::select! {
                        biased;
                        result = &mut shutdown => result,
                        _ = sleep_until(deadline) => Ok(()),
                    }
                }
            },
        };
        permit.send_replace(CoreAdmission::Closed);
        result
    };
    tokio::pin!(lifetime);
    let frame = tokio::select! {
        biased;
        result = &mut lifetime => return result,
        result = incoming => match result {
            Ok(frame) => frame,
            Err(_) => return lifetime.await,
        },
    };
    tokio::select! {
        biased;
        result = &mut lifetime => return result,
        result = verified.consume_workers(&frame, true) => result?,
    }
    {
        let mut pipe = std::io::stdout().lock();
        pipe.write_all(&frame.encode_recovery()?)?;
        pipe.flush()?;
    }
    if !permit.send_if_modified(|phase| {
        if *phase != CoreAdmission::Waiting {
            return false;
        }
        *phase = CoreAdmission::Workers;
        true
    }) {
        return lifetime.await;
    }

    let startup = AdmittedWorkerStartup {
        database_uri: verified.database_uri.clone(),
        target: verified.launch.payload.target.clone(),
        launch_expires_at,
    };
    // The shared host enforces loopback, the admitted database and no
    // migrations. The Recovery-only serving acknowledgement replaces the
    // diagnostic hold with its independently validated lease monitor.
    let active = async {
        let traffic = async {
            match incoming_traffic.await {
                Ok(decision) => {
                    verified
                        .serve_local_traffic_for(
                            decision,
                            &frame,
                            incoming_serving,
                            &permit,
                            true,
                            Some(adopted),
                        )
                        .await
                }
                Err(_) => Ok(false),
            }
        };
        let result = tokio::select! {
            biased;
            result = &mut lifetime => result,
            result = traffic => match result {
                Ok(true) => Ok(()),
                Ok(false) => lifetime.await,
                Err(error) => Err(error),
            },
        };
        permit.send_replace(CoreAdmission::Closed);
        result
    };
    run_with_shutdown(true, Some(admission), Some(startup), active).await
}

/// Only constructed here after successful consumption in this process.
pub(super) struct AdmittedWorkerStartup {
    pub(super) database_uri: String,
    pub(super) target: CoreInstallTarget,
    pub(super) launch_expires_at: chrono::DateTime<chrono::Utc>,
}

struct VerifiedBoot {
    receipt: ModuleStaticNativeLaunchBootReceipt,
    db: DatabaseConnection,
    database_uri: String,
    launch: CoreUpdateLaunch,
    key: String,
    layout: InstanceLayout,
    operations_release_id: Uuid,
}

impl VerifiedBoot {
    async fn open_local_traffic(
        &self,
        decision: ManagedUpdateTrafficAdmission,
        workers: &ManagedUpdateWorkerAdmission,
        permit: &tokio::sync::watch::Sender<CoreAdmission>,
        recovery: bool,
    ) -> Result<(
        ModuleStaticNativeTrafficCommand,
        ModuleStaticNativeTrafficWindow,
        Instant,
    )> {
        let invalid = || {
            Error::BadRequest("successor traffic decision is not current for this listener".into())
        };
        let port = read_optional_env("RUSTOK_PORT")?.and_then(|v| v.parse::<u16>().ok());
        if decision.launch_dispatch != self.receipt.dispatch_key
            || decision.process_id != std::process::id()
            || decision.worker_admission_key != workers.admission_key
            || port != Some(decision.loopback_port)
        {
            return Err(invalid());
        }
        let command = ModuleStaticNativeTrafficCommand {
            boot: self.receipt.clone(),
            worker_admission_key: workers.admission_key,
            decision_key: decision.decision_key,
            attestation_digest: decision.attestation_digest.clone(),
            loopback_port: decision.loopback_port,
        };
        let started = Instant::now();
        let window = timeout(Duration::from_secs(2), async {
            let current = CoreInstallTarget::inspect(&self.db)
                .await
                .map_err(install_error)?;
            if current != self.launch.payload.target {
                return Err(invalid());
            }
            if recovery {
                consume_native_recovery_traffic(&self.db, &command).await
            } else {
                consume_native_traffic(&self.db, &command).await
            }
            .map_err(|_| invalid())
        })
        .await
        .map_err(|_| invalid())??;
        let deadline = window
            .remaining_window()
            .and_then(|remaining| started.checked_add(remaining))
            .filter(|deadline| *deadline > Instant::now())
            .ok_or_else(invalid)?;
        if !permit.send_if_modified(|phase| {
            if *phase != CoreAdmission::Workers || Instant::now() >= deadline {
                return false;
            }
            *phase = CoreAdmission::SuccessorTraffic(deadline);
            true
        }) {
            return Err(invalid());
        }
        {
            let mut pipe = std::io::stdout().lock();
            let reply = if recovery {
                decision.encode_recovery()?
            } else {
                decision.encode()?
            };
            pipe.write_all(&reply)?;
            pipe.flush()?;
        }
        Ok((command, window, deadline))
    }

    async fn serve_local_traffic(
        &self,
        decision: ManagedUpdateTrafficAdmission,
        workers: &ManagedUpdateWorkerAdmission,
        incoming_serving: tokio::sync::oneshot::Receiver<ManagedUpdateServingAdmission>,
        permit: &tokio::sync::watch::Sender<CoreAdmission>,
    ) -> Result<()> {
        self.serve_local_traffic_for(decision, workers, incoming_serving, permit, false, None)
            .await
            .map(|_| ())
    }

    async fn serve_local_traffic_for(
        &self,
        decision: ManagedUpdateTrafficAdmission,
        workers: &ManagedUpdateWorkerAdmission,
        mut incoming_serving: tokio::sync::oneshot::Receiver<ManagedUpdateServingAdmission>,
        permit: &tokio::sync::watch::Sender<CoreAdmission>,
        recovery: bool,
        adopted: Option<tokio::sync::oneshot::Sender<()>>,
    ) -> Result<bool> {
        let (command, window, deadline) = self
            .open_local_traffic(decision, workers, permit, recovery)
            .await?;
        loop {
            tokio::select! {
                biased;
                _ = sleep_until(deadline) => break,
                serving = &mut incoming_serving => {
                    if let Ok(serving) = serving
                        && let Some((lease, serving_deadline)) =
                            self.try_serving_handoff(serving, &command, deadline, permit, recovery).await?
                    {
                        if let Some(adopted) = adopted {
                            adopted.send(()).map_err(|_| Error::Message("Recovery hold already ended".into()))?;
                        }
                        self.monitor_serving_lease(&command, lease, serving_deadline, permit, recovery).await;
                        Self::close_local_traffic(permit);
                        return Ok(true);
                    }
                    break;
                }
                _ = sleep(Duration::from_millis(250)) => {}
            }
            if !self
                .local_traffic_is_current(&command, window, deadline, recovery)
                .await
            {
                break;
            }
        }
        Self::close_local_traffic(permit);
        Ok(false)
    }

    async fn local_traffic_is_current(
        &self,
        command: &ModuleStaticNativeTrafficCommand,
        window: ModuleStaticNativeTrafficWindow,
        deadline: Instant,
        recovery: bool,
    ) -> bool {
        tokio::select! {
            biased;
            _ = sleep_until(deadline) => false,
            result = timeout(Duration::from_millis(750), async {
                let target = CoreInstallTarget::inspect(&self.db).await.ok()?;
                if target != self.launch.payload.target { return None; }
                if recovery {
                    revalidate_native_recovery_traffic(&self.db, command).await.ok()
                } else {
                    revalidate_native_traffic(&self.db, command).await.ok()
                }
            }) => matches!(result, Ok(Some(current)) if current.expires_at == window.expires_at),
        }
    }

    fn close_local_traffic(permit: &tokio::sync::watch::Sender<CoreAdmission>) {
        permit.send_if_modified(|phase| {
            if !matches!(*phase, CoreAdmission::SuccessorTraffic(_)) {
                return false;
            }
            *phase = CoreAdmission::Workers;
            true
        });
    }

    async fn try_serving_handoff(
        &self,
        frame: ManagedUpdateServingAdmission,
        traffic: &ModuleStaticNativeTrafficCommand,
        current_deadline: Instant,
        permit: &tokio::sync::watch::Sender<CoreAdmission>,
        recovery: bool,
    ) -> Result<Option<(ModuleStaticNativeServingLease, Instant)>> {
        if frame.launch_dispatch != self.receipt.dispatch_key
            || frame.process_id != self.receipt.process_id
            || frame.traffic_decision_key != traffic.decision_key
            || frame.loopback_port != traffic.loopback_port
        {
            return Ok(None);
        }
        let Some((lease, deadline)) = self
            .current_serving_window(traffic, frame.lease_key, current_deadline, true, recovery)
            .await
        else {
            return Ok(None);
        };
        // A spent or withdrawn temporary gate cannot be reopened. Both
        // deadlines are checked again in the same watch mutation.
        if !replace_live_traffic_deadline(permit, current_deadline, deadline) {
            return Ok(None);
        }
        {
            let mut pipe = std::io::stdout().lock();
            let reply = if recovery {
                frame.encode_recovery()?
            } else {
                frame.encode()?
            };
            pipe.write_all(&reply)?;
            pipe.flush()?;
        }
        Ok(Some((lease, deadline)))
    }

    async fn current_serving_window(
        &self,
        traffic: &ModuleStaticNativeTrafficCommand,
        lease_key: Uuid,
        hard_limit: Instant,
        confirm_continuity: bool,
        recovery: bool,
    ) -> Option<(ModuleStaticNativeServingLease, Instant)> {
        let entered = Instant::now();
        if entered >= hard_limit {
            return None;
        }
        let lease = timeout_at(
            hard_limit.min(entered + Duration::from_millis(750)),
            async {
                let target = CoreInstallTarget::inspect(&self.db).await.ok()?;
                if target != self.launch.payload.target {
                    return None;
                }
                if recovery && confirm_continuity {
                    confirm_native_recovery_serving_continuity(&self.db, traffic, lease_key).await
                } else if recovery {
                    verify_native_recovery_serving_lease(
                        &self.db,
                        &self.receipt,
                        traffic.loopback_port,
                        lease_key,
                    )
                    .await
                } else if confirm_continuity {
                    confirm_native_serving_continuity(&self.db, traffic, lease_key).await
                } else {
                    verify_native_serving_lease(
                        &self.db,
                        &self.receipt,
                        traffic.loopback_port,
                        lease_key,
                    )
                    .await
                }
                .ok()
            },
        )
        .await
        .ok()
        .flatten()?;
        if lease.bridge.worker_admission_key != traffic.worker_admission_key
            || lease.bridge.traffic_decision_key != traffic.decision_key
        {
            return None;
        }
        let deadline = entered.checked_add(lease.remaining_window()?)?;
        (Instant::now() < deadline && Instant::now() < hard_limit).then_some((lease, deadline))
    }

    async fn monitor_serving_lease(
        &self,
        traffic: &ModuleStaticNativeTrafficCommand,
        mut lease: ModuleStaticNativeServingLease,
        mut deadline: Instant,
        permit: &tokio::sync::watch::Sender<CoreAdmission>,
        recovery: bool,
    ) {
        loop {
            tokio::select! {
                biased;
                _ = sleep_until(deadline) => break,
                _ = sleep(Duration::from_millis(200)) => {}
            }
            let Some((current, proposed)) = self
                .current_serving_window(traffic, lease.lease_key, deadline, false, recovery)
                .await
            else {
                break;
            };
            if current.bridge != lease.bridge || current.generation < lease.generation {
                break;
            }
            if current.generation == lease.generation {
                if current.expires_at != lease.expires_at {
                    break;
                }
                // An unchanged owner generation may shorten, but can
                // never extend the existing monotonic gate.
                if proposed < deadline {
                    if !replace_live_traffic_deadline(permit, deadline, proposed) {
                        break;
                    }
                    deadline = proposed;
                }
                continue;
            }
            if current.expires_at <= lease.expires_at
                || !replace_live_traffic_deadline(permit, deadline, proposed)
            {
                break;
            }
            lease = current;
            deadline = proposed;
        }
    }

    async fn consume_workers(
        &self,
        frame: &ManagedUpdateWorkerAdmission,
        recovery: bool,
    ) -> Result<()> {
        if frame.launch_dispatch != self.receipt.dispatch_key
            || frame.process_id != self.receipt.process_id
            || frame.process_id != std::process::id()
        {
            return Err(Error::BadRequest(
                "worker admission does not target this successor process".into(),
            ));
        }
        let target = CoreInstallTarget::inspect(&self.db)
            .await
            .map_err(install_error)?;
        if target != self.launch.payload.target {
            return Err(Error::BadRequest(
                "worker admission target no longer matches the signed database".into(),
            ));
        }
        let command = ModuleStaticNativeWorkerConsumeCommand {
            boot: self.receipt.clone(),
            admission_key: frame.admission_key,
            worker_evidence_digest: frame.worker_evidence_digest.clone(),
        };
        let verify = |plan: &rustok_modules::ModuleStaticNativeWorkerPlan| {
            verify_owner_launch(
                &self.launch,
                CoreUpdateLaunchTrust {
                    supervisor_public_key: &self.key,
                    placement: self.layout.placement(),
                    target: &target,
                    operations_release_id: self.operations_release_id,
                },
                &plan.launch,
                self.receipt.dispatch_key,
                &self.receipt.signed_evidence_digest,
                recovery,
            )
        };
        if recovery {
            consume_native_recovery_worker_admission(&self.db, command, verify).await
        } else {
            consume_native_worker_admission(&self.db, command, verify).await
        }
        .map_err(|_| {
            Error::BadRequest("managed successor has no current matching worker admission".into())
        })?;
        Ok(())
    }
}

async fn verify_and_record_boot(recovery: bool) -> Result<VerifiedBoot> {
    if [
        "RUSTOK_CORE_INSTALL_PREPARATION_FILE",
        "RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY",
        "RUSTOK_CORE_INSTALL_RELEASE_ID",
        "SUPERADMIN_EMAIL",
        "SUPERADMIN_PASSWORD",
        "SUPERADMIN_TENANT_NAME",
        "SUPERADMIN_TENANT_SLUG",
        "SEED_ADMIN_EMAIL",
        "SEED_ADMIN_PASSWORD",
        "SEED_TENANT_NAME",
        "SEED_TENANT_SLUG",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err(Error::BadRequest(
            "first-install authority is not valid in successor boot".into(),
        ));
    }
    if read_optional_env("RUSTOK_BINDING")?.as_deref() != Some("127.0.0.1")
        || read_optional_env("DATABASE_AUTO_MIGRATE")?.as_deref() != Some("false")
    {
        return Err(Error::BadRequest(
            "managed successor requires loopback and migrations disabled".into(),
        ));
    }

    let path = require_env(PROOF_FILE)?;
    let key = require_env(SIGNER_KEY)?;
    let evidence = require_env(EVIDENCE)?;
    let rollout_id = require_uuid(ROLLOUT)?;
    let dispatch_key = require_uuid(DISPATCH)?;
    let operations_release_id = require_uuid(OPS_RELEASE)?;
    let node_id = require_uuid("RUSTOK_ARTIFACT_NODE_ID")?;
    let database_uri = require_env("DATABASE_URL")?;

    let (launch, layout, key) = tokio::task::spawn_blocking(move || {
        let launch = load_launch_file(Path::new(&path))?;
        authenticate_local_launch(
            &launch,
            &key,
            &evidence,
            rollout_id,
            node_id,
            operations_release_id,
            recovery,
        )?;
        let layout = rustok_runtime::resolve_instance_layout_from_environment().map_err(|_| {
            Error::BadRequest("cannot resolve the managed successor instance".into())
        })?;
        let actual =
            rustok_runtime::inspect_instance_layout(layout.placement().root.clone(), layout.root())
                .map_err(|_| {
                    Error::BadRequest(
                        "managed successor requires its prepared instance marker".into(),
                    )
                })?;
        let executable = std::env::current_exe().map_err(|_| {
            Error::BadRequest("cannot identify the managed successor executable".into())
        })?;
        if actual.placement() != layout.placement()
            || launch.payload.placement != *layout.placement()
            || rustok_runtime::verify_native_artifact_digest(
                &executable,
                &launch.payload.artifact_digest,
            )
            .is_err()
        {
            return Err(Error::BadRequest(
                "managed successor placement or executable differs from signed evidence".into(),
            ));
        }
        Ok::<_, Error>((launch, layout, key))
    })
    .await
    .map_err(|_| {
        Error::BadRequest("managed successor evidence verification did not complete".into())
    })??;

    // Verify the numeric endpoint before opening any connection, and the
    // actual catalog identity before touching the owner ledger.
    launch
        .payload
        .target
        .require_endpoint(&database_uri)
        .map_err(install_error)?;
    // The deployment control-plane schema is canonical. Do not let connection
    // overrides select a same-database lookalike for the owner ledger.
    if url::Url::parse(&database_uri)
        .map_err(|_| Error::BadRequest("invalid managed successor PostgreSQL endpoint".into()))?
        .query_pairs()
        .any(|(name, _)| name == "options")
    {
        return Err(Error::BadRequest(
            "managed successor does not accept PostgreSQL startup options".into(),
        ));
    }
    let mut options = ConnectOptions::new(database_uri.clone());
    options
        .set_schema_search_path("pg_catalog,public,pg_temp")
        .min_connections(1)
        .max_connections(1)
        .sqlx_logging(false)
        .connect_timeout(Duration::from_secs(5))
        .acquire_timeout(Duration::from_secs(5));
    let db = Database::connect(options).await.map_err(|_| {
        Error::BadRequest(
            "managed successor could not connect to its signed PostgreSQL endpoint".into(),
        )
    })?;
    let target = CoreInstallTarget::inspect(&db)
        .await
        .map_err(install_error)?;
    if target != launch.payload.target {
        return Err(Error::BadRequest(
            "managed successor reached a different PostgreSQL database than its signed target"
                .into(),
        ));
    }

    let expected = if recovery {
        launch.verify_recovery_signature(&key)
    } else {
        launch.verify_trusted_signature(&key)
    }
    .map_err(install_error)?;
    let command = ModuleStaticNativeLaunchBootCommand {
        rollout_id,
        node_id: node_id.to_string(),
        dispatch_key,
        signed_evidence_digest: expected.clone(),
        process_id: std::process::id(),
    };
    let verify = |plan: &rustok_modules::ModuleStaticNativeLaunchPlan| {
        verify_owner_launch(
            &launch,
            CoreUpdateLaunchTrust {
                supervisor_public_key: &key,
                placement: layout.placement(),
                target: &target,
                operations_release_id,
            },
            plan,
            dispatch_key,
            &expected,
            recovery,
        )
    };
    let receipt = if recovery {
        record_native_recovery_launch_boot(&db, command, verify).await
    } else {
        record_native_launch_boot(&db, command, verify).await
    }
    .map_err(|_| {
        Error::BadRequest("managed successor has no current matching owner dispatch".into())
    })?;
    Ok(VerifiedBoot {
        receipt,
        db,
        database_uri,
        launch,
        key,
        layout,
        operations_release_id,
    })
}

fn replace_live_traffic_deadline(
    permit: &tokio::sync::watch::Sender<CoreAdmission>,
    expected: Instant,
    replacement: Instant,
) -> bool {
    permit.send_if_modified(|phase| {
        let now = Instant::now();
        if *phase != CoreAdmission::SuccessorTraffic(expected)
            || now >= expected
            || now >= replacement
        {
            return false;
        }
        *phase = CoreAdmission::SuccessorTraffic(replacement);
        true
    })
}

fn verify_owner_launch(
    launch: &CoreUpdateLaunch,
    trust: CoreUpdateLaunchTrust<'_>,
    plan: &rustok_modules::ModuleStaticNativeLaunchPlan,
    dispatch_key: Uuid,
    expected: &str,
    recovery: bool,
) -> std::result::Result<(), ModuleStaticDistributionRolloutError> {
    let context = ModuleCommandContext {
        actor_id: launch.payload.actor_id,
        tenant_id: None,
        trace_id: "managed-successor-boot".into(),
        correlation_id: dispatch_key,
        idempotency_key: dispatch_key,
    };
    let checked = if recovery {
        launch.verify_for_recovery_launch(trust, plan, context)
    } else {
        launch.verify_for_launch(trust, plan, context)
    };
    match checked {
        Ok(verified) if verified.signed_evidence_digest == expected => Ok(()),
        _ => Err(ModuleStaticDistributionRolloutError::AuthorizationDenied(
            "signed managed successor does not match the owner launch plan".into(),
        )),
    }
}

fn authenticate_local_launch(
    launch: &CoreUpdateLaunch,
    key: &str,
    expected_evidence: &str,
    rollout: Uuid,
    node: Uuid,
    operations_release: Uuid,
    recovery: bool,
) -> Result<()> {
    let actual_evidence = if recovery {
        launch.verify_recovery_signature(key)
    } else {
        launch.verify_trusted_signature(key)
    }
    .map_err(install_error)?;
    if actual_evidence != expected_evidence
        || launch.payload.rollout_id != rollout
        || launch.payload.node_id != node
        || launch.payload.operations_release_id != operations_release
    {
        return Err(Error::BadRequest(
            "managed successor coordinates differ from signed evidence".into(),
        ));
    }
    Ok(())
}

fn load_launch_file(path: &Path) -> Result<CoreUpdateLaunch> {
    const MAX_BYTES: u64 = 64 * 1024;
    let unreadable = || {
        Error::BadRequest(
            "managed successor evidence must be a bounded, absolute regular file".into(),
        )
    };
    if !path.is_absolute()
        || !std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
    {
        return Err(unreadable());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| unreadable())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(unreadable());
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| Error::BadRequest("invalid managed successor evidence document".into()))
}

fn require_env(name: &str) -> Result<String> {
    read_optional_env(name)?
        .ok_or_else(|| Error::BadRequest(format!("managed successor requires {name}")))
}

fn require_uuid(name: &str) -> Result<Uuid> {
    Uuid::parse_str(&require_env(name)?)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| {
            Error::BadRequest(format!(
                "managed successor requires an exact non-nil {name}"
            ))
        })
}

fn install_error(error: impl std::fmt::Display) -> Error {
    Error::BadRequest(error.to_string())
}

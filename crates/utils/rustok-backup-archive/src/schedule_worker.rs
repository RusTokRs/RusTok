//! Independent, opt-in managed Backup scheduler. The deployment must keep
//! all non-nominated writers and external effects fenced throughout service life.

use crate::{
    docker_drain::DockerWriterConfig,
    local_capture::LocalCaptureRoot,
    scheduled_capture::{ScheduledCaptureOutcome, capture_due_managed_local, configured_source},
    vault::LocalVault,
};
use anyhow::{Context, Result, ensure};
use rustok_backup::{RecoveryLedger, ScheduledCaptureRequest};
use std::{
    io::{self, Write},
    path::Path,
    time::Duration,
};
use tokio::signal::unix::{SignalKind, signal};

/// The database clock and canonical revision/claim state decide eligibility.
/// No capture source, vault or Docker access occurs for idle or blocked polls.
pub async fn tick(
    control: &RecoveryLedger,
    worker: &str,
    evidence: &Path,
) -> Result<ScheduledCaptureOutcome> {
    let status = control.schedule_status().await?;
    if let Some(claim) = status.outstanding {
        return Ok(ScheduledCaptureOutcome::Blocked { claim });
    }
    if status.due_epoch.is_none() {
        return Ok(ScheduledCaptureOutcome::NotDue);
    }
    let schedule = status.schedule.context("missing eligible schedule")?;
    let request = ScheduledCaptureRequest::for_worker(worker, schedule.revision)?;
    capture_due_managed_local(
        control,
        &request,
        configured_source()?,
        LocalCaptureRoot::from_env()?,
        evidence.to_path_buf(),
        std::env::var("RUSTOK_BACKUP_CAPTURE_POSTGRES_MAJOR")?.parse()?,
        LocalVault::from_env()?,
        DockerWriterConfig::from_env()?,
    )
    .await
}

pub fn emit(outcome: &ScheduledCaptureOutcome) -> Result<String> {
    let line = serde_json::to_string(outcome)?;
    let mut output = io::stdout().lock();
    writeln!(output, "{line}")?;
    output.flush()?;
    Ok(line)
}

/// A signal ends idle polling immediately, but never cancels a capture future.
/// A failed/ambiguous attempt exits instead of looping on privileged effects.
pub async fn run(
    control: &RecoveryLedger,
    worker: &str,
    evidence: &Path,
    poll_seconds: u64,
) -> Result<()> {
    ensure!(
        (1..=300).contains(&poll_seconds),
        "scheduler polling interval must be 1 to 300 seconds"
    );
    ScheduledCaptureRequest::for_worker(worker, 1)?;
    let mut term = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut delay = Duration::ZERO;
    let mut previous = None;
    loop {
        tokio::select! {
            biased;
            _=term.recv()=>return Ok(()),
            _=interrupt.recv()=>return Ok(()),
            _=tokio::time::sleep(delay)=>{}
        }
        // No select/cancellation while the captured writers may be stopped.
        let outcome = tick(control, worker, evidence).await?;
        let encoded = serde_json::to_string(&outcome)?;
        if previous.as_ref() != Some(&encoded) {
            previous = Some(emit(&outcome)?);
        }
        delay = Duration::from_secs(poll_seconds);
    }
}

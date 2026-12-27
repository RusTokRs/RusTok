//! One-shot offline adapter; the caller independently drains writers and
//! stages the complete immutable Storage inventory before entering this boundary.

use crate::{
    capture_quiesced,
    catalog::catalog_entry,
    database_fence::DatabaseWriteFence,
    docker_drain::DockerWriterConfig,
    local_capture::{LocalCaptureRoot, stage_local_storage},
    pack::read_capture,
    private_tempdir,
    vault::LocalVault,
};
use anyhow::{Context, Result, ensure};
use rustok_backup::{
    CapturePublication, CaptureSource, ClaimOutcome, RecoveryLedger, ScheduledCaptureRequest,
};
use serde::Serialize;
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CaptureOutcome {
    NotDue,
    Blocked { claim: rustok_backup::CaptureClaim },
    Existing { claim: rustok_backup::CaptureClaim },
    Published { publication: CapturePublication },
}

pub fn configured_source() -> Result<CaptureSource> {
    let value = std::env::var("RUSTOK_BACKUP_CAPTURE_SOURCE")
        .context("missing independent source database pin")?;
    ensure!(value.len() <= 1024, "source pin exceeds bounds");
    Ok(serde_json::from_str(&value)?)
}

fn observe_source(expected: &CaptureSource) -> Result<()> {
    ensure!(
        std::env::var("PGDATABASE").as_deref() == Ok(expected.database.as_str()),
        "PGDATABASE differs from configured source"
    );
    let output=Command::new("psql").args(["-XAt","--no-password","--set=ON_ERROR_STOP=1","--command",
        "SELECT json_build_object('database',current_database(),'identity',json_build_object('system_identifier',system_identifier::text,'database_oid',(SELECT oid::bigint FROM pg_catalog.pg_database WHERE datname=current_database()))) FROM pg_catalog.pg_control_system() WHERE NOT pg_catalog.pg_is_in_recovery()"
    ]).stdin(Stdio::null()).stderr(Stdio::null()).output().context("observe pinned source database")?;
    ensure!(
        output.status.success() && output.stdout.len() <= 1024,
        "source identity unavailable"
    );
    let actual: CaptureSource =
        serde_json::from_slice(&output.stdout).context("invalid source identity")?;
    ensure!(actual == *expected, "source database identity changed");
    Ok(())
}

/// Execute one eligible claim using the existing capture, catalog and vault
/// boundaries. No automatic fence, scheduler loop, or recovery of an
/// ambiguous attempt. Only a newly acquired claim can start archive I/O.
pub async fn capture_due_quiesced(
    control: &RecoveryLedger,
    request: &ScheduledCaptureRequest,
    source: CaptureSource,
    staging: PathBuf,
    vault: LocalVault,
) -> Result<CaptureOutcome> {
    capture_selected(
        control,
        CaptureSelection::Scheduled(request),
        source,
        CaptureInput::Staged(staging),
        vault,
        None,
    )
    .await
}

#[derive(Clone)]
enum CaptureInput {
    Staged(PathBuf),
    Local {
        root: LocalCaptureRoot,
        evidence: PathBuf,
        postgres_major: u16,
    },
}

/// Stage the exact pinned physical Local Storage inventory only after acquiring
/// the due claim. The caller still maintains independent writer/mount fences.
pub async fn capture_due_local_quiesced(
    control: &RecoveryLedger,
    request: &ScheduledCaptureRequest,
    source: CaptureSource,
    root: LocalCaptureRoot,
    evidence: PathBuf,
    postgres_major: u16,
    vault: LocalVault,
) -> Result<CaptureOutcome> {
    ensure!(
        !root.path().starts_with(vault.root()) && !vault.root().starts_with(root.path()),
        "source Local Storage and Backup vault must be disjoint"
    );
    capture_selected(
        control,
        CaptureSelection::Scheduled(request),
        source,
        CaptureInput::Local {
            root,
            evidence,
            postgres_major,
        },
        vault,
        None,
    )
    .await
}

pub async fn capture_due_managed_local(
    control: &RecoveryLedger,
    request: &ScheduledCaptureRequest,
    source: CaptureSource,
    root: LocalCaptureRoot,
    evidence: PathBuf,
    postgres_major: u16,
    vault: LocalVault,
    config: DockerWriterConfig,
) -> Result<CaptureOutcome> {
    ensure!(
        !root.path().starts_with(vault.root()) && !vault.root().starts_with(root.path()),
        "source Local Storage and Backup vault must be disjoint"
    );
    capture_selected(
        control,
        CaptureSelection::Scheduled(request),
        source,
        CaptureInput::Local {
            root,
            evidence,
            postgres_major,
        },
        vault,
        Some(config),
    )
    .await
}

enum CaptureSelection<'a> {
    Scheduled(&'a ScheduledCaptureRequest),
    Manual {
        claim_id: uuid::Uuid,
        worker_id: uuid::Uuid,
        request_id: uuid::Uuid,
    },
}

pub async fn capture_manual_managed_local(
    control: &RecoveryLedger,
    claim_id: uuid::Uuid,
    worker_id: uuid::Uuid,
    request_id: uuid::Uuid,
    source: CaptureSource,
    root: LocalCaptureRoot,
    evidence: PathBuf,
    postgres_major: u16,
    vault: LocalVault,
    config: DockerWriterConfig,
) -> Result<CaptureOutcome> {
    ensure!(
        !root.path().starts_with(vault.root()) && !vault.root().starts_with(root.path()),
        "source Local Storage and Backup vault must be disjoint"
    );
    capture_selected(
        control,
        CaptureSelection::Manual {
            claim_id,
            worker_id,
            request_id,
        },
        source,
        CaptureInput::Local {
            root,
            evidence,
            postgres_major,
        },
        vault,
        Some(config),
    )
    .await
}

async fn capture_selected(
    control: &RecoveryLedger,
    selection: CaptureSelection<'_>,
    source: CaptureSource,
    input: CaptureInput,
    vault: LocalVault,
    managed: Option<DockerWriterConfig>,
) -> Result<CaptureOutcome> {
    control.require_catalog_passports().await?;
    control.require_capture_source(&source)?;
    control.require_vault(vault.pin()).await?;
    match &selection {
        CaptureSelection::Scheduled(request) => {
            let status = control.schedule_status().await?;
            let schedule = status.schedule.context("schedule not configured")?;
            ensure!(
                schedule.revision == request.revision
                    && schedule.change.vault_id == vault.pin().vault_id,
                "schedule revision or vault mismatch"
            );
        }
        CaptureSelection::Manual { request_id, .. } => {
            let request = control
                .manual_capture_status(*request_id)
                .await?
                .context("manual capture request not found")?;
            ensure!(
                request.intent.vault_id == vault.pin().vault_id,
                "manual request vault differs from independently configured worker vault"
            );
        }
    }
    let source_check = source.clone();
    let input_check = input.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        observe_source(&source_check)?;
        if let CaptureInput::Staged(staging) = input_check {
            read_capture(&staging)?;
        }
        Ok(())
    })
    .await??;
    let acquired = match selection {
        CaptureSelection::Scheduled(request) => {
            control
                .claim_due(request.claim_id, request.worker_id, request.revision)
                .await?
        }
        CaptureSelection::Manual {
            claim_id,
            worker_id,
            request_id,
        } => {
            control
                .claim_manual_capture(claim_id, worker_id, request_id, vault.pin().vault_id)
                .await?
        }
    };
    let claim = match acquired {
        ClaimOutcome::NotDue => return Ok(CaptureOutcome::NotDue),
        ClaimOutcome::Blocked { claim } => return Ok(CaptureOutcome::Blocked { claim }),
        ClaimOutcome::Existing { claim } => {
            if let Some(publication) = control.capture_publication(claim.claim_id).await? {
                let facts = control
                    .archive(&publication.archive_sha256)
                    .await?
                    .context("missing published archive index")?
                    .facts;
                ensure!(
                    publication.vault_id == vault.pin().vault_id,
                    "published vault mismatch"
                );
                tokio::task::spawn_blocking(move || vault.verify(&facts)).await??;
                return Ok(CaptureOutcome::Published { publication });
            }
            return Ok(CaptureOutcome::Existing { claim });
        }
        ClaimOutcome::Acquired { claim } => claim,
    };
    let operation_guard = if managed.is_some() {
        Some(control.acquire_writer_operation(claim.claim_id).await?)
    } else {
        None
    };
    let start = control.start_capture(&claim, &source).await?;
    // Persist exact initial states before external stop. A partial/uncertain
    // stop leaves a durable unresolved intent for operator reconciliation.
    let drain = if let Some(config) = managed {
        let prepare = config.clone();
        let capture_start = start.clone();
        let plan = tokio::task::spawn_blocking(move || prepare.prepare(&capture_start)).await??;
        control.record_writer_drain_plan(&plan).await?;
        operation_guard
            .as_ref()
            .context("missing writer operation guard")?
            .verify()
            .await?;
        let stop = config.clone();
        let pending = plan.clone();
        tokio::task::spawn_blocking(move || stop.stop(&pending)).await??;
        operation_guard
            .as_ref()
            .context("missing writer operation guard")?
            .verify()
            .await?;
        control.record_writer_drain_phase(&plan, false).await?;
        Some((config, plan))
    } else {
        None
    };
    let live_drain = drain.clone();
    // Any failure from here leaves an unresolved claim; never auto-replay.
    let captured = tokio::task::spawn_blocking(move || -> Result<_> {
        let temporary = private_tempdir(&std::env::temp_dir(), ".rustok-scheduled-capture-")?;
        let archive = temporary.path().join("capture.tar");
        observe_source(&source)?;
        if let Some((config, plan)) = &live_drain {
            config.verify_stopped(plan)?;
        }
        match input {
            CaptureInput::Staged(staging) => {
                capture_quiesced(Path::new(&staging), &archive)?;
            }
            CaptureInput::Local {
                root,
                evidence,
                postgres_major,
            } => {
                let mut fence = DatabaseWriteFence::acquire(&source)?;
                let staged =
                    stage_local_storage(root, &evidence, postgres_major, temporary.path())?;
                fence.verify_held()?;
                capture_quiesced(staged.path(), &archive)?;
                staged.verify_unchanged()?;
                fence.release()?;
            }
        }
        if let Some((config, plan)) = &live_drain {
            config.verify_stopped(plan)?;
        }
        observe_source(&source)?;
        let (facts, passport) = catalog_entry(File::open(&archive)?)?;
        Ok((temporary, archive, facts, passport))
    })
    .await;
    // Even if archive capture fails, resume only the exact cleanly drained
    // originally running writers; unresolved supervisor failures stay visible.
    if let Some((config, plan)) = drain {
        operation_guard
            .as_ref()
            .context("missing writer operation guard")?
            .verify()
            .await?;
        let resume_plan = plan.clone();
        tokio::task::spawn_blocking(move || config.resume(&resume_plan)).await??;
        operation_guard
            .as_ref()
            .context("missing writer operation guard")?
            .verify()
            .await?;
        control.record_writer_drain_phase(&plan, true).await?;
    }
    if let Some(guard) = operation_guard {
        guard.release().await?;
    }
    let (temporary, archive, facts, passport) = captured??;
    control.register_archive(&facts, &passport).await?;
    let pin = vault.pin().clone();
    let existing = control
        .archive_copy(&facts.archive_sha256, &pin)
        .await?
        .is_some();
    let digest = facts.archive_sha256.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let _private_staging = temporary;
        if existing {
            vault.verify(&facts)?;
        } else {
            vault.store(File::open(archive)?, &facts)?;
        }
        Ok(())
    })
    .await??;
    control.record_copy(&digest, &pin).await?;
    let publication = control
        .finish_capture(&start, &claim, &digest, &pin)
        .await?;
    Ok(CaptureOutcome::Published { publication })
}

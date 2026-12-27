//! One-shot offline adapter; the caller independently drains writers and
//! stages the complete immutable Storage inventory before entering this boundary.

use crate::{
    capture_quiesced, catalog::catalog_facts, pack::read_capture, private_tempdir,
    vault::LocalVault,
};
use anyhow::{Context, Result, ensure};
use rustok_backup::{
    CaptureSource, ClaimOutcome, RecoveryLedger, ScheduledCaptureRequest, ScheduledPublication,
};
use serde::Serialize;
use std::{
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Debug, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ScheduledCaptureOutcome {
    NotDue,
    Blocked { claim: rustok_backup::ScheduleClaim },
    Existing { claim: rustok_backup::ScheduleClaim },
    Published { publication: ScheduledPublication },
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
) -> Result<ScheduledCaptureOutcome> {
    control.require_capture_source(&source)?;
    control.require_vault(vault.pin()).await?;
    let status = control.schedule_status().await?;
    let schedule = status.schedule.context("schedule not configured")?;
    ensure!(
        schedule.revision == request.revision && schedule.change.vault_id == vault.pin().vault_id,
        "schedule revision or vault mismatch"
    );
    let source_check = source.clone();
    let staging_check = staging.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        observe_source(&source_check)?;
        read_capture(&staging_check)?;
        Ok(())
    })
    .await??;
    let claim = match control
        .claim_due(request.claim_id, request.worker_id, request.revision)
        .await?
    {
        ClaimOutcome::NotDue => return Ok(ScheduledCaptureOutcome::NotDue),
        ClaimOutcome::Blocked { claim } => return Ok(ScheduledCaptureOutcome::Blocked { claim }),
        ClaimOutcome::Existing { claim } => {
            if let Some(publication) = control.scheduled_publication(claim.claim_id).await? {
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
                return Ok(ScheduledCaptureOutcome::Published { publication });
            }
            return Ok(ScheduledCaptureOutcome::Existing { claim });
        }
        ClaimOutcome::Acquired { claim } => claim,
    };
    let start = control.start_scheduled_capture(&claim, &source).await?;
    // Any failure from here leaves an unresolved claim; never auto-replay.
    let (temporary, archive, facts) = tokio::task::spawn_blocking(move || -> Result<_> {
        let temporary = private_tempdir(&std::env::temp_dir(), ".rustok-scheduled-capture-")?;
        let archive = temporary.path().join("capture.tar");
        observe_source(&source)?;
        capture_quiesced(Path::new(&staging), &archive)?;
        observe_source(&source)?;
        let facts = catalog_facts(File::open(&archive)?)?;
        Ok((temporary, archive, facts))
    })
    .await??;
    control.register_archive(&facts).await?;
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
        .finish_scheduled_capture(&start, &claim, &digest, &pin)
        .await?;
    Ok(ScheduledCaptureOutcome::Published { publication })
}

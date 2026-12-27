//! Explicit local Docker writer supervisor. Never discovers authority from
//! arbitrary containers; trusted deployment config pins the daemon and roster.
use anyhow::{Context, Result, ensure};
use rustok_backup::{
    CaptureStart, DockerWriter, RecoveryLedger, WriterDrainPlan, WriterDrainStatus,
    WriterReconcileRequest,
};
use serde::Deserialize;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockerWriterConfig {
    daemon_id: String,
    installation_id: String,
    writer_ids: Vec<String>,
    stop_timeout_seconds: u32,
}

#[derive(Debug, Deserialize)]
struct Inspect {
    id: String,
    status: String,
    started_at: String,
    finished_at: String,
    restart_count: i64,
    exit_code: i64,
    oom_killed: bool,
    stop_signal: String,
    writer: String,
    installation: String,
}

const INSPECT: &str = r#"{"id":{{json .Id}},"status":{{json .State.Status}},"started_at":{{json .State.StartedAt}},"finished_at":{{json .State.FinishedAt}},"restart_count":{{json .RestartCount}},"exit_code":{{json .State.ExitCode}},"oom_killed":{{json .State.OOMKilled}},"stop_signal":{{json .Config.StopSignal}},"writer":{{json (index .Config.Labels "io.rustok.backup.writer")}},"installation":{{json (index .Config.Labels "io.rustok.backup.installation")}}}"#;

fn docker(args: &[&str], seconds: u32) -> Result<String> {
    // GNU timeout bounds the client. A timeout is ambiguous: the caller
    // keeps its durable intent and never automatically repeats the stop.
    let output = Command::new("timeout")
        .args([
            "--kill-after=5s",
            &format!("{seconds}s"),
            "docker",
            "--host",
            "unix:///var/run/docker.sock",
        ])
        .env_remove("DOCKER_CONTEXT")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .context("run pinned local Docker supervisor")?;
    ensure!(
        output.status.success() && output.stdout.len() <= 128 * 1024,
        "Docker supervisor command refused or timed out"
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}

impl DockerWriterConfig {
    pub fn from_env() -> Result<Self> {
        let text = std::env::var("RUSTOK_BACKUP_DOCKER_WRITERS")
            .context("missing independent Docker writer roster")?;
        ensure!(text.len() <= 8192, "Docker writer roster exceeds bounds");
        let mut config: Self = serde_json::from_str(&text)?;
        config.writer_ids.sort();
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            !self.daemon_id.is_empty()
                && self.daemon_id.len() <= 128
                && !self.daemon_id.chars().any(char::is_control)
                && (1..=32).contains(&self.writer_ids.len())
                && (5..=300).contains(&self.stop_timeout_seconds)
                && self.writer_ids.windows(2).all(|w| w[0] < w[1])
                && self.writer_ids.iter().all(
                    |x| x.len() == 64 && x.bytes().all(|b| matches!(b,b'0'..=b'9'|b'a'..=b'f'))
                ),
            "invalid Docker writer configuration"
        );
        // Parse canonical UUID through the typed plan rather than adding another dependency.
        Ok(())
    }

    fn verify_roster(&self) -> Result<()> {
        self.validate()?;
        ensure!(
            docker(&["info", "--format", "{{.ID}}"], 15)? == self.daemon_id,
            "Docker daemon identity changed"
        );
        let filter = format!(
            "label=io.rustok.backup.installation={}",
            self.installation_id
        );
        let discovered = docker(
            &[
                "ps",
                "--all",
                "--no-trunc",
                "--filter",
                &filter,
                "--filter",
                "label=io.rustok.backup.writer=true",
                "--format",
                "{{.ID}}",
            ],
            15,
        )?;
        let mut ids = discovered.lines().map(str::to_owned).collect::<Vec<_>>();
        ids.sort();
        ensure!(
            ids == self.writer_ids,
            "Docker writer roster differs from configured exact IDs"
        );
        Ok(())
    }

    fn inspect(&self, id: &str) -> Result<Inspect> {
        let result: Inspect = serde_json::from_str(&docker(
            &["inspect", "--type", "container", "--format", INSPECT, id],
            15,
        )?)?;
        ensure!(
            result.id == id
                && result.installation == self.installation_id
                && result.writer == "true"
                && matches!(result.stop_signal.as_str(), "" | "SIGTERM" | "15"),
            "Docker writer identity or stop signal refused"
        );
        Ok(result)
    }

    pub fn prepare(&self, start: &CaptureStart) -> Result<WriterDrainPlan> {
        self.verify_roster()?;
        let installation_id = self.installation_id.parse()?;
        let mut writers = Vec::new();
        for id in &self.writer_ids {
            let state = self.inspect(id)?;
            ensure!(
                matches!(state.status.as_str(), "running" | "exited" | "created")
                    && !state.oom_killed,
                "Docker writer not in stable initial state"
            );
            writers.push(DockerWriter {
                id: state.id,
                status: state.status,
                started_at: state.started_at,
                finished_at: state.finished_at,
                restart_count: state.restart_count,
            });
        }
        Ok(WriterDrainPlan {
            claim_id: start.claim_id,
            daemon_id: self.daemon_id.clone(),
            installation_id,
            stop_timeout_seconds: self.stop_timeout_seconds,
            writers,
        })
    }

    fn require_plan(&self, plan: &WriterDrainPlan) -> Result<()> {
        ensure!(
            plan.daemon_id == self.daemon_id
                && plan.installation_id.to_string() == self.installation_id
                && plan.stop_timeout_seconds == self.stop_timeout_seconds
                && plan
                    .writers
                    .iter()
                    .map(|w| w.id.clone())
                    .collect::<Vec<_>>()
                    == self.writer_ids,
            "writer drain plan differs from configuration"
        );
        self.verify_roster()
    }

    pub fn stop(&self, plan: &WriterDrainPlan) -> Result<()> {
        self.require_plan(plan)?;
        let timeout = self.stop_timeout_seconds.to_string();
        let mut args = vec!["stop", "--time", &timeout];
        for before in &plan.writers {
            let state = self.inspect(&before.id)?;
            ensure!(
                state.status == before.status
                    && state.started_at == before.started_at
                    && state.finished_at == before.finished_at
                    && state.restart_count == before.restart_count,
                "Docker writer incarnation changed before stop"
            );
            if before.status == "running" {
                args.push(&before.id);
            }
        }
        if args.len() > 3 {
            docker(&args, self.stop_timeout_seconds + 30)?;
        }
        self.verify_stopped(plan)
    }

    pub fn verify_stopped(&self, plan: &WriterDrainPlan) -> Result<()> {
        self.require_plan(plan)?;
        for before in &plan.writers {
            let state = self.inspect(&before.id)?;
            ensure!(
                state.started_at == before.started_at
                    && state.restart_count == before.restart_count,
                "Docker writer incarnation changed"
            );
            if before.status == "running" {
                ensure!(
                    state.status == "exited"
                        && state.exit_code == 0
                        && !state.oom_killed
                        && state.finished_at != before.finished_at,
                    "Docker writer did not exit cleanly"
                );
            } else {
                ensure!(
                    state.status == before.status && state.finished_at == before.finished_at,
                    "previously stopped Docker writer changed"
                );
            }
        }
        Ok(())
    }

    /// Only originally running, cleanly stopped, exact container IDs. No
    /// compose up/recreate, no automatic restart of ambiguous stops.
    pub fn resume(&self, plan: &WriterDrainPlan) -> Result<()> {
        self.verify_stopped(plan)?;
        let mut args = vec!["start"];
        for before in &plan.writers {
            if before.status == "running" {
                args.push(&before.id);
            }
        }
        if args.len() > 1 {
            docker(&args, 60)?;
        }
        self.require_plan(plan)?;
        for before in &plan.writers {
            let state = self.inspect(&before.id)?;
            if before.status == "running" {
                ensure!(
                    state.status == "running"
                        && state.started_at != before.started_at
                        && !state.oom_killed,
                    "Docker writer did not resume"
                );
            } else {
                ensure!(
                    state.status == before.status
                        && state.finished_at == before.finished_at
                        && state.started_at == before.started_at,
                    "previously stopped Docker writer was changed"
                );
            }
        }
        Ok(())
    }
    /// Resume a partial or lost-response drain only after the operator
    /// independently established that the original capture cannot run.
    /// Start only exact original running, cleanly exited incarnations.
    fn reconcile(&self, plan: &WriterDrainPlan) -> Result<Vec<DockerWriter>> {
        self.require_plan(plan)?;
        let mut args = vec!["start"];
        for before in &plan.writers {
            let state = self.inspect(&before.id)?;
            if before.status == "running" {
                if state.status == "running" {
                    ensure!(
                        !state.oom_killed,
                        "running Docker writer requires operator investigation"
                    );
                } else {
                    ensure!(
                        state.status == "exited"
                            && state.exit_code == 0
                            && !state.oom_killed
                            && state.started_at == before.started_at
                            && state.finished_at != before.finished_at
                            && state.restart_count == before.restart_count,
                        "ambiguous or failed Docker exit requires independent operator recovery"
                    );
                    args.push(&before.id);
                }
            } else {
                ensure!(
                    state.status == before.status
                        && state.started_at == before.started_at
                        && state.finished_at == before.finished_at
                        && state.restart_count == before.restart_count,
                    "previously stopped Docker writer changed"
                );
            }
        }
        if args.len() > 1 {
            docker(&args, 60)?;
        }
        self.require_plan(plan)?;
        let mut observed = Vec::new();
        for before in &plan.writers {
            let state = self.inspect(&before.id)?;
            ensure!(
                state.status == before.status && !state.oom_killed,
                "original writer running/stopped state not restored"
            );
            let current = DockerWriter {
                id: state.id,
                status: state.status,
                started_at: state.started_at,
                finished_at: state.finished_at,
                restart_count: state.restart_count,
            };
            ensure!(
                before.status == "running" || current == *before,
                "previously stopped Docker writer changed"
            );
            observed.push(current);
        }
        Ok(observed)
    }
}

/// Caller explicitly confirms the original capture process and its effects
/// are no longer running. This restores writers, not a successful backup.
pub async fn reconcile_writer_drain(
    control: &RecoveryLedger,
    request: &WriterReconcileRequest,
    config: DockerWriterConfig,
) -> Result<WriterDrainStatus> {
    let guard = control.acquire_writer_operation(request.claim_id).await?;
    let result: Result<WriterDrainStatus> = async {
        guard.verify().await?;
        let pending = control
            .begin_writer_reconciliation(request.claim_id, request.actor_id)
            .await?;
        if pending
            .reconciliation
            .as_ref()
            .is_some_and(|r| r.observed.is_some())
        {
            return Ok(pending);
        }
        let plan = pending.plan;
        let observed = tokio::task::spawn_blocking(move || config.reconcile(&plan)).await??;
        guard.verify().await?;
        Ok(control
            .finish_writer_reconciliation(request.claim_id, request.actor_id, &observed)
            .await?)
    }
    .await;
    guard.release().await?;
    result
}

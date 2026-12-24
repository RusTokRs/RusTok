use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, bail};
use rustok_runtime::native_process::{NativeSpawnError, OwnedNativeChild};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::{BuildExecutionPlan, FrontendBuildPlan, FrontendBuildTool};

const DEFAULT_CARGO_BIN: &str = "cargo";
const BUILD_CARGO_BIN_ENV: &str = "RUSTOK_BUILD_CARGO_BIN";
const DEFAULT_TRUNK_BIN: &str = "trunk";
const BUILD_TRUNK_BIN_ENV: &str = "RUSTOK_BUILD_TRUNK_BIN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildCommandSpec {
    program: String,
    args: Vec<String>,
    workdir: PathBuf,
    workspace_root: PathBuf,
    manifest_path: PathBuf,
}

impl BuildCommandSpec {
    pub fn from_server_plan(
        plan: &BuildExecutionPlan,
        workspace_root: &Path,
        manifest_path: PathBuf,
    ) -> Self {
        let program =
            std::env::var(BUILD_CARGO_BIN_ENV).unwrap_or_else(|_| DEFAULT_CARGO_BIN.to_string());
        let mut args = vec![
            "build".to_string(),
            "-p".to_string(),
            plan.cargo_package.clone(),
        ];
        if plan.cargo_profile == "release" {
            args.push("--release".to_string());
        } else {
            args.push("--profile".to_string());
            args.push(plan.cargo_profile.clone());
        }
        if let Some(target) = &plan.cargo_target {
            args.push("--target".to_string());
            args.push(target.clone());
        }
        append_cargo_selection(
            &mut args,
            plan.cargo_no_default_features,
            &plan.cargo_features,
        );

        Self {
            program,
            args,
            workdir: workspace_root.to_path_buf(),
            workspace_root: workspace_root.to_path_buf(),
            manifest_path,
        }
    }

    pub fn from_frontend_plan(
        plan: &FrontendBuildPlan,
        workspace_root: &Path,
        manifest_path: PathBuf,
    ) -> anyhow::Result<Self> {
        let workdir = workspace_root.join(&plan.workspace_path);

        match plan.tool {
            FrontendBuildTool::Cargo => {
                let program = std::env::var(BUILD_CARGO_BIN_ENV)
                    .unwrap_or_else(|_| DEFAULT_CARGO_BIN.to_string());
                let mut args = vec!["build".to_string(), "-p".to_string(), plan.package.clone()];
                if plan.profile == "release" {
                    args.push("--release".to_string());
                } else {
                    args.push("--profile".to_string());
                    args.push(plan.profile.clone());
                }
                if let Some(target) = &plan.target {
                    args.push("--target".to_string());
                    args.push(target.to_string());
                }

                append_cargo_selection(
                    &mut args,
                    plan.cargo_no_default_features,
                    &plan.cargo_features,
                );

                Ok(Self {
                    program,
                    args,
                    workdir,
                    workspace_root: workspace_root.to_path_buf(),
                    manifest_path,
                })
            }
            FrontendBuildTool::Trunk => {
                let program = std::env::var(BUILD_TRUNK_BIN_ENV)
                    .unwrap_or_else(|_| DEFAULT_TRUNK_BIN.to_string());
                let mut args = vec!["build".to_string()];
                if plan.profile == "release" {
                    args.push("--release".to_string());
                }

                append_cargo_selection(
                    &mut args,
                    plan.cargo_no_default_features,
                    &plan.cargo_features,
                );

                Ok(Self {
                    program,
                    args,
                    workdir,
                    workspace_root: workspace_root.to_path_buf(),
                    manifest_path,
                })
            }
        }
    }

    pub fn render(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    pub fn args(&self) -> &[String] {
        &self.args
    }

    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }
}

/// Append a resolved Cargo feature selection for Cargo or Trunk.
pub fn append_cargo_selection(args: &mut Vec<String>, no_defaults: bool, features: &[String]) {
    if no_defaults {
        args.push("--no-default-features".to_owned());
    }
    if !features.is_empty() {
        args.push("--features".to_owned());
        args.push(features.join(","));
    }
}

pub fn build_manifest_snapshot_path(build_id: Uuid) -> PathBuf {
    std::env::temp_dir()
        .join("rustok-build-manifests")
        .join(build_id.to_string())
        .join("modules.toml")
}

/// Render the one canonical TOML form used by both local and release builds.
pub(crate) fn encode_manifest_toml(
    build_id: Uuid,
    snapshot: &serde_json::Value,
) -> anyhow::Result<String> {
    let mut snapshot = snapshot.clone();
    remove_null_values(&mut snapshot);
    toml::to_string_pretty(&snapshot)
        .with_context(|| format!("failed to encode manifest snapshot for build {build_id}"))
}

fn remove_null_values(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Array(values) => values.iter_mut().for_each(remove_null_values),
        serde_json::Value::Object(values) => {
            values.retain(|_, value| !value.is_null());
            values.values_mut().for_each(remove_null_values);
        }
        _ => {}
    }
}

// Match the maximum command budget accepted by the static build worker.
// This is a local command deadline, not a database lease or release grant.
pub(crate) const BUILD_COMMAND_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);

/// The OS lock serializes cooperating builds; a nonempty lock file records
/// an unsettled launch across cancellation or process loss. Never unlink the
/// lock inode or clear that marker from Drop.
pub(crate) struct WorkspaceBuildLock {
    file: std::fs::File,
    path: PathBuf,
}

impl WorkspaceBuildLock {
    pub(crate) fn acquire(workspace_root: &Path) -> anyhow::Result<Self> {
        let root =
            std::fs::canonicalize(workspace_root).context("build workspace does not exist")?;
        let target = root.join("target");
        std::fs::create_dir_all(&target)
            .context("failed to prepare build workspace lock directory")?;
        let path = target.join(".rustok-build-execution.lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .context("failed to open build workspace lock")?;
        file.try_lock()
            .context("build workspace lock is unavailable")?;
        let lock = Self { file, path };
        lock.require_settled()?;
        Ok(lock)
    }

    fn require_settled(&self) -> anyhow::Result<()> {
        if self.file.metadata()?.len() != 0 {
            bail!(
                "build workspace has an unsettled command; reconcile processes and outputs before clearing {}",
                self.path.display()
            );
        }
        Ok(())
    }

    fn begin(&self) -> anyhow::Result<()> {
        self.require_settled()?;
        self.file
            .set_len(1)
            .context("failed to mark build launch")?;
        self.file
            .sync_all()
            .context("failed to persist build launch")
    }

    fn settle(&self) -> anyhow::Result<()> {
        self.file
            .set_len(0)
            .context("failed to clear settled build launch")?;
        self.file
            .sync_all()
            .context("failed to persist settled build launch")
    }

    pub(crate) async fn run(
        &mut self,
        spec: &BuildCommandSpec,
        budget: Duration,
    ) -> anyhow::Result<()> {
        let deadline = Instant::now()
            .checked_add(budget)
            .context("build command deadline exceeds clock range")?;
        if Instant::now() >= deadline {
            bail!(
                "build command deadline elapsed before launch: {}",
                spec.render()
            );
        }

        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.workdir)
            .env("RUSTOK_MODULES_MANIFEST", &spec.manifest_path)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());

        self.begin()?;
        if Instant::now() >= deadline {
            self.settle()?;
            bail!(
                "build command deadline elapsed before launch: {}",
                spec.render()
            );
        }

        let mut child = match timeout_at(deadline, OwnedNativeChild::spawn(&mut command)).await {
            Ok(Ok(child)) => child,
            Ok(Err(error @ NativeSpawnError::Start(_))) => {
                // The stock owner did not create a running child.
                self.settle()?;
                return Err(error).with_context(|| format!("failed to spawn {}", spec.render()));
            }
            Ok(Err(error)) => {
                return Err(error).with_context(|| {
                    format!(
                        "build command setup failed; workspace requires reconciliation: {}",
                        spec.render()
                    )
                });
            }
            Err(_) => bail!(
                "build command launch timed out; workspace requires reconciliation: {}",
                spec.render()
            ),
        };

        let observed = timeout_at(deadline, child.wait()).await;
        let failure = match observed {
            Ok(Ok(status)) => {
                // A ready future may win a timeout poll after the deadline.
                // Never convert a late observation to successful build evidence.
                if Instant::now() >= deadline {
                    bail!(
                        "build command deadline elapsed; workspace requires reconciliation: {}",
                        spec.render()
                    );
                }
                if status.success() {
                    self.settle()?;
                    return Ok(());
                }
                // Linux wait() verifies the original cooperative group too.
                // Elsewhere failed leaders may leave executing descendants.
                let settled = cfg!(target_os = "linux") && status.code().is_some();
                if settled {
                    self.settle()?;
                }
                let exit_code = status
                    .code()
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "terminated by signal".to_string());
                let diagnostic = if settled {
                    ""
                } else {
                    "; workspace requires reconciliation"
                };
                bail!(
                    "build command failed with exit status {exit_code}{diagnostic}: {}",
                    spec.render()
                );
            }
            Ok(Err(error)) => anyhow::Error::new(error).context("build command settlement failed"),
            Err(_) => anyhow::anyhow!("build command timed out"),
        };

        // Forced cleanup has a separate finite grace inside the shared owner.
        // Even if it succeeds, it is not a clean exit and cannot clear this
        // launch marker or authorize another command in the same workspace.
        let cleanup = child.terminate().await;
        let context = match cleanup {
            Ok(_) => "forced stop observed; workspace requires reconciliation".to_string(),
            Err(error) => {
                format!("forced stop unconfirmed ({error}); workspace requires reconciliation")
            }
        };
        Err(failure.context(format!("{context}: {}", spec.render())))
    }
}

/// Execute one trusted local build command under the workspace lock.
/// Queued builds retain that same lock across the entire ordered pipeline.
pub async fn run_build_command(spec: &BuildCommandSpec) -> anyhow::Result<()> {
    let mut lock = WorkspaceBuildLock::acquire(&spec.workspace_root)?;
    lock.run(spec, BUILD_COMMAND_TIMEOUT).await
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{BuildCommandSpec, build_manifest_snapshot_path};
    use crate::{
        BuildExecutionPlan, BuildRuntimeMode, FrontendArtifactKind, FrontendBuildPlan,
        FrontendBuildTool,
    };

    #[test]
    fn derives_command_spec_from_plan() {
        let plan = BuildExecutionPlan {
            runtime_mode: BuildRuntimeMode::Full,
            cargo_package: "rustok-server".to_string(),
            cargo_profile: "release".to_string(),
            cargo_target: Some("x86_64-unknown-linux-gnu".to_string()),
            cargo_no_default_features: false,
            cargo_features: vec!["embed-admin".to_string()],
            cargo_command: String::new(),
            admin_build: None,
            storefront_build: None,
        };

        let spec = BuildCommandSpec::from_server_plan(
            &plan,
            Path::new("workspace"),
            build_manifest_snapshot_path(uuid::Uuid::nil()),
        );
        assert_eq!(
            spec.args()[0..4],
            ["build", "-p", "rustok-server", "--release"]
        );
        assert!(
            spec.args()
                .contains(&"x86_64-unknown-linux-gnu".to_string())
        );
        assert!(spec.args().contains(&"embed-admin".to_string()));
    }

    #[test]
    fn derives_trunk_command_spec_from_frontend_plan() {
        let plan = FrontendBuildPlan {
            surface: "admin".to_string(),
            tool: FrontendBuildTool::Trunk,
            package: "rustok-admin".to_string(),
            workspace_path: "apps/admin".to_string(),
            profile: "release".to_string(),
            target: None,
            artifact_path: "apps/admin/dist".to_string(),
            artifact_kind: FrontendArtifactKind::Directory,
            cargo_no_default_features: true,
            cargo_features: vec!["hydrate".into(), "ui-blog".into()],
            command: "trunk build --release --no-default-features --features hydrate,ui-blog"
                .to_string(),
        };

        let spec = BuildCommandSpec::from_frontend_plan(
            &plan,
            Path::new("workspace"),
            build_manifest_snapshot_path(uuid::Uuid::nil()),
        )
        .unwrap();
        assert_eq!(spec.program(), "trunk");
        assert_eq!(
            spec.args(),
            [
                "build",
                "--release",
                "--no-default-features",
                "--features",
                "hydrate,ui-blog"
            ]
        );
        assert!(spec.workdir().ends_with("apps/admin"));
    }

    #[cfg(target_os = "linux")]
    fn shell_spec(dir: &Path, script: &str) -> BuildCommandSpec {
        BuildCommandSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            workdir: dir.to_owned(),
            workspace_root: dir.to_owned(),
            manifest_path: dir.join("command-marker"),
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn command_success_and_observed_nonzero_exit_release_launch_marker() {
        use super::{WorkspaceBuildLock, run_build_command};
        let dir = tempfile::tempdir().unwrap();
        let spec = shell_spec(dir.path(), r#"printf '%s' ok > "$RUSTOK_MODULES_MANIFEST""#);
        run_build_command(&spec).await.unwrap();
        assert_eq!(std::fs::read(&spec.manifest_path).unwrap(), b"ok");
        let spec = shell_spec(dir.path(), "exit 7");
        let error = run_build_command(&spec).await.unwrap_err();
        assert!(format!("{error:#}").contains("exit status 7"));
        assert!(WorkspaceBuildLock::acquire(dir.path()).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn direct_command_cannot_bypass_workspace_lock() {
        use super::{WorkspaceBuildLock, run_build_command};
        let dir = tempfile::tempdir().unwrap();
        let lock = WorkspaceBuildLock::acquire(dir.path()).unwrap();
        let mut spec = shell_spec(dir.path(), r#"touch "$RUSTOK_MODULES_MANIFEST""#);
        // A frontend command has a different cwd, but must lock the
        // workspace root, not that frontend's own target directory.
        spec.workdir = dir.path().join("frontend");
        std::fs::create_dir(&spec.workdir).unwrap();
        assert!(run_build_command(&spec).await.is_err());
        assert!(!spec.manifest_path.exists());
        drop(lock);
        run_build_command(&spec).await.unwrap();
        assert!(spec.manifest_path.exists());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn expired_budget_never_starts_or_marks_workspace() {
        use super::WorkspaceBuildLock;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let mut lock = WorkspaceBuildLock::acquire(dir.path()).unwrap();
        let spec = shell_spec(dir.path(), r#"touch "$RUSTOK_MODULES_MANIFEST""#);
        assert!(lock.run(&spec, Duration::ZERO).await.is_err());
        assert!(!spec.manifest_path.exists());
        drop(lock);
        assert!(WorkspaceBuildLock::acquire(dir.path()).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn missing_executable_does_not_leave_a_false_launch_marker() {
        use super::{WorkspaceBuildLock, run_build_command};
        let dir = tempfile::tempdir().unwrap();
        let mut spec = shell_spec(dir.path(), "exit 0");
        spec.program = dir.path().join("missing").to_string_lossy().into_owned();
        assert!(run_build_command(&spec).await.is_err());
        assert!(WorkspaceBuildLock::acquire(dir.path()).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn signaled_command_keeps_launch_marker() {
        use super::{WorkspaceBuildLock, run_build_command};
        let dir = tempfile::tempdir().unwrap();
        let spec = shell_spec(dir.path(), "kill -TERM $$");
        let error = run_build_command(&spec).await.unwrap_err();
        assert!(format!("{error:#}").contains("terminated by signal"));
        assert!(WorkspaceBuildLock::acquire(dir.path()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn timeout_and_residual_children_cannot_authorize_another_command() {
        use super::WorkspaceBuildLock;
        use std::time::Duration;
        for (script, budget, diagnostic) in [
            ("sleep 10", Duration::from_secs(1), "timed out"),
            (
                "sleep 10 & exit 0",
                Duration::from_secs(5),
                "executing process-group members",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut lock = WorkspaceBuildLock::acquire(dir.path()).unwrap();
            let error = lock
                .run(&shell_spec(dir.path(), script), budget)
                .await
                .unwrap_err();
            let message = format!("{error:#}");
            assert!(message.contains(diagnostic), "{message}");
            assert!(message.contains("forced stop observed"), "{message}");
            let next = shell_spec(dir.path(), r#"touch "$RUSTOK_MODULES_MANIFEST""#);
            assert!(lock.run(&next, Duration::from_secs(5)).await.is_err());
            assert!(!next.manifest_path.exists());
            drop(lock);
            assert!(WorkspaceBuildLock::acquire(dir.path()).is_err());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn cancelled_future_leaves_launch_marker_and_stops_original_group() {
        use super::{WorkspaceBuildLock, run_build_command};
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let spec = shell_spec(
            dir.path(),
            r#"printf ready > "$RUSTOK_MODULES_MANIFEST"; sleep 2; printf late >> "$RUSTOK_MODULES_MANIFEST""#,
        );
        let mut run = Box::pin(run_build_command(&spec));
        tokio::select! {
            result = &mut run => panic!("fixture did not stay running: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    if std::fs::read(&spec.manifest_path).is_ok_and(|bytes| bytes == b"ready") {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }) => result.unwrap(),
        }
        drop(run);
        assert!(WorkspaceBuildLock::acquire(dir.path()).is_err());
        // A finite delayed write detects a survivor without leaving a long
        // running fixture if the regression fails.
        tokio::time::sleep(Duration::from_millis(2200)).await;
        assert_eq!(std::fs::read(&spec.manifest_path).unwrap(), b"ready");
    }
}

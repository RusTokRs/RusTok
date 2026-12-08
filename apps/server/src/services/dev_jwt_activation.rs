//! Opt-in bridge to the existing isolated-host deployment command.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use rustok_auth::{
    AccessActivationOutcome, AccessActivationPort, AccessActivationSelection, JwtLeaseReadiness,
    JwtOperationalMetrics, SharedAccessActivation,
};
use tokio::{process::Command, sync::Mutex};
use uuid::Uuid;

use crate::error::{Error, Result};

struct DevJwtActivation {
    source: PathBuf,
    candidate: PathBuf,
    script: PathBuf,
    read_token_file: PathBuf,
    server_bin: PathBuf,
    port: u16,
    view: JwtLeaseReadiness,
    authority: JwtOperationalMetrics,
    operation: Mutex<()>,
}

pub(crate) struct DevJwtActivationConfig {
    source: PathBuf,
    candidate: PathBuf,
    script: PathBuf,
    read_token_file: PathBuf,
    server_bin: PathBuf,
    port: u16,
}

impl DevJwtActivationConfig {
    pub(crate) fn from_env(source: &Path, port: u16, production: bool) -> Result<Option<Self>> {
        let Some(directory) = std::env::var_os("RUSTOK_DEV_JWT_ACTIVATION_DIR") else {
            return Ok(None);
        };
        let invalid = || {
            Error::BadRequest("Invalid isolated development JWT activation configuration".into())
        };
        if production || !cfg!(unix) {
            return Err(invalid());
        }
        let directory = PathBuf::from(directory);
        if !directory.is_absolute() || port == 0 {
            return Err(invalid());
        }
        let directory = directory.canonicalize().map_err(|_| invalid())?;
        if source
            .symlink_metadata()
            .map_err(|_| invalid())?
            .file_type()
            .is_symlink()
        {
            return Err(invalid());
        }
        let source = source.canonicalize().map_err(|_| invalid())?;
        if !directory.is_dir() || !source.is_file() {
            return Err(invalid());
        }
        let script = directory.join("activate-jwt-access-key.py");
        let candidate = directory.join("jwt-next.json");
        let read_token_file = directory.join("host-read-token");
        if !script.is_file() || !read_token_file.is_file() || source == candidate {
            return Err(invalid());
        }
        Ok(Some(Self {
            source,
            candidate,
            script,
            read_token_file,
            server_bin: std::env::current_exe().map_err(|_| invalid())?,
            port,
        }))
    }

    pub(crate) fn into_control(
        self,
        view: JwtLeaseReadiness,
        authority: JwtOperationalMetrics,
    ) -> SharedAccessActivation {
        SharedAccessActivation(Arc::new(DevJwtActivation {
            source: self.source,
            candidate: self.candidate,
            script: self.script,
            read_token_file: self.read_token_file,
            server_bin: self.server_bin,
            port: self.port,
            view,
            authority,
            operation: Mutex::new(()),
        }))
    }
}

#[async_trait::async_trait]
impl AccessActivationPort for DevJwtActivation {
    async fn prepared_for(&self, selection: &AccessActivationSelection) -> bool {
        let Some(next_generation) = selection.generation.checked_add(1) else {
            return false;
        };
        let Ok(Ok(bytes)) = tokio::time::timeout(
            Duration::from_secs(2),
            crate::host::read_jwt_keyring_file(&self.candidate),
        )
        .await
        else {
            return false;
        };
        #[derive(serde::Deserialize)]
        struct CandidateHeader {
            generation: u64,
            access: AccessHeader,
        }
        #[derive(serde::Deserialize)]
        struct AccessHeader {
            keyring: KeyringHeader,
        }
        #[derive(serde::Deserialize)]
        struct KeyringHeader {
            active_kid: String,
        }
        serde_json::from_slice::<CandidateHeader>(&bytes).is_ok_and(|candidate| {
            candidate.generation == next_generation
                && candidate.access.keyring.active_kid == selection.kid
        })
    }

    async fn activate(
        &self,
        actor: Uuid,
        selection: AccessActivationSelection,
    ) -> AccessActivationOutcome {
        use AccessActivationOutcome::{LocallyActive, NotStarted, Unconfirmed};

        if actor.is_nil()
            || AccessActivationSelection::parse(
                &selection.generation.to_string(),
                selection.kid.clone(),
            )
            .is_none()
        {
            return NotStarted;
        }
        let Ok(_guard) = self.operation.try_lock() else {
            return NotStarted;
        };
        if !self.prepared_for(&selection).await {
            return NotStarted;
        }
        let Ok(before) = self.view.access_signing_observation() else {
            return NotStarted;
        };
        let Some(expected) = before
            .signer
            .filter(|_| before.generation == selection.generation)
            .and_then(|signer| {
                signer
                    .verification_only
                    .into_iter()
                    .find(|key| key.kid == selection.kid)
            })
        else {
            return NotStarted;
        };
        if !matches!(
            self.authority
                .isolated_access_promotion_ready(selection.generation, &selection.kid)
                .await,
            Ok(true)
        ) {
            return NotStarted;
        }

        // All file paths are fixed by the local operator. Browser inputs are
        // typed identifier arguments, never shell source, a path or a token.
        let mut command = Command::new("python3");
        command
            .arg(&self.script)
            .arg("activate")
            .arg("--active")
            .arg(&self.source)
            .arg("--candidate")
            .arg(&self.candidate)
            .arg("--server-bin")
            .arg(&self.server_bin)
            .arg("--host-token-file")
            .arg(&self.read_token_file)
            .arg(format!("--expected-generation={}", selection.generation))
            .arg(format!("--kid={}", selection.kid))
            .arg(format!("--port={}", self.port))
            .arg("--wait=12")
            .arg("--confirm")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => return NotStarted,
        };
        tracing::info!(%actor, generation = selection.generation, kid = %selection.kid,
            "Isolated JWT activation requested");
        if !matches!(
            tokio::time::timeout(Duration::from_secs(85), child.wait()).await,
            Ok(Ok(status)) if status.success()
        ) {
            return Unconfirmed;
        }

        match self.view.access_signing_observation() {
            Ok(after)
                if after.generation == selection.generation + 1
                    && after.signer.as_ref().is_some_and(|signer| {
                        signer.kid == selection.kid && signer.algorithm == expected.algorithm
                    }) =>
            {
                tracing::info!(%actor, generation = after.generation, kid = %selection.kid,
                    "Isolated JWT activation confirmed on this replica");
                LocallyActive
            }
            _ => Unconfirmed,
        }
    }
}

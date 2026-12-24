//! Bounded local supervision of the exact offline verifier.

use rustok_runtime::{NativeRoleProbeSnapshot, NativeStartupProbeResponse};
use thiserror::Error;

use crate::native_lease::{NativeAssignmentLease, NativeClient};

#[derive(Debug, Error)]
pub(super) enum StartupProbeError {
    #[cfg(not(any(target_os = "linux", windows)))]
    #[error("native startup probing is unsupported on this host")]
    Unsupported,
    #[cfg(any(target_os = "linux", windows))]
    #[error("could not start the verified native verifier")]
    Spawn,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier setup failed; forced exit confirmed")]
    SetupStopped,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier did not exit successfully")]
    Exit,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier did not return its exact bounded challenge response")]
    Reply,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier exceeded its deadline")]
    Timeout,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier termination was not confirmed")]
    Cleanup,
}

/// Keep the child outside the watched observation future. Lease loss
/// cancels that future, not ownership of the process or its private image.
#[cfg(any(target_os = "linux", windows))]
pub(super) async fn run(
    snapshot: NativeRoleProbeSnapshot,
    lease: Option<(&mut NativeAssignmentLease, &mut NativeClient)>,
) -> Result<Result<NativeStartupProbeResponse, StartupProbeError>, String> {
    use crate::native_process::{NativeSpawnError, OwnedNativeChild};
    use std::{process::Stdio, time::Duration};
    use tokio::{io::AsyncReadExt, time::timeout};
    use uuid::Uuid;

    const MAX_REPLY_BYTES: usize = 4096;
    const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

    if lease.is_none() && !cfg!(test) {
        return Err("native startup probe requires a live assignment lease".into());
    }
    let nonce = Uuid::new_v4();
    let mut command = match crate::native_process::command(&snapshot) {
        Ok(command) => command,
        Err(_) => return Ok(Err(StartupProbeError::Spawn)),
    };
    command
        .arg(rustok_runtime::NATIVE_STARTUP_PROBE_COMMAND)
        .arg(nonce.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = match OwnedNativeChild::spawn(&mut command).await {
        Ok(child) => child,
        Err(NativeSpawnError::Start(_)) => return Ok(Err(StartupProbeError::Spawn)),
        Err(error @ NativeSpawnError::SetupStopped(_)) => {
            tracing::warn!(%error, "native startup probe setup failed");
            return Ok(Err(StartupProbeError::SetupStopped));
        }
        Err(error @ NativeSpawnError::SetupUnconfirmed(_)) => {
            tracing::warn!(%error, "native startup probe setup cleanup unconfirmed");
            return Ok(Err(StartupProbeError::Cleanup));
        }
    };
    let observe = async {
        let stdout = child.take_stdout().ok_or(StartupProbeError::Reply)?;
        timeout(STARTUP_TIMEOUT, async {
            let mut output = Vec::new();
            stdout
                .take((MAX_REPLY_BYTES + 1) as u64)
                .read_to_end(&mut output)
                .await
                .map_err(|_| StartupProbeError::Reply)?;
            if output.len() > MAX_REPLY_BYTES {
                return Err(StartupProbeError::Reply);
            }
            if !child
                .wait()
                .await
                .map_err(|_| StartupProbeError::Exit)?
                .success()
            {
                return Err(StartupProbeError::Exit);
            }
            let response: NativeStartupProbeResponse =
                serde_json::from_slice(&output).map_err(|_| StartupProbeError::Reply)?;
            if !response.matches_challenge(nonce) {
                return Err(StartupProbeError::Reply);
            }
            Ok(response)
        })
        .await
        .unwrap_or(Err(StartupProbeError::Timeout))
    };
    let result = match lease {
        Some((lease, client)) => lease.watch(client, observe).await,
        // Direct fixture execution uses no controller.
        None => Ok(observe.await),
    };
    let cleanup = crate::native_process::terminate_owned_child(&mut child).await;
    match result {
        Ok(observation) => Ok(cleanup
            .map_err(|_| StartupProbeError::Cleanup)
            .and(observation)),
        Err(error) if cleanup.is_err() => Err(format!(
            "{error}; native startup verifier termination was not confirmed"
        )),
        Err(error) => Err(error),
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(super) async fn run(
    _snapshot: NativeRoleProbeSnapshot,
    _lease: Option<(&mut NativeAssignmentLease, &mut NativeClient)>,
) -> Result<Result<NativeStartupProbeResponse, StartupProbeError>, String> {
    Ok(Err(StartupProbeError::Unsupported))
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

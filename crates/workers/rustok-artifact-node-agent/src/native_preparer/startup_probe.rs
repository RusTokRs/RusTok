//! Bounded local supervision of the exact offline verifier.

use rustok_runtime::{NativeRoleProbeSnapshot, NativeStartupProbeResponse};
use thiserror::Error;

#[derive(Debug, Error)]
pub(super) enum StartupProbeError {
    #[cfg(not(any(target_os = "linux", windows)))]
    #[error("native startup probing is unsupported on this host")]
    Unsupported,
    #[cfg(any(target_os = "linux", windows))]
    #[error("could not start the verified native verifier")]
    Spawn,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier did not exit successfully")]
    Exit,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier did not return its exact bounded challenge response")]
    Reply,
    #[cfg(any(target_os = "linux", windows))]
    #[error("native startup verifier exceeded its deadline")]
    Timeout,
}

#[cfg(any(target_os = "linux", windows))]
pub(super) async fn run(
    snapshot: NativeRoleProbeSnapshot,
) -> Result<NativeStartupProbeResponse, StartupProbeError> {
    use std::{process::Stdio, time::Duration};
    use tokio::{io::AsyncReadExt, time::timeout};
    use uuid::Uuid;

    const MAX_REPLY_BYTES: usize = 4096;
    const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
    const STOP_TIMEOUT: Duration = Duration::from_secs(3);

    let nonce = Uuid::new_v4();
    // Run the private verified copy, never the shared materialization path.
    let mut child = crate::native_process::command(&snapshot)
        .map_err(|_| StartupProbeError::Spawn)?
        .arg(rustok_runtime::NATIVE_STARTUP_PROBE_COMMAND)
        .arg(nonce.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| StartupProbeError::Spawn)?;
    let stdout = child.stdout.take().ok_or(StartupProbeError::Reply)?;
    let result = timeout(STARTUP_TIMEOUT, async {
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
    .unwrap_or(Err(StartupProbeError::Timeout));
    if result.is_err()
        && !matches!(child.try_wait(), Ok(Some(_)))
        && !matches!(timeout(STOP_TIMEOUT, child.kill()).await, Ok(Ok(())))
    {
        tracing::warn!("could not confirm the offline startup verifier was reaped");
    }
    result
}

#[cfg(not(any(target_os = "linux", windows)))]
pub(super) async fn run(
    _snapshot: NativeRoleProbeSnapshot,
) -> Result<NativeStartupProbeResponse, StartupProbeError> {
    Err(StartupProbeError::Unsupported)
}

#[cfg(all(test, target_os = "linux"))]
mod tests;

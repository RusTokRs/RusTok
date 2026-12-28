//! Owner-lease supervision of the shared exact offline verifier.
use crate::native_lease::{NativeAssignmentLease, NativeClient};
pub(super) use rustok_runtime::NativeStartupProbeError as StartupProbeError;
use rustok_runtime::{NativeRoleProbeSnapshot, NativeStartupProbeResponse};

#[cfg(any(target_os = "linux", windows))]
pub(super) async fn run(
    snapshot: NativeRoleProbeSnapshot,
    lease: Option<(&mut NativeAssignmentLease, &mut NativeClient)>,
) -> Result<Result<NativeStartupProbeResponse, StartupProbeError>, String> {
    if lease.is_none() && !cfg!(test) {
        return Err("native startup probe requires a live assignment lease".into());
    }
    let mut probe = match rustok_runtime::NativeStartupProbe::start(snapshot).await {
        Ok(probe) => probe,
        Err(error) => return Ok(Err(error)),
    };
    let result = match lease {
        Some((lease, client)) => lease.watch(client, probe.observe()).await,
        None => Ok(probe.observe().await),
    };
    let cleanup = probe.settle().await;
    match result {
        Ok(observation) => Ok(cleanup.and(observation)),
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

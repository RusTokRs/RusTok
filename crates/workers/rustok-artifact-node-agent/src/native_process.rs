//! Native deployment adapter over the shared host process owner.
pub(crate) use rustok_runtime::native_process::{
    NativeEofEscalation, NativeSpawnError, NativeStopHandle, OwnedNativeChild, child_running,
    command, signal_abandoned_child, terminate_raw_child, validate_drain_child, wait_clean_child,
};
pub(crate) const NATIVE_DRAIN_GRACE: std::time::Duration = std::time::Duration::from_secs(15);

mod termination;
pub(crate) use termination::{
    confirm_clean_exit, terminate_after_failure, terminate_after_managed_core_failure,
    terminate_owned_child,
};

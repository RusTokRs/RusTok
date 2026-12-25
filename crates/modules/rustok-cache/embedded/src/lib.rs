//! Native Cache-owned process-local primitives; no distributed runtime authority.

#[cfg(feature = "value-cache")]
mod local;
#[cfg(feature = "admission")]
mod local_admission_state;
#[cfg(feature = "value-cache")]
mod tenant_local_versions;
mod window;

#[cfg(feature = "value-cache")]
pub use local::LocalCache;
#[cfg(feature = "admission")]
pub use local_admission_state::{
    BoundedLocalAdmissionState, LocalAdmissionMutation, LocalAdmissionStateError,
};
#[cfg(feature = "value-cache")]
pub use tenant_local_versions::{TenantCacheInvalidation, TenantCacheVersions};
pub use window::{
    MAX_FIXED_WINDOW, MIN_FIXED_WINDOW, fixed_window_millis, fixed_window_reset_seconds,
    normalize_fixed_window,
};

/// Minimum meaningful cache TTL; a shorter positive TTL is rounded up by the backends anyway.
pub const MIN_CACHE_BACKEND_TTL: std::time::Duration = std::time::Duration::from_millis(1);

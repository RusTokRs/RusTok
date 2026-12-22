//! Leptos bindings for the module-owned Auth client.

mod client;
pub mod components;
pub mod context;
#[cfg(any(feature = "ssr", feature = "hydrate"))]
mod document;
pub mod hooks;
mod realm;
#[cfg(feature = "ssr")]
pub mod ssr;
pub mod storage;

pub use client::{AuthorizedBrowserClient, OptionalAuthorizedBrowserClient};
pub use components::{GuestRoute, ProtectedRoute, RequireAuth};
pub use context::{
    AUTH_SCOPE_CHANGE_EVENT, AUTH_SCOPE_CHANGE_STORAGE_KEY, AuthContext, AuthProvider,
    provide_auth_context,
};
#[cfg(any(feature = "ssr", feature = "hydrate"))]
pub use document::DocumentAuthBinding;
#[cfg(all(
    any(feature = "ssr", feature = "hydrate"),
    any(test, target_arch = "wasm32")
))]
pub use document::{DocumentAuthAdmission, DocumentAuthHandoff, DocumentAuthHandoffStatus};
pub use hooks::{
    use_auth, use_auth_error, use_current_user, use_is_authenticated, use_is_loading,
    use_is_token_valid, use_session, use_tenant, use_token,
};
pub use storage::{ServerAuthSnapshot, provide_server_auth_snapshot};

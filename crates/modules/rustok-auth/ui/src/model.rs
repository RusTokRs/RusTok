//! Framework-neutral client identity and session contracts.
//!
//! The shared value definitions remain in `rustok-ui-auth`; Auth owns their
//! lifecycle, transport, and framework bindings in this module package.

pub use rustok_ui_auth::{AuthError, AuthSession, AuthUser};

mod scope;

pub use scope::ClientAuthScope;

/// Presentation state for a protected document. Only `Admitted` mounts the
/// protected outlet. `Unconfirmed` does not mean that the user was signed out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtectedRouteStatus {
    Checking,
    Admitted,
    VerifyEmail,
    SignIn,
    /// A logout was not confirmed. Retry is dispatched only for the captured scope.
    SignOutUnconfirmed(Option<ClientAuthScope>),
    Unconfirmed,
}

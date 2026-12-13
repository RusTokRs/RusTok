//! Framework-neutral client identity and session contracts.
//!
//! The shared value definitions remain in `rustok-ui-auth`; Auth owns their
//! lifecycle, transport, and framework bindings in this module package.

pub use rustok_ui_auth::{AuthError, AuthSession, AuthUser};

mod scope;

pub use scope::ClientAuthScope;

/// A verified projection may retain credentials for recovery without admitting
/// them to protected requests. Use the shared access-token safety window.
pub(crate) fn access_session_is_usable(session: &AuthSession, user: &AuthUser, now: i64) -> bool {
    !user.email_verification_required && !session.is_expired(now)
}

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

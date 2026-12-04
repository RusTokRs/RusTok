#[cfg(feature = "server")]
mod auth;
mod channel;
#[cfg(feature = "server")]
mod host_authority;
#[cfg(feature = "server")]
mod oauth_scope;
#[cfg(feature = "server")]
mod principal;
mod principal_kind;
#[cfg(feature = "server")]
mod tenant;

#[cfg(feature = "server")]
pub use auth::{
    AuthContext, AuthContextExtension, AuthPrincipalContext, AuthPrincipalContextExtension,
    OptionalAuthContext, has_any_effective_permission, has_effective_permission,
    restrict_permissions_to_scopes,
};
pub use channel::{
    ChannelContext, ChannelResolutionOutcome, ChannelResolutionSource, ChannelResolutionStage,
    ChannelResolutionTraceStep,
};
#[cfg(feature = "server")]
pub use channel::{ChannelContextExt, ChannelContextExtension, OptionalChannel};
#[cfg(feature = "server")]
pub use host_authority::{
    HOST_AUTHORITY_REQUIRED, HostAuthority, HostAuthorityContext, authorizes_host_or_permission,
    current_host_authority, with_host_authority_scope,
};
#[cfg(feature = "server")]
pub use oauth_scope::{is_oauth_scope_token, parse_oauth_scope_parameter, scope_matches};
pub use principal_kind::AuthPrincipalKind;
#[cfg(feature = "server")]
pub use tenant::{OptionalTenant, TenantContext, TenantContextExt, TenantContextExtension};

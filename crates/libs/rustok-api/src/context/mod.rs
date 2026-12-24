#[cfg(feature = "server")]
mod auth;
mod channel;
#[cfg(feature = "server")]
mod host_authority;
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
pub use oauth_scope::{
    MAX_OAUTH_SCOPE_BYTES, MAX_OAUTH_SCOPE_COUNT, MAX_OAUTH_SCOPE_TOKEN_BYTES,
    is_oauth_scope_token, oauth_scope_list_is_bounded, parse_oauth_scope_parameter, scope_matches,
};
pub use principal_kind::AuthPrincipalKind;
#[cfg(feature = "server")]
pub use tenant::{OptionalTenant, TenantContext, TenantContextExt, TenantContextExtension};

/// Public login form binding. It is never proof of membership or authority.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum LoginTenant {
    Select,
    Fixed { slug: String },
}

impl LoginTenant {
    pub const PATH: &'static str = "/api/auth/login-options";
}

/// Trusted scope resolved by the host. Carrying these values does not grant
/// authority; HTTP extraction still requires the server's trusted extensions.
#[derive(Debug, Clone)]
pub struct RequestContext {
    pub tenant_id: uuid::Uuid,
    pub user_id: Option<uuid::Uuid>,
    pub channel_id: Option<uuid::Uuid>,
    pub channel_slug: Option<String>,
    pub channel_resolution_source: Option<ChannelResolutionSource>,
    pub locale: String,
    pub correlation_id: String,
}

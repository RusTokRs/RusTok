use super::TenantContext;
use axum::{
    extract::FromRequestParts,
    http::{Extensions, StatusCode, request::Parts},
};

impl TenantContext {
    /// Bind a user-scoped operation to the active workspace resolved by the host.
    /// The caller still enforces the operation's permissions.
    pub fn matches_actor(&self, auth: &super::AuthContext) -> bool {
        self.is_active && !self.id.is_nil() && !auth.user_id.is_nil() && auth.tenant_id == self.id
    }

    pub fn get_setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.settings
            .get(key)
            .and_then(|value| serde_json::from_value(value.clone()).ok())
    }
}

#[derive(Clone, Debug)]
pub struct TenantContextExtension(pub TenantContext);

pub trait TenantContextExt {
    fn tenant_context(&self) -> Option<&TenantContext>;
}

impl TenantContextExt for Parts {
    fn tenant_context(&self) -> Option<&TenantContext> {
        self.extensions
            .get::<TenantContextExtension>()
            .map(|ext| &ext.0)
    }
}

impl TenantContextExt for Extensions {
    fn tenant_context(&self) -> Option<&TenantContext> {
        self.get::<TenantContextExtension>().map(|ext| &ext.0)
    }
}

impl<S> FromRequestParts<S> for TenantContext
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, String);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<TenantContextExtension>()
            .map(|ext| ext.0.clone())
            .ok_or((
                StatusCode::INTERNAL_SERVER_ERROR,
                "TenantContext not found. Did you forget TenantMiddleware?".to_string(),
            ))
    }
}

#[derive(Clone, Debug)]
pub struct OptionalTenant(pub Option<TenantContext>);

impl<S> FromRequestParts<S> for OptionalTenant
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, String);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(
            parts
                .extensions
                .get::<TenantContextExtension>()
                .map(|ext| ext.0.clone()),
        ))
    }
}

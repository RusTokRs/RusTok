//! GraphQL adapters for the newsletter module.

mod mutation;
mod query;
mod types;

pub use mutation::NewsletterMutation;
pub use query::NewsletterQuery;

use sea_orm::DatabaseConnection;
use std::sync::Arc;

/// Runtime data attached to the GraphQL schema for newsletter resolvers.
pub struct NewsletterGraphqlRuntimeData {
    pub db: DatabaseConnection,
}

impl NewsletterGraphqlRuntimeData {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

/// Authorize an operator and reuse the host's resolved storage binding.
pub(super) async fn require_newsletter_admin(
    ctx: &async_graphql::Context<'_>,
    binding_hint: Option<uuid::Uuid>,
    permissions: &[rustok_api::Permission],
) -> async_graphql::Result<rustok_api::StorageScope> {
    use async_graphql::FieldError;
    use rustok_api::graphql::GraphQLError;

    let auth = ctx
        .data::<rustok_api::AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    if !rustok_api::has_any_effective_permission(&auth.permissions, permissions) {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Permission denied: newsletter access required",
        ));
    }
    public_storage(ctx, binding_hint).await
}

/// Admit subscriptions and confirmation against the active host binding.
pub(super) async fn public_storage(
    ctx: &async_graphql::Context<'_>,
    binding_hint: Option<uuid::Uuid>,
) -> async_graphql::Result<rustok_api::StorageScope> {
    let (storage, _) = rustok_api::StorageScope::graphql(ctx, binding_hint)?;
    rustok_api::graphql::require_module_enabled(ctx, "newsletter").await?;
    Ok(storage)
}

pub(super) fn public_error(error: crate::NewsletterError) -> async_graphql::Error {
    if let crate::NewsletterError::Database(_) = error {
        tracing::warn!("Newsletter storage operation failed");
        return async_graphql::Error::new("Newsletter storage is temporarily unavailable");
    }
    async_graphql::Error::new(error.to_string())
}

/// Error type for newsletter GraphQL runtime initialization.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct NewsletterGraphqlRuntimeError(pub String);

impl From<&str> for NewsletterGraphqlRuntimeError {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for NewsletterGraphqlRuntimeError {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<NewsletterGraphqlRuntimeError> for String {
    fn from(e: NewsletterGraphqlRuntimeError) -> Self {
        e.0
    }
}

/// Factory function to attach newsletter runtime data to the GraphQL context.
pub fn attach_schema_data(
    inputs: &rustok_api::graphql::GraphqlRuntimeInputs,
) -> Result<Arc<NewsletterGraphqlRuntimeData>, NewsletterGraphqlRuntimeError> {
    Ok(Arc::new(NewsletterGraphqlRuntimeData::new(
        inputs.db_clone(),
    )))
}

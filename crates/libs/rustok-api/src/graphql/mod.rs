mod common;
mod contribution;
mod errors;
mod read_authority;

pub use common::{
    PageInfo, PaginationInput, decode_cursor, encode_cursor, extract_graphql_context,
    require_bound_graphql_auth, require_graphql_auth, require_module_enabled,
    require_modules_enabled, resolve_graphql_locale, resolve_graphql_tenant_id,
};
pub use contribution::GraphqlContributionDescriptor;
#[cfg(feature = "server")]
pub use contribution::GraphqlRuntimeInputs;

/// Host-provided public Search quota for module-owned GraphQL fields.
#[derive(Clone, Copy)]
pub struct PublicSearchGuard(
    pub  for<'a, 'ctx> fn(
        &'a async_graphql::Context<'ctx>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = async_graphql::Result<()>> + Send + 'a>,
    >,
);

impl PublicSearchGuard {
    pub async fn enforce(context: &async_graphql::Context<'_>) -> async_graphql::Result<()> {
        match context.data_opt::<Self>() {
            Some(guard) => (guard.0)(context).await,
            None => Ok(()),
        }
    }
}
pub use errors::{ErrorCode, GraphQLError};
pub use read_authority::{
    GraphqlReadAuthority, GraphqlReadAuthorityHandle, require_live_graphql_read,
};

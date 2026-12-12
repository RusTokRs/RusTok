mod mutation;
mod query;
mod types;

pub use mutation::MediaMutation;
pub use query::MediaQuery;
pub use types::*;

pub(crate) const MODULE_SLUG: &str = "media";

use async_graphql::{Context, ErrorExtensions, FieldError};
use rustok_api::{
    Action, AuthContext, Permission, PortErrorKind, Resource, TenantContext, graphql::GraphQLError,
    has_effective_permission,
};
use uuid::Uuid;

use crate::{MediaError, ports::media_error_to_port_error};

// The optional argument is an assertion, never tenant authority. CSR can
// send the tenant slug in the canonical transport header; UUID clients
// can keep supplying their existing explicit assertion.
fn authorize_media_tenant(
    ctx: &Context<'_>,
    requested: Option<Uuid>,
    action: Action,
) -> async_graphql::Result<Uuid> {
    let auth = ctx
        .data::<AuthContext>()
        .map_err(|_| <FieldError as GraphQLError>::unauthenticated())?;
    let tenant = ctx.data::<TenantContext>()?;
    let requested = requested.unwrap_or(tenant.id);
    if requested.is_nil() {
        return Err(<FieldError as GraphQLError>::bad_user_input(
            "tenant ID cannot be nil",
        ));
    }
    if tenant.id.is_nil()
        || auth.tenant_id.is_nil()
        || auth.tenant_id != tenant.id
        || requested != tenant.id
    {
        return Err(<FieldError as GraphQLError>::permission_denied(
            "Media operations must use the current authenticated tenant",
        ));
    }
    let permission = Permission::new(Resource::Media, action);
    if !has_effective_permission(&auth.permissions, &permission) {
        return Err(<FieldError as GraphQLError>::permission_denied(&format!(
            "Permission required: {permission}"
        )));
    }
    Ok(tenant.id)
}

fn media_graphql_error(error: MediaError) -> FieldError {
    let error = media_error_to_port_error(error);
    let field_error = match error.kind {
        PortErrorKind::Validation => <FieldError as GraphQLError>::bad_user_input(&error.message),
        PortErrorKind::NotFound => <FieldError as GraphQLError>::not_found(&error.message),
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(&error.message),
        PortErrorKind::Conflict => <FieldError as GraphQLError>::conflict(&error.message),
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            <FieldError as GraphQLError>::internal_error("Media is temporarily unavailable")
        }
    };
    field_error.extend_with(|_, extensions| {
        extensions.set("retryable", error.retryable);
    })
}

#[cfg(test)]
mod error_tests {
    use super::*;
    use async_graphql::Value;
    use uuid::Uuid;

    #[test]
    fn graphql_media_tenant_argument_is_optional_without_removing_explicit_uuid_support() {
        let schema = async_graphql::Schema::build(
            MediaQuery,
            MediaMutation,
            async_graphql::EmptySubscription,
        )
        .finish();
        let sdl = schema.sdl();
        for field in [
            "mediaUsage",
            "mediaItem",
            "mediaTranslations",
            "deleteMedia",
            "upsertMediaTranslation",
        ] {
            let declaration = sdl
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("{field}(")))
                .unwrap();
            assert!(declaration.contains("tenantId: UUID"), "{declaration}");
            assert!(!declaration.contains("tenantId: UUID!"), "{declaration}");
        }
    }

    #[test]
    fn graphql_media_errors_preserve_retryability_without_changing_codes() {
        for (source, retryable) in [
            (MediaError::RenditionInProgress(Uuid::new_v4()), true),
            (MediaError::UploadSessionExpired(Uuid::new_v4()), false),
            (
                MediaError::ImageProcessing(crate::image::ImageProcessingError::Timeout),
                true,
            ),
            (MediaError::InvalidFilenameSearch, false),
        ] {
            let error = media_graphql_error(source);
            assert_eq!(
                error.extensions.as_ref().and_then(|e| e.get("retryable")),
                Some(&Value::from(retryable))
            );
        }
    }

    #[test]
    fn graphql_media_errors_keep_domain_codes_and_hide_database_diagnostics() {
        for (error, expected_code) in [
            (MediaError::InvalidFilenameSearch, "BAD_USER_INPUT"),
            (MediaError::NotFound(Uuid::new_v4()), "NOT_FOUND"),
            (MediaError::AssetReferenced(Uuid::new_v4()), "CONFLICT"),
            (MediaError::Forbidden, "PERMISSION_DENIED"),
            (
                MediaError::ImageProcessing(crate::image::ImageProcessingError::Timeout),
                "INTERNAL_ERROR",
            ),
            (
                MediaError::ImageProcessing(crate::image::ImageProcessingError::WorkerJoin(
                    "private diagnostic".into(),
                )),
                "INTERNAL_ERROR",
            ),
            (
                MediaError::Db(sea_orm::DbErr::Custom("private diagnostic".to_string())),
                "INTERNAL_ERROR",
            ),
        ] {
            let error = media_graphql_error(error);
            assert_eq!(
                error
                    .extensions
                    .as_ref()
                    .and_then(|extensions| extensions.get("code")),
                Some(&Value::from(expected_code))
            );
            assert!(!error.message.contains("private diagnostic"));
        }
    }
}

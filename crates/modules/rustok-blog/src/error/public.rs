use async_graphql::{Error as GraphqlError, ErrorExtensions};
use axum::http::StatusCode;
use rustok_core::error::{ErrorKind, RichError};
use rustok_web::HttpError;

use crate::BlogError;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct BlogPublicError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

impl BlogPublicError {
    /// Safe descriptor for host/runtime failures that must not expose infrastructure details.
    pub fn internal() -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR.as_u16(),
            code: ErrorKind::Internal.error_code().to_string(),
            message: "The Blog operation could not be completed".to_string(),
        }
    }
}

impl From<BlogError> for BlogPublicError {
    fn from(error: BlogError) -> Self {
        let rich: RichError = error.into();
        let internal = matches!(rich.kind, ErrorKind::Database | ErrorKind::Internal);
        let status = if internal {
            StatusCode::INTERNAL_SERVER_ERROR.as_u16()
        } else {
            rich.status_code
        };
        let code = if internal {
            ErrorKind::Internal.error_code().to_string()
        } else {
            rich.error_code
                .unwrap_or_else(|| rich.kind.error_code().to_string())
        };
        let message = if internal {
            "The Blog operation could not be completed".to_string()
        } else {
            rich.user_message.unwrap_or_else(|| match rich.kind {
                ErrorKind::Validation => "Invalid Blog request".to_string(),
                ErrorKind::Unauthenticated => "Authentication required".to_string(),
                ErrorKind::Forbidden => "Access denied".to_string(),
                ErrorKind::NotFound => "The requested Blog resource was not found".to_string(),
                ErrorKind::Conflict => "The Blog resource changed concurrently".to_string(),
                ErrorKind::RateLimited => "Too many Blog requests".to_string(),
                ErrorKind::Database | ErrorKind::Internal => {
                    "The Blog operation could not be completed".to_string()
                }
                ErrorKind::ExternalService => {
                    "A required Blog dependency is unavailable".to_string()
                }
                ErrorKind::Timeout => "A required Blog dependency timed out".to_string(),
                ErrorKind::BusinessLogic => "The Blog operation is not allowed".to_string(),
            })
        };

        Self {
            status,
            code,
            message,
        }
    }
}

pub(crate) fn to_http_error(error: BlogError) -> HttpError {
    let public = BlogPublicError::from(error);
    let status = StatusCode::from_u16(public.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    HttpError::new(status, public.code, public.message)
}

pub(crate) fn to_graphql_error(error: BlogError) -> GraphqlError {
    let rejected = matches!(
        &error,
        BlogError::CreationRejected(_)
            | BlogError::EditRejected(_)
            | BlogError::ModerationRejected(_)
    );
    let public = BlogPublicError::from(error);
    GraphqlError::new(public.message).extend_with(|_, extensions| {
        extensions.set("code", public.code);
        extensions.set("httpStatus", public.status);
        if rejected {
            extensions.set("outcome", "rejected");
        }
    })
}

pub(crate) fn port_to_graphql_error(error: rustok_api::PortError) -> GraphqlError {
    use rustok_api::PortErrorKind;

    let status = match error.kind {
        PortErrorKind::Validation => 400_u16,
        PortErrorKind::Forbidden => 403,
        PortErrorKind::NotFound => 404,
        PortErrorKind::Conflict => 409,
        PortErrorKind::InvariantViolation => 500,
        PortErrorKind::Unavailable => 503,
        PortErrorKind::Timeout => 504,
    };
    GraphqlError::new(error.message).extend_with(|_, extensions| {
        extensions.set("code", error.code);
        extensions.set("httpStatus", status);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn database_details_are_redacted() {
        let error = BlogError::Database(sea_orm::DbErr::Custom(
            "postgresql://secret-host/private".to_string(),
        ));

        let mapped = to_http_error(error);
        assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!mapped.message.contains("secret-host"));
        assert!(!mapped.message.contains("postgresql"));
    }

    #[test]
    fn not_found_and_conflict_keep_transport_semantics() {
        let missing = to_http_error(BlogError::PostNotFound(Uuid::new_v4()));
        assert_eq!(missing.status, StatusCode::NOT_FOUND);

        let conflict = to_http_error(BlogError::conflict("internal predecessor detail"));
        assert_eq!(conflict.status, StatusCode::CONFLICT);
        assert!(!conflict.message.contains("predecessor"));
    }

    #[test]
    fn rich_internal_details_and_codes_are_redacted() {
        let rich = RichError::new(ErrorKind::Internal, "internal secret")
            .with_user_message("secret user-facing detail")
            .with_error_code("DEPENDENCY_SECRET_CODE");
        let mapped = to_http_error(BlogError::Rich(Box::new(rich)));
        assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(mapped.code, ErrorKind::Internal.error_code());
        assert_eq!(mapped.message, "The Blog operation could not be completed");
        assert!(!mapped.message.contains("secret"));
        assert!(!mapped.code.contains("SECRET"));
    }

    #[test]
    fn invariant_and_native_internal_details_are_redacted() {
        let invariant = to_http_error(BlogError::invariant(
            "persisted-status=secret-corruption-marker",
        ));
        assert_eq!(invariant.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(!invariant.message.contains("secret-corruption-marker"));

        let native = BlogPublicError::internal();
        assert_eq!(native.status, StatusCode::INTERNAL_SERVER_ERROR.as_u16());
        assert!(!native.message.contains("runtime"));
        assert!(!native.message.contains("database"));
    }
}

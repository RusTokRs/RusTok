mod mutation;
mod query;
mod types;

pub use mutation::MediaMutation;
pub use query::MediaQuery;
pub use types::*;

pub(crate) const MODULE_SLUG: &str = "media";

use async_graphql::FieldError;
use rustok_api::{PortErrorKind, graphql::GraphQLError};

use crate::{MediaError, ports::media_error_to_port_error};

fn media_graphql_error(error: MediaError) -> FieldError {
    let error = media_error_to_port_error(error);
    match error.kind {
        PortErrorKind::Validation => <FieldError as GraphQLError>::bad_user_input(&error.message),
        PortErrorKind::NotFound => <FieldError as GraphQLError>::not_found(&error.message),
        PortErrorKind::Forbidden => <FieldError as GraphQLError>::permission_denied(&error.message),
        PortErrorKind::Conflict => <FieldError as GraphQLError>::conflict(&error.message),
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            <FieldError as GraphQLError>::internal_error("Media is temporarily unavailable")
        }
    }
}

#[cfg(test)]
mod error_tests {
    use super::*;
    use async_graphql::Value;
    use uuid::Uuid;

    #[test]
    fn graphql_media_errors_keep_domain_codes_and_hide_database_diagnostics() {
        for (error, expected_code) in [
            (MediaError::InvalidFilenameSearch, "BAD_USER_INPUT"),
            (MediaError::NotFound(Uuid::new_v4()), "NOT_FOUND"),
            (MediaError::AssetReferenced(Uuid::new_v4()), "CONFLICT"),
            (MediaError::Forbidden, "PERMISSION_DENIED"),
            (MediaError::ImageProcessing(crate::image::ImageProcessingError::Timeout), "INTERNAL_ERROR"),
            (MediaError::ImageProcessing(crate::image::ImageProcessingError::WorkerJoin("private diagnostic".into())), "INTERNAL_ERROR"),
            (
                MediaError::Db(sea_orm::DbErr::Custom("private diagnostic".to_string())),
                "INTERNAL_ERROR",
            ),
        ] {
            let error = media_graphql_error(error);
            assert_eq!(
                error.extensions.as_ref().and_then(|extensions| extensions.get("code")),
                Some(&Value::from(expected_code))
            );
            assert!(!error.message.contains("private diagnostic"));
        }
    }
}

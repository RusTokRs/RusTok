use rustok_graphql::{
    GraphqlHttpError, GraphqlOperationError, GraphqlRequest, execute_without_redirects_metadata,
};
use serde_json::json;

use super::{
    CURRENT_USER_QUERY, CurrentUserResponse, FORGOT_PASSWORD_MUTATION, ForgotPasswordResponse,
    get_graphql_url,
};
use crate::model::{AuthError, AuthUser};

fn map_graphql_auth_error(error: GraphqlOperationError) -> AuthError {
    match error.error {
        GraphqlHttpError::Unauthorized => AuthError::Unauthorized,
        GraphqlHttpError::Network => AuthError::Network,
        GraphqlHttpError::Http(status) => status
            .split_ascii_whitespace()
            .next()
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|status| (400..=599).contains(status))
            .map(|status| AuthError::from_status(status, false))
            .unwrap_or(AuthError::Http(502)),
        GraphqlHttpError::Graphql(_) => {
            // Only the owner's stable codes carry meaning. Messages may be
            // localized and must not classify an error or leak diagnostics.
            match error
                .extensions
                .as_ref()
                .and_then(|ext| ext.code.as_deref())
            {
                Some("UNAUTHENTICATED") => AuthError::Unauthorized,
                Some("BAD_USER_INPUT") => AuthError::Http(400),
                Some("PERMISSION_DENIED") => AuthError::Http(403),
                Some("NOT_FOUND") => AuthError::Http(404),
                Some("CONFLICT") => AuthError::Http(409),
                Some("AUTH_RATE_LIMITED") => AuthError::Http(429),
                Some("INTERNAL_ERROR" | "INTERNAL_SERVER_ERROR") => AuthError::Http(500),
                Some("AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE") => AuthError::Http(503),
                _ => AuthError::Http(502),
            }
        }
    }
}

pub(super) async fn forgot_password_graphql(
    email: String,
    tenant: String,
) -> Result<String, AuthError> {
    let variables = json!({
        "input": {
            "email": email,
        }
    });

    let response: ForgotPasswordResponse = execute_without_redirects_metadata(
        &get_graphql_url(),
        GraphqlRequest::new(FORGOT_PASSWORD_MUTATION, Some(variables)),
        None,
        Some(tenant),
        None,
    )
    .await
    .map_err(map_graphql_auth_error)?;

    if !response.forgot_password.success {
        return Err(AuthError::Network);
    }
    Ok(response.forgot_password.message)
}

pub(super) async fn fetch_current_user_graphql(
    token: String,
    tenant: String,
) -> Result<Option<AuthUser>, AuthError> {
    let response: CurrentUserResponse = execute_without_redirects_metadata(
        &get_graphql_url(),
        GraphqlRequest::new(CURRENT_USER_QUERY, None::<serde_json::Value>),
        Some(token),
        Some(tenant),
        None,
    )
    .await
    .map_err(map_graphql_auth_error)?;

    Ok(response.me.map(|user| AuthUser {
        id: user.id,
        email: user.email,
        name: user.name,
        role: user.role,
        email_verification_required: false,
        permissions: user.permissions,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_graphql::GraphqlErrorExtensions;

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn auth_graphql_refuses_redirects_before_fetching_the_destination() {
        use std::time::Duration;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let owner = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 512];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).await.unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
            }
            stream.write_all(
                b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /unexpected\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ).await.unwrap();
        });
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            execute_without_redirects_metadata::<(), serde_json::Value>(
                &format!("{origin}/graphql"),
                GraphqlRequest::new("query { __typename }", None),
                None,
                None,
                None,
            ),
        )
        .await
        .expect("redirect must not become a second request");
        assert!(matches!(
            result.unwrap_err().error,
            GraphqlHttpError::Http(status) if status.starts_with("307")
        ));
        owner.await.unwrap();
    }

    #[test]
    fn graphql_auth_preserves_numeric_http_statuses_with_reason_phrases() {
        for (status, expected) in [
            ("401 Unauthorized", AuthError::Unauthorized),
            ("409 Conflict", AuthError::Http(409)),
            ("429 Too Many Requests", AuthError::Http(429)),
            ("503", AuthError::Http(503)),
            ("200 OK", AuthError::Http(502)),
            ("invalid status", AuthError::Http(502)),
        ] {
            assert_eq!(
                map_graphql_auth_error(GraphqlHttpError::Http(status.to_owned()).into()),
                expected
            );
        }
    }

    #[test]
    fn graphql_auth_classifies_owner_codes_not_error_text() {
        for (code, expected) in [
            (Some("UNAUTHENTICATED"), AuthError::Unauthorized),
            (Some("BAD_USER_INPUT"), AuthError::Http(400)),
            (Some("PERMISSION_DENIED"), AuthError::Http(403)),
            (Some("NOT_FOUND"), AuthError::Http(404)),
            (Some("CONFLICT"), AuthError::Http(409)),
            (Some("AUTH_RATE_LIMITED"), AuthError::Http(429)),
            (Some("INTERNAL_ERROR"), AuthError::Http(500)),
            (Some("INTERNAL_SERVER_ERROR"), AuthError::Http(500)),
            (
                Some("AUTH_RATE_LIMIT_BACKEND_UNAVAILABLE"),
                AuthError::Http(503),
            ),
            (Some("UNRECOGNIZED"), AuthError::Http(502)),
            (None, AuthError::Http(502)),
        ] {
            let error = GraphqlOperationError {
                error: GraphqlHttpError::Graphql("unauthorized is only display text".into()),
                extensions: code.map(|code| GraphqlErrorExtensions {
                    code: Some(code.into()),
                    ..Default::default()
                }),
            };
            assert_eq!(map_graphql_auth_error(error), expected);
        }
        assert_eq!(
            map_graphql_auth_error(GraphqlHttpError::Unauthorized.into()),
            AuthError::Unauthorized
        );
        assert_eq!(
            map_graphql_auth_error(GraphqlHttpError::Network.into()),
            AuthError::Network
        );
    }
}

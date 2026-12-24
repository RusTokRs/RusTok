use futures_util::{Sink, Stream};
use leptos::server_fn::{
    Bytes,
    client::{Client, browser::BrowserClient},
    error::FromServerFnError,
    request::browser::BrowserRequest,
    response::browser::BrowserResponse,
};

#[cfg(target_arch = "wasm32")]
use leptos::server_fn::error::ServerFnErrorErr;

/// Leptos browser client for authenticated first-party server functions.
///
/// Authentication remains transport metadata: the bearer token and tenant are
/// read from the canonical browser auth storage and are never serialized into
/// a server-function input or exposed in rendered HTML.
#[derive(Debug, thiserror::Error)]
#[cfg(target_arch = "wasm32")]
pub enum AuthorizedBrowserClientError {
    #[error("Authentication metadata could not be applied")]
    AuthMetadataFailed,
    #[error("A verified browser session is required")]
    SessionUnavailable,
    #[error("Tenant metadata could not be applied")]
    TenantMetadataFailed,
}

pub struct BrowserAuthClient<const REQUIRE_SESSION: bool>;

/// Use for server functions that require an authenticated browser session.
pub type AuthorizedBrowserClient = BrowserAuthClient<true>;

/// Use only for public reads whose server contract explicitly admits guests.
/// Verified buyers still send the same auth and tenant metadata.
pub type OptionalAuthorizedBrowserClient = BrowserAuthClient<false>;

impl<Error, InputStreamError, OutputStreamError, const REQUIRE_SESSION: bool>
    Client<Error, InputStreamError, OutputStreamError> for BrowserAuthClient<REQUIRE_SESSION>
where
    Error: FromServerFnError,
    InputStreamError: FromServerFnError,
    OutputStreamError: FromServerFnError,
{
    type Request = BrowserRequest;
    type Response = BrowserResponse;

    // Browser admission must capture the credential and epoch when the
    // request is created, not when its returned future is first polled.
    #[cfg(target_arch = "wasm32")]
    fn send(request: Self::Request) -> impl Future<Output = Result<Self::Response, Error>> + Send {
        let expected_epoch = crate::transport::browser_epoch::read();
        let prepared =
            (|| -> Result<Option<crate::model::AuthSession>, AuthorizedBrowserClientError> {
                let epoch = expected_epoch
                    .as_ref()
                    .map_err(|_| AuthorizedBrowserClientError::SessionUnavailable)?;
                if !crate::transport::browser_epoch::matches(epoch) {
                    return Err(AuthorizedBrowserClientError::SessionUnavailable);
                }
                // gloo's convenience setter throws and returns (). The underlying
                // web-sys API preserves the error so malformed auth metadata fails
                // before BrowserClient sends the request.
                let headers = request.headers().into_raw();
                // Never fall back to an ambient SSR cookie if the verified
                // memory projection was invalidated by another tab or transition.
                let Some(session) = super::storage::request_session() else {
                    if REQUIRE_SESSION || super::storage::load_identity().0.is_some() {
                        return Err(AuthorizedBrowserClientError::SessionUnavailable);
                    }
                    // A public read can be anonymous. Do not copy tenant or
                    // authentication metadata from an unverified session.
                    return Ok(None);
                };
                headers
                    .set(
                        "Authorization",
                        format!("Bearer {}", session.token).as_str(),
                    )
                    .map_err(|_| AuthorizedBrowserClientError::AuthMetadataFailed)?;
                headers
                    .set("X-Tenant-ID", session.tenant.as_str())
                    .map_err(|_| AuthorizedBrowserClientError::TenantMetadataFailed)?;
                headers
                    .set("X-Tenant-Slug", session.tenant.as_str())
                    .map_err(|_| AuthorizedBrowserClientError::TenantMetadataFailed)?;
                if !crate::transport::browser_epoch::matches(epoch) {
                    return Err(AuthorizedBrowserClientError::SessionUnavailable);
                }
                Ok(Some(session))
            })();
        async move {
            let session = prepared.map_err(|error| {
                Error::from_server_fn_error(ServerFnErrorErr::Request(error.to_string()))
            })?;
            // The returned future may be polled after the access deadline
            // or after the verified projection has been replaced.
            if !expected_epoch
                .as_ref()
                .is_ok_and(crate::transport::browser_epoch::matches)
                || super::storage::request_session() != session
            {
                return Err(Error::from_server_fn_error(ServerFnErrorErr::Request(
                    AuthorizedBrowserClientError::SessionUnavailable.to_string(),
                )));
            }
            <BrowserClient as Client<Error, InputStreamError, OutputStreamError>>::send(request)
                .await
        }
    }

    // Native builds have no browser metadata to capture synchronously.
    // Keep the same BrowserClient delegation without a redundant future wrapper.
    #[cfg(not(target_arch = "wasm32"))]
    async fn send(request: Self::Request) -> Result<Self::Response, Error> {
        <BrowserClient as Client<Error, InputStreamError, OutputStreamError>>::send(request).await
    }

    fn open_websocket(
        path: &str,
    ) -> impl Future<
        Output = Result<
            (
                impl Stream<Item = Result<Bytes, Bytes>> + Send + 'static,
                impl Sink<Bytes> + Send + 'static,
            ),
            Error,
        >,
    > + Send {
        <BrowserClient as Client<Error, InputStreamError, OutputStreamError>>::open_websocket(path)
    }

    fn spawn(future: impl Future<Output = ()> + Send + 'static) {
        <BrowserClient as Client<Error, InputStreamError, OutputStreamError>>::spawn(future);
    }
}

#[cfg(test)]
mod tests {
    use super::{AuthorizedBrowserClient, OptionalAuthorizedBrowserClient};
    use leptos::server_fn::{
        client::Client, error::ServerFnError, request::browser::BrowserRequest,
        response::browser::BrowserResponse,
    };

    #[test]
    fn authenticated_client_preserves_the_standard_leptos_wire_types() {
        fn assert_client<C>()
        where
            C: Client<ServerFnError>,
            C::Request: Into<BrowserRequest>,
            C::Response: Into<BrowserResponse>,
        {
        }

        assert_client::<AuthorizedBrowserClient>();
        assert_client::<OptionalAuthorizedBrowserClient>();
    }
}

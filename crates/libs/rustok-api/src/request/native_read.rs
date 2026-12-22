use std::{future::Future, pin::Pin, sync::Arc};

use axum::{
    extract::FromRequestParts,
    http::{Method, StatusCode, request::Parts},
};

/// A read may no longer be released under the original request authority.
/// Do not retry under a newly resolved identity or through another transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("Native read authority is unavailable")]
pub struct NativeReadError;

pub type NativeReadFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Host-owned continuation of an already admitted document request. The
/// provider must restore the exact original scope while polling the read,
/// revalidate the supplied request before and after the operation, and
/// refuse if the original lifetime has ended. The operation must be
/// read-only; this is not owner permission or mutation admission.
pub trait NativeDocumentReadAuthority: Send + Sync {
    fn run<'a>(
        &'a self,
        parts: Parts,
        read: NativeReadFuture<'a, ()>,
    ) -> NativeReadFuture<'a, Result<(), NativeReadError>>;
}

#[derive(Clone)]
enum Admission {
    Http,
    Document(Arc<dyn NativeDocumentReadAuthority>),
}

/// Published by the trusted host only after its canonical native admission.
/// This extension is intentionally not serializable. An HTTP admission
/// describes the normal server-function transport, not a grant.
#[derive(Clone)]
pub struct NativeReadAuthority(Admission);

impl NativeReadAuthority {
    pub fn http() -> Self {
        Self(Admission::Http)
    }

    pub fn document(authority: Arc<dyn NativeDocumentReadAuthority>) -> Self {
        Self(Admission::Document(authority))
    }
}

/// A native read's transport boundary. Extract from the actual request parts
/// (including in async SSR resources), then run the existing owner read
/// through this scope. Missing or inconsistent host admission is an error.
pub struct NativeReadScope {
    admission: Admission,
    parts: Parts,
}

impl<S: Send + Sync> FromRequestParts<S> for NativeReadScope {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let unavailable = (
            StatusCode::SERVICE_UNAVAILABLE,
            "Native read authority is unavailable",
        );
        let authority = parts
            .extensions
            .get::<NativeReadAuthority>()
            .ok_or(unavailable)?;
        match (&authority.0, &parts.method) {
            (Admission::Http, &Method::POST) | (Admission::Document(_), &Method::GET) => {}
            _ => return Err(unavailable),
        }
        Ok(Self {
            admission: authority.0.clone(),
            parts: parts.clone(),
        })
    }
}

impl NativeReadScope {
    /// The HTTP path is already running under the host middleware. The
    /// document path may be polled in a separate executor task. Do not
    /// expose the result until the original document scope is revalidated.
    pub async fn read<T: Send>(
        self,
        read: impl Future<Output = T> + Send,
    ) -> Result<T, NativeReadError> {
        match self.admission {
            Admission::Http => Ok(read.await),
            Admission::Document(authority) => {
                let mut result = None;
                authority
                    .run(self.parts, Box::pin(async { result = Some(read.await) }))
                    .await?;
                result.ok_or(NativeReadError)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use std::sync::atomic::{AtomicBool, Ordering};

    tokio::task_local! { static EXACT_SCOPE: u64; }

    struct FixtureAuthority(Arc<AtomicBool>);

    impl NativeDocumentReadAuthority for FixtureAuthority {
        fn run<'a>(
            &'a self,
            parts: Parts,
            read: NativeReadFuture<'a, ()>,
        ) -> NativeReadFuture<'a, Result<(), NativeReadError>> {
            Box::pin(async move {
                if parts
                    .headers
                    .get("x-fixture-scope")
                    .and_then(|v| v.to_str().ok())
                    != Some("42")
                    || !self.0.load(Ordering::Acquire)
                {
                    return Err(NativeReadError);
                }
                EXACT_SCOPE.scope(42, read).await;
                self.0
                    .load(Ordering::Acquire)
                    .then_some(())
                    .ok_or(NativeReadError)
            })
        }
    }

    fn parts(method: Method) -> Parts {
        Request::builder()
            .method(method)
            .header("x-fixture-scope", "42")
            .body(())
            .unwrap()
            .into_parts()
            .0
    }

    #[tokio::test]
    async fn missing_or_crossed_transport_admission_is_refused() {
        let mut document = parts(Method::GET);
        assert!(
            NativeReadScope::from_request_parts(&mut document, &())
                .await
                .is_err()
        );
        document.extensions.insert(NativeReadAuthority::http());
        assert!(
            NativeReadScope::from_request_parts(&mut document, &())
                .await
                .is_err()
        );
        let mut http = parts(Method::POST);
        http.extensions
            .insert(NativeReadAuthority::document(Arc::new(FixtureAuthority(
                Arc::new(AtomicBool::new(true)),
            ))));
        assert!(
            NativeReadScope::from_request_parts(&mut http, &())
                .await
                .is_err()
        );
        http.extensions.insert(NativeReadAuthority::http());
        let scope = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(scope.read(async { 7 }).await, Ok(7));
    }

    #[tokio::test]
    async fn spawned_reads_restore_only_the_original_scope_and_discard_revoked_results() {
        let valid = Arc::new(AtomicBool::new(true));
        let mut document = parts(Method::GET);
        document
            .extensions
            .insert(NativeReadAuthority::document(Arc::new(FixtureAuthority(
                valid.clone(),
            ))));
        let scope = NativeReadScope::from_request_parts(&mut document, &())
            .await
            .unwrap();
        let value = tokio::spawn(async move {
            assert!(EXACT_SCOPE.try_with(|_| ()).is_err());
            let result = scope
                .read(async {
                    tokio::task::yield_now().await;
                    EXACT_SCOPE.with(|id| *id)
                })
                .await;
            assert!(EXACT_SCOPE.try_with(|_| ()).is_err());
            result
        })
        .await
        .unwrap();
        assert_eq!(value, Ok(42));

        let scope = NativeReadScope::from_request_parts(&mut document, &())
            .await
            .unwrap();
        let revoked = valid.clone();
        assert_eq!(
            scope
                .read(async move {
                    revoked.store(false, Ordering::Release);
                    42
                })
                .await,
            Err(NativeReadError)
        );

        let scope = NativeReadScope::from_request_parts(&mut document, &())
            .await
            .unwrap();
        assert_eq!(
            scope
                .read(async {
                    panic!("expired read must not be polled");
                })
                .await,
            Err(NativeReadError)
        );

        valid.store(true, Ordering::Release);
        document.headers.remove("x-fixture-scope");
        let scope = NativeReadScope::from_request_parts(&mut document, &())
            .await
            .unwrap();
        assert_eq!(
            scope
                .read(async {
                    panic!("changed request must not be polled");
                })
                .await,
            Err(NativeReadError)
        );
    }
}

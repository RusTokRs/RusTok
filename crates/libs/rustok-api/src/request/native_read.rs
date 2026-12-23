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

/// Host-owned continuation of an already admitted authenticated read. The
/// provider must retain (HTTP) or restore (document) the exact original scope,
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
    AuthenticatedHttp(Arc<dyn NativeDocumentReadAuthority>),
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

    /// A protected server-function read must revalidate the original HTTP
    /// admission before and after polling the operation.
    pub fn authenticated_http(authority: Arc<dyn NativeDocumentReadAuthority>) -> Self {
        Self(Admission::AuthenticatedHttp(authority))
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
            (Admission::Http | Admission::AuthenticatedHttp(_), &Method::POST)
            | (Admission::Document(_), &Method::GET) => {}
            _ => return Err(unavailable),
        }
        Ok(Self {
            admission: authority.0.clone(),
            parts: parts.clone(),
        })
    }
}

impl NativeReadScope {
    /// Compare a typed owner read under the original admitted native scope.
    /// The callback receives the exact normalized transport locale that is
    /// bound into the projection; the owner still validates it and enforces
    /// module admission and operation authorization. No additional read,
    /// transport fallback, credential renewal, or access grant is created.
    pub async fn observe_document_read<I, T, E, F, Fut>(
        mut self,
        module_slug: &'static str,
        operation: &'static str,
        nonce: String,
        input: I,
        locale: Option<String>,
        read: F,
    ) -> Result<
        Result<crate::document_read::DocumentReadProjection<T>, E>,
        crate::document_read::DocumentReadError,
    >
    where
        I: Clone + serde::Serialize + Send,
        T: serde::Serialize + Send,
        E: Send,
        F: FnOnce(I, String) -> Fut + Send,
        Fut: Future<Output = Result<T, E>> + Send,
    {
        use crate::document_read::{DocumentReadContext, DocumentReadError};
        use crate::{AuthContext, AuthPrincipalContext, RequestContext, TenantContext};

        let auth = AuthContext::from_request_parts(&mut self.parts, &())
            .await
            .map_err(|_| DocumentReadError::Unauthenticated)?;
        let principal = AuthPrincipalContext::from_request_parts(&mut self.parts, &())
            .await
            .map_err(|_| DocumentReadError::Unauthenticated)?;
        let tenant = TenantContext::from_request_parts(&mut self.parts, &())
            .await
            .map_err(|_| DocumentReadError::PermissionDenied)?;
        if !principal.kind.is_direct_user() || !tenant.is_active || tenant.id != auth.tenant_id {
            return Err(DocumentReadError::PermissionDenied);
        }
        let request = RequestContext::from_request_parts(&mut self.parts, &())
            .await
            .map_err(|_| DocumentReadError::Unavailable)?;
        if request.tenant_id != tenant.id || request.user_id != Some(auth.user_id) {
            return Err(DocumentReadError::PermissionDenied);
        }
        let locale = locale
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or(&request.locale);
        let context = DocumentReadContext {
            tenant_id: tenant.id,
            actor_id: auth.user_id,
            session_id: auth.session_id,
            module_slug,
            operation,
            nonce: &nonce,
            locale,
            fallback_locale: &tenant.default_locale,
        };
        context.validate()?;

        self.read(async move {
            match read(input.clone(), context.locale.to_owned()).await {
                Ok(value) => context.project(&input, value).map(Ok),
                Err(error) => Ok(Err(error)),
            }
        })
        .await
        .map_err(|_| DocumentReadError::Unavailable)?
    }

    /// Protected reads must not accept a bare anonymous HTTP marker.
    pub async fn read_authenticated<T: Send>(
        self,
        read: impl Future<Output = T> + Send,
    ) -> Result<T, NativeReadError> {
        if matches!(&self.admission, Admission::Http) {
            return Err(NativeReadError);
        }
        self.read(read).await
    }

    /// The authenticated HTTP path retains its already admitted scope. The
    /// document path may be polled in a separate executor task. Do not
    /// expose the result until the original document scope is revalidated.
    pub async fn read<T: Send>(
        self,
        read: impl Future<Output = T> + Send,
    ) -> Result<T, NativeReadError> {
        match self.admission {
            Admission::Http => Ok(read.await),
            Admission::AuthenticatedHttp(authority) | Admission::Document(authority) => {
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
    async fn protected_http_read_requires_live_admission_and_discards_revoked_output() {
        let mut http = parts(Method::POST);
        http.extensions.insert(NativeReadAuthority::http());
        let read = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(
            read.read_authenticated(async { panic!("bare admission must not run") })
                .await,
            Err::<(), _>(NativeReadError)
        );

        let live = Arc::new(AtomicBool::new(true));
        http.extensions
            .insert(NativeReadAuthority::authenticated_http(Arc::new(
                FixtureAuthority(live.clone()),
            )));
        let read = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(
            read.read_authenticated(async { EXACT_SCOPE.with(|value| *value) })
                .await,
            Ok(42)
        );
        let read = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(
            read.read_authenticated(async {
                live.store(false, Ordering::Release);
                7
            })
            .await,
            Err(NativeReadError)
        );
        let read = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(
            read.read_authenticated(async { panic!("revoked admission must not run") })
                .await,
            Err::<(), _>(NativeReadError)
        );
    }

    #[tokio::test]
    async fn document_observation_binds_the_actual_scope_and_refuses_after_the_owner_read() {
        use crate::document_read::DocumentReadError;
        use crate::{
            AuthContext, AuthContextExtension, AuthPrincipalContext, AuthPrincipalContextExtension,
            AuthPrincipalKind, ResolvedRequestLocale, TenantContext, TenantContextExtension,
        };
        use serde_json::json;
        use uuid::Uuid;
        let tenant_id = Uuid::new_v4();
        let auth = AuthContext {
            tenant_id,
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            permissions: vec![],
            client_id: None,
            scopes: vec![],
            grant_type: "direct".into(),
        };
        let tenant = TenantContext {
            id: tenant_id,
            name: "Fixture".into(),
            slug: "fixture".into(),
            domain: None,
            settings: json!({}),
            default_locale: "en".into(),
            is_active: true,
        };
        let trusted = |method| {
            let mut parts = parts(method);
            parts.extensions.insert(AuthContextExtension(auth.clone()));
            parts
                .extensions
                .insert(AuthPrincipalContextExtension(AuthPrincipalContext::new(
                    AuthPrincipalKind::DirectUser,
                )));
            parts
                .extensions
                .insert(TenantContextExtension(tenant.clone()));
            parts.extensions.insert(ResolvedRequestLocale {
                requested_locale: Some("fr".into()),
                effective_locale: "fr".into(),
            });
            parts
        };
        let mut http = trusted(Method::POST);
        http.extensions.insert(NativeReadAuthority::http());
        let mut document = trusted(Method::GET);
        let valid = Arc::new(AtomicBool::new(true));
        document
            .extensions
            .insert(NativeReadAuthority::document(Arc::new(FixtureAuthority(
                valid.clone(),
            ))));
        let input = json!({"page": 1});
        let read = |input, locale: String| async move {
            assert_eq!(locale, "fr");
            Ok::<_, ()>(json!({"input": input, "title": "actual owner view", "locale": locale}))
        };
        let scope = NativeReadScope::from_request_parts(&mut document, &())
            .await
            .unwrap();
        let first = tokio::spawn(scope.observe_document_read(
            "fixture",
            "admin/records",
            "nonce".into(),
            input.clone(),
            None,
            read,
        ))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
        let scope = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        let fresh = scope
            .observe_document_read(
                "fixture",
                "admin/records",
                "nonce".into(),
                input.clone(),
                Some(" fr ".into()),
                read,
            )
            .await
            .unwrap()
            .unwrap();
        assert!(fresh.matches_initial(first.binding(), first.value()));

        let scope = NativeReadScope::from_request_parts(&mut document, &())
            .await
            .unwrap();
        let revoked = valid.clone();
        let refused = scope
            .observe_document_read(
                "fixture",
                "admin/records",
                "nonce".into(),
                input.clone(),
                None,
                move |_, _| async move {
                    revoked.store(false, Ordering::Release);
                    Ok::<_, ()>(json!({"protected": "discard me"}))
                },
            )
            .await;
        assert_eq!(refused, Err(DocumentReadError::Unavailable));

        let never = |_: serde_json::Value,
                     _: String|
         -> std::future::Ready<Result<serde_json::Value, ()>> {
            panic!("invalid observation constructed the owner read");
        };
        let scope = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(
            scope
                .observe_document_read(
                    "fixture",
                    "admin/records",
                    "x".repeat(257),
                    input.clone(),
                    None,
                    never
                )
                .await,
            Err(DocumentReadError::InvalidRequest)
        );
        http.extensions
            .insert(AuthPrincipalContextExtension(AuthPrincipalContext::new(
                AuthPrincipalKind::DelegatedUser,
            )));
        let scope = NativeReadScope::from_request_parts(&mut http, &())
            .await
            .unwrap();
        assert_eq!(
            scope
                .observe_document_read(
                    "fixture",
                    "admin/records",
                    "nonce".into(),
                    input,
                    None,
                    never
                )
                .await,
            Err(DocumentReadError::PermissionDenied)
        );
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

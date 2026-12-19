use crate::{PLATFORM_FALLBACK_LOCALE, RuntimeLocale, locale::RuntimeLocalePreferences};
use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, StatusCode, header, request::Parts},
};
use url::form_urlencoded;
use uuid::Uuid;

use crate::context::{
    AuthContextExtension, ChannelContextExtension, ChannelResolutionSource, TenantContextExtension,
};

const ADMIN_LOCALE_COOKIE: &str = "rustok-admin-locale";
const MEDUSA_LOCALE_HEADER: &str = "x-medusa-locale";

/// Read the URL presentation flag from a trusted Channel module settings snapshot.
pub fn hide_storefront_locale_prefix(channel_settings: &serde_json::Value) -> bool {
    channel_settings
        .get("hide_storefront_locale_prefix")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

#[derive(Debug, Clone)]
pub struct RequestContext {
    pub tenant_id: Uuid,
    pub user_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub channel_slug: Option<String>,
    pub channel_resolution_source: Option<ChannelResolutionSource>,
    pub locale: String,
    pub correlation_id: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedRequestLocale {
    pub requested_locale: Option<String>,
    pub effective_locale: String,
}

/// The enabled site locales captured by the host for public locale selection.
/// The policy carries no writer and does not trigger a new owner lookup.
#[derive(Clone, Debug)]
pub struct SiteLocaleAdmission {
    enabled: std::sync::Arc<[String]>,
    default_locale: String,
}

impl SiteLocaleAdmission {
    pub fn new<'a>(enabled: impl IntoIterator<Item = &'a str>, default_locale: String) -> Self {
        Self {
            enabled: enabled.into_iter().map(str::to_owned).collect(),
            default_locale,
        }
    }

    pub fn enabled_locales(&self) -> impl Iterator<Item = &str> {
        self.enabled.iter().map(String::as_str)
    }

    /// The site's content default captured alongside the negotiated locale.
    pub fn default_locale(&self) -> &str {
        &self.default_locale
    }

    /// Validated default for owners without a dependency on server request types.
    pub fn default_tenant_locale(&self) -> Option<crate::TenantLocale> {
        crate::TenantLocale::new(&self.default_locale).ok()
    }

    /// Transport payload preferences cannot override a disabled site locale.
    /// Without admission data, use the already-negotiated locale, not raw input.
    pub fn resolve(
        policy: Option<&Self>,
        preference: Option<&str>,
        negotiated: Option<&str>,
        site_default: &str,
    ) -> String {
        if let Some(policy) = policy {
            let enabled = |raw: &str| {
                crate::RuntimeLocale::new(raw)
                    .ok()
                    .filter(|locale| policy.enabled.iter().any(|entry| entry == locale.as_str()))
                    .map(crate::RuntimeLocale::into_inner)
            };
            return preference
                .and_then(enabled)
                .or_else(|| negotiated.and_then(enabled))
                .unwrap_or_else(|| policy.default_locale.clone());
        }
        negotiated
            .and_then(|locale| crate::RuntimeLocale::new(locale).ok())
            .or_else(|| crate::RuntimeLocale::new(site_default).ok())
            .map(crate::RuntimeLocale::into_inner)
            .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for SiteLocaleAdmission {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

#[cfg(test)]
mod site_locale_admission_tests {
    use super::SiteLocaleAdmission;

    #[test]
    fn public_locale_preferences_cannot_activate_a_disabled_language() {
        let policy = SiteLocaleAdmission::new(["en", "ru"], "en".into());
        assert_eq!(
            SiteLocaleAdmission::resolve(Some(&policy), Some("fr"), Some("ru"), "en"),
            "ru"
        );
        assert_eq!(
            SiteLocaleAdmission::resolve(Some(&policy), Some("FR"), Some("fr"), "en"),
            "en"
        );
        assert_eq!(
            SiteLocaleAdmission::resolve(Some(&policy), Some("RU"), Some("en"), "en"),
            "ru"
        );
        assert_eq!(
            SiteLocaleAdmission::resolve(None, Some("fr"), Some("ru"), "en"),
            "ru"
        );
    }
}

impl RequestContext {
    pub fn require_user(&self) -> Result<Uuid, (StatusCode, &'static str)> {
        self.user_id
            .ok_or((StatusCode::UNAUTHORIZED, "Authentication required"))
    }
}

impl<S> FromRequestParts<S> for RequestContext
where
    S: Send + Sync,
{
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let tenant_context = parts
            .extensions
            .get::<TenantContextExtension>()
            .map(|ext| &ext.0);

        let tenant_id = tenant_context.map(|tenant| tenant.id).ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Trusted tenant context required",
        ))?;

        // Never trust a caller-supplied X-User-ID header. The authenticated
        // middleware owns identity resolution and inserts AuthContextExtension
        // only after validating the token, tenant, session/app and user state.
        let user_id = parts
            .extensions
            .get::<AuthContextExtension>()
            .map(|extension| extension.0.user_id);

        let resolved_locale = parts.extensions.get::<ResolvedRequestLocale>().ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Trusted resolved locale context required",
        ))?;
        let locale = resolved_locale.effective_locale.clone();

        let auth_context = parts
            .extensions
            .get::<AuthContextExtension>()
            .map(|extension| &extension.0);
        if let Some(auth) = auth_context
            && auth.tenant_id != tenant_id
        {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Trusted auth context tenant mismatch",
            ));
        }

        let channel_context = parts
            .extensions
            .get::<ChannelContextExtension>()
            .map(|ext| &ext.0);
        if let Some(channel) = channel_context
            && channel.tenant_id != tenant_id
        {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "Trusted channel context tenant mismatch",
            ));
        }

        let correlation_id = extract_correlation_id(&parts.headers);

        Ok(RequestContext {
            tenant_id,
            user_id,
            channel_id: channel_context.map(|channel| channel.id),
            channel_slug: channel_context.map(|channel| channel.slug.clone()),
            channel_resolution_source: channel_context
                .map(|channel| channel.resolution_source.clone()),
            locale,
            correlation_id,
        })
    }
}

/// Extract a single bounded W3C version-00 traceparent for transport propagation.
pub fn extract_traceparent(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all("traceparent").iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }

    let bytes = value.as_bytes();
    let lower_hex = |byte: &u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte);
    if bytes.len() != 55
        || &bytes[..3] != b"00-"
        || bytes[35] != b'-'
        || bytes[52] != b'-'
        || !bytes[3..35].iter().all(lower_hex)
        || !bytes[36..52].iter().all(lower_hex)
        || !bytes[53..55].iter().all(lower_hex)
        || bytes[3..35].iter().all(|byte| *byte == b'0')
        || bytes[36..52].iter().all(|byte| *byte == b'0')
    {
        return None;
    }
    value.to_str().ok()
}

/// Axum extractor for the optional, validated transport trace parent (not authority).
pub struct RequestTraceParent(Option<String>);

impl RequestTraceParent {
    pub fn into_inner(self) -> Option<String> {
        self.0
    }
}

impl<S: Send + Sync> FromRequestParts<S> for RequestTraceParent {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(extract_traceparent(&parts.headers).map(str::to_owned)))
    }
}

/// Validate incoming correlation identifiers.
/// Must be non-empty, bounded to 128 ASCII bytes, and contain only safe,
/// visible header characters (alphanumeric, -, _, ., :, +).
pub fn is_valid_correlation_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':' | '+'))
}

/// Extract and sanitize correlation/request identifier from headers.
/// Falls back to a fresh UUID if header is absent, malformed, or exceeds bounds.
pub fn extract_correlation_id(headers: &HeaderMap) -> String {
    headers
        .get("x-correlation-id")
        .or_else(|| headers.get("x-request-id"))
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| is_valid_correlation_id(value))
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

pub fn resolve_request_locale(
    parts: &Parts,
    tenant_default_locale: Option<&str>,
) -> ResolvedRequestLocale {
    resolve_request_locale_with_preferences(parts, tenant_default_locale).0
}

/// Preserve ranked browser preferences until the host can apply tenant policy.
/// Explicit query/header/cookie choices retain their precedence and supply
/// a single preference; browser ranges are considered only otherwise.
pub fn resolve_request_locale_with_preferences(
    parts: &Parts,
    tenant_default_locale: Option<&str>,
) -> (ResolvedRequestLocale, RuntimeLocalePreferences) {
    let preferences = extract_requested_locales(parts);
    let requested_locale = preferences.preferred_locale().map(str::to_owned);
    let effective_locale = requested_locale
        .clone()
        .or_else(|| tenant_default_locale.and_then(normalize_runtime_locale))
        .unwrap_or_else(|| PLATFORM_FALLBACK_LOCALE.to_string());

    (
        ResolvedRequestLocale {
            requested_locale,
            effective_locale,
        },
        preferences,
    )
}

pub fn extract_requested_locale(parts: &Parts) -> Option<String> {
    extract_requested_locales(parts)
        .preferred_locale()
        .map(str::to_owned)
}

fn extract_requested_locales(parts: &Parts) -> RuntimeLocalePreferences {
    if let Some(explicit) = extract_locale_from_query(parts)
        .or_else(|| extract_locale_from_medusa_header(&parts.headers))
        .or_else(|| extract_locale_from_cookie(&parts.headers))
    {
        return RuntimeLocalePreferences::explicit(Some(&explicit));
    }

    extract_locales_from_accept_language(&parts.headers)
}

fn normalize_runtime_locale(raw: &str) -> Option<String> {
    RuntimeLocale::new(raw).ok().map(RuntimeLocale::into_inner)
}

fn extract_locale_from_query(parts: &Parts) -> Option<String> {
    parts.uri.query().and_then(|query| {
        form_urlencoded::parse(query.as_bytes()).find_map(|(key, value)| {
            if key != "locale" {
                return None;
            }

            normalize_runtime_locale(value.as_ref())
        })
    })
}

fn extract_locale_from_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|raw| {
            raw.split(';').find_map(|entry| {
                let (name, value) = entry.trim().split_once('=')?;
                if name != ADMIN_LOCALE_COOKIE {
                    return None;
                }

                normalize_runtime_locale(value)
            })
        })
}

fn extract_locale_from_medusa_header(headers: &HeaderMap) -> Option<String> {
    headers
        .get(MEDUSA_LOCALE_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(normalize_runtime_locale)
}

fn extract_locales_from_accept_language(headers: &HeaderMap) -> RuntimeLocalePreferences {
    // Repeated HTTP list fields share one aggregate parser budget.
    let mut combined = String::new();
    for (index, value) in headers.get_all(header::ACCEPT_LANGUAGE).iter().enumerate() {
        let Ok(value) = value.to_str() else {
            return RuntimeLocalePreferences::default();
        };
        let separator = usize::from(index != 0);
        if combined
            .len()
            .saturating_add(separator)
            .saturating_add(value.len())
            > rustok_ui_i18n::MAX_ACCEPT_LANGUAGE_LEN
        {
            return RuntimeLocalePreferences::default();
        }
        if index != 0 {
            combined.push(',');
        }
        combined.push_str(value);
    }
    RuntimeLocalePreferences::from_accept_language(&combined)
}

#[cfg(test)]
mod tests {
    use axum::http::{Request, request::Parts};
    use tokio::runtime::Runtime;
    use uuid::Uuid;

    use crate::context::{
        AuthContext, AuthContextExtension, ChannelContext, ChannelContextExtension,
        ChannelResolutionSource, TenantContext, TenantContextExtension,
    };

    use super::*;

    fn insert_test_tenant(parts: &mut Parts, tenant_id: Uuid, default_locale: &str) {
        parts
            .extensions
            .insert(TenantContextExtension(TenantContext {
                id: tenant_id,
                name: "Test".to_string(),
                slug: "test".to_string(),
                domain: None,
                settings: serde_json::json!({}),
                default_locale: default_locale.to_string(),
                is_active: true,
            }));
    }

    fn insert_resolved_locale(parts: &mut Parts, locale: &str) {
        parts.extensions.insert(ResolvedRequestLocale {
            requested_locale: None,
            effective_locale: locale.to_string(),
        });
    }

    #[test]
    fn normalizes_accept_language_header() {
        let request = Request::builder()
            .header("Accept-Language", "ru-ru,ru;q=0.9,en;q=0.8")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();

        assert_eq!(extract_requested_locale(&parts).as_deref(), Some("ru-RU"));
    }

    #[test]
    fn caller_supplied_user_header_cannot_impersonate_identity() {
        let spoofed_user_id = Uuid::new_v4();
        let request = Request::builder()
            .header("X-Tenant-ID", Uuid::nil().to_string())
            .header("X-User-ID", spoofed_user_id.to_string())
            .body(())
            .expect("request");
        let (mut parts, _) = request.into_parts();

        insert_test_tenant(&mut parts, Uuid::nil(), "en");
        insert_resolved_locale(&mut parts, "en");

        let runtime = Runtime::new().expect("tokio runtime");
        let context = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect("request context");

        assert_eq!(context.user_id, None);
        assert!(context.require_user().is_err());
    }

    #[test]
    fn authenticated_extension_is_the_only_user_identity_source() {
        let user_id = Uuid::new_v4();
        let tenant_id = Uuid::new_v4();
        let request = Request::builder()
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(())
            .expect("request");
        let (mut parts, _) = request.into_parts();
        insert_test_tenant(&mut parts, tenant_id, "en");
        insert_resolved_locale(&mut parts, "en");
        parts.extensions.insert(AuthContextExtension(AuthContext {
            user_id,
            session_id: Uuid::new_v4(),
            tenant_id,
            permissions: Vec::new(),
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }));

        let runtime = Runtime::new().expect("tokio runtime");
        let context = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect("request context");

        assert_eq!(context.user_id, Some(user_id));
        assert_eq!(context.require_user(), Ok(user_id));
    }

    #[test]
    fn raw_tenant_header_cannot_create_trusted_request_context() {
        let tenant_id = Uuid::new_v4();
        let request = Request::builder()
            .header("X-Tenant-ID", tenant_id.to_string())
            .body(())
            .expect("request");
        let (mut parts, _) = request.into_parts();

        let runtime = Runtime::new().expect("tokio runtime");
        let rejection = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect_err("raw tenant header must not establish trusted tenant context");

        assert_eq!(
            rejection,
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Trusted tenant context required",
            )
        );
    }

    #[test]
    fn request_context_requires_canonical_resolved_locale() {
        let request = Request::builder().body(()).expect("request");
        let (mut parts, _) = request.into_parts();
        insert_test_tenant(&mut parts, Uuid::nil(), "ru");

        let runtime = Runtime::new().expect("tokio runtime");
        let rejection = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect_err("missing locale middleware must fail closed");

        assert_eq!(
            rejection,
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Trusted resolved locale context required",
            )
        );
    }

    #[test]
    fn request_locale_resolver_falls_back_to_tenant_default() {
        let request = Request::builder().body(()).expect("request");
        let (parts, _) = request.into_parts();
        let resolved = resolve_request_locale(&parts, Some("ru"));
        assert_eq!(resolved.requested_locale, None);
        assert_eq!(resolved.effective_locale, "ru");
    }

    #[test]
    fn includes_channel_context_when_middleware_resolves_channel() {
        let request = Request::builder().body(()).expect("request");
        let (mut parts, _) = request.into_parts();
        insert_test_tenant(&mut parts, Uuid::nil(), "en");
        insert_resolved_locale(&mut parts, "en");
        let channel_id = Uuid::new_v4();
        parts
            .extensions
            .insert(ChannelContextExtension(ChannelContext {
                id: channel_id,
                tenant_id: Uuid::nil(),
                slug: "web".to_string(),
                name: "Web".to_string(),
                is_active: true,
                status: "active".to_string(),
                target_type: Some("web_domain".to_string()),
                target_value: Some("example.test".to_string()),
                settings: serde_json::json!({}),
                resolution_source: ChannelResolutionSource::Host,
                resolution_trace: Vec::new(),
            }));

        let runtime = Runtime::new().expect("tokio runtime");
        let context = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect("request context");

        assert_eq!(context.channel_id, Some(channel_id));
        assert_eq!(context.channel_slug.as_deref(), Some("web"));
        assert_eq!(
            context.channel_resolution_source,
            Some(ChannelResolutionSource::Host)
        );
    }

    #[test]
    fn decodes_percent_encoded_query_locale() {
        let request = Request::builder()
            .uri("/api/blog/posts?locale=ru%2Dby")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();

        assert_eq!(extract_requested_locale(&parts).as_deref(), Some("ru-BY"));
    }

    #[test]
    fn unknown_provenance_cannot_override_runtime_preferences() {
        let request = Request::builder()
            .uri("/api/blog/posts?locale=und")
            .header("x-medusa-locale", "und")
            .header("Cookie", "rustok-admin-locale=und")
            .header("Accept-Language", "und, fr;q=0.8")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();
        let resolved = resolve_request_locale(&parts, Some("ru"));
        assert_eq!(resolved.requested_locale.as_deref(), Some("fr"));
        assert_eq!(resolved.effective_locale, "fr");

        let request = Request::builder().body(()).expect("request");
        let (parts, _) = request.into_parts();
        let resolved = resolve_request_locale(&parts, Some("und"));
        assert_eq!(resolved.requested_locale, None);
        assert_eq!(resolved.effective_locale, "en");
    }

    #[test]
    fn prefers_query_locale_over_cookie_and_headers() {
        let request = Request::builder()
            .uri("/api/blog/posts?locale=ru")
            .header("Cookie", "rustok-admin-locale=en")
            .header("Accept-Language", "de-DE,de;q=0.9")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();

        assert_eq!(extract_requested_locale(&parts).as_deref(), Some("ru"));
    }

    #[test]
    fn falls_back_to_admin_locale_cookie_before_accept_language() {
        let request = Request::builder()
            .header("Cookie", "rustok-admin-locale=ru")
            .header("Accept-Language", "en-US,en;q=0.9")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();

        assert_eq!(extract_requested_locale(&parts).as_deref(), Some("ru"));
    }

    #[test]
    fn prefers_highest_quality_accept_language_value() {
        let request = Request::builder()
            .header("Accept-Language", "en-US;q=0.5,ru-RU;q=0.9,de;q=0.8")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();

        assert_eq!(extract_requested_locale(&parts).as_deref(), Some("ru-RU"));
    }

    #[test]
    fn repeated_accept_language_fields_share_rank_and_bounds() {
        let request = Request::builder()
            .header("Accept-Language", "de;q=0.3, fr;q=0.7")
            .header("Accept-Language", "ru, es;q=0.7, en;q=0")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();
        let (resolved, preferences) = resolve_request_locale_with_preferences(&parts, Some("en"));
        assert_eq!(resolved.requested_locale.as_deref(), Some("ru"));
        assert_eq!(
            preferences.ranked().flatten().collect::<Vec<_>>(),
            ["ru", "fr", "es", "de"]
        );
        assert!(!preferences.allows("en"));

        let mut request = Request::builder().body(()).expect("request");
        let large = "a".repeat(rustok_ui_i18n::MAX_ACCEPT_LANGUAGE_LEN);
        request
            .headers_mut()
            .append(header::ACCEPT_LANGUAGE, large.parse().unwrap());
        request
            .headers_mut()
            .append(header::ACCEPT_LANGUAGE, "ru".parse().unwrap());
        let (parts, _) = request.into_parts();
        let (resolved, preferences) = resolve_request_locale_with_preferences(&parts, Some("en"));
        assert!(preferences.ranked().next().is_none());
        assert_eq!(resolved.effective_locale, "en");

        let ranges = vec!["fr"; 33].join(",");
        let request = Request::builder()
            .header("Accept-Language", ranges.as_str())
            .header("Accept-Language", ranges.as_str())
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();
        assert!(
            resolve_request_locale_with_preferences(&parts, None)
                .1
                .ranked()
                .next()
                .is_none()
        );
    }

    #[test]
    fn explicit_locale_does_not_become_a_browser_preference_list() {
        let request = Request::builder()
            .uri("/?locale=fr")
            .header("Accept-Language", "ru, fr;q=0, en;q=0")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();
        let (_, preferences) = resolve_request_locale_with_preferences(&parts, None);
        assert_eq!(preferences.ranked().flatten().collect::<Vec<_>>(), ["fr"]);
        assert!(preferences.allows("en"));
    }

    #[test]
    fn rejects_cross_tenant_authenticated_context() {
        let tenant_id = Uuid::new_v4();
        let request = Request::builder().body(()).expect("request");
        let (mut parts, _) = request.into_parts();
        insert_test_tenant(&mut parts, tenant_id, "en");
        insert_resolved_locale(&mut parts, "en");
        parts.extensions.insert(AuthContextExtension(AuthContext {
            user_id: Uuid::new_v4(),
            session_id: Uuid::new_v4(),
            tenant_id: Uuid::new_v4(),
            permissions: Vec::new(),
            client_id: None,
            scopes: Vec::new(),
            grant_type: "direct".to_string(),
        }));

        let runtime = Runtime::new().expect("tokio runtime");
        let rejection = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect_err("auth tenant mismatch must fail closed");

        assert_eq!(
            rejection,
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Trusted auth context tenant mismatch",
            )
        );
    }

    #[test]
    fn rejects_cross_tenant_channel_context() {
        let tenant_id = Uuid::new_v4();
        let request = Request::builder().body(()).expect("request");
        let (mut parts, _) = request.into_parts();
        insert_test_tenant(&mut parts, tenant_id, "en");
        insert_resolved_locale(&mut parts, "en");
        parts
            .extensions
            .insert(ChannelContextExtension(ChannelContext {
                id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                slug: "web".to_string(),
                name: "Web".to_string(),
                is_active: true,
                status: "active".to_string(),
                target_type: Some("web_domain".to_string()),
                target_value: Some("example.test".to_string()),
                settings: serde_json::json!({}),
                resolution_source: ChannelResolutionSource::Host,
                resolution_trace: Vec::new(),
            }));

        let runtime = Runtime::new().expect("tokio runtime");
        let rejection = runtime
            .block_on(RequestContext::from_request_parts(&mut parts, &()))
            .expect_err("channel tenant mismatch must fail closed");

        assert_eq!(
            rejection,
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Trusted channel context tenant mismatch",
            )
        );
    }

    #[test]
    fn prefers_medusa_locale_header_over_cookie_and_accept_language() {
        let request = Request::builder()
            .header("x-medusa-locale", "de-DE")
            .header("Cookie", "rustok-admin-locale=ru")
            .header("Accept-Language", "en-US,en;q=0.9")
            .body(())
            .expect("request");
        let (parts, _) = request.into_parts();

        assert_eq!(extract_requested_locale(&parts).as_deref(), Some("de-DE"));
    }

    #[test]
    fn validates_and_bounds_correlation_id() {
        assert!(is_valid_correlation_id("abc-123_XYZ.456"));
        assert!(is_valid_correlation_id(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
        ));
        assert!(!is_valid_correlation_id(""));
        assert!(!is_valid_correlation_id(&"a".repeat(129)));
        assert!(!is_valid_correlation_id("id with spaces"));
        assert!(!is_valid_correlation_id("id\nwith\nnewlines"));
        assert!(!is_valid_correlation_id("id\r\nCRLF"));
    }

    #[test]
    fn traceparent_accepts_only_one_valid_version_zero_header() {
        const VALID: &str = "00-463ac35c9f6413ad48485a3953bb6124-0020000000000001-01";
        let mut headers = HeaderMap::new();
        assert_eq!(extract_traceparent(&headers), None);
        headers.insert("traceparent", VALID.parse().unwrap());
        assert_eq!(extract_traceparent(&headers), Some(VALID));
        headers.append("traceparent", VALID.parse().unwrap());
        assert_eq!(extract_traceparent(&headers), None);

        for invalid in [
            "00-00000000000000000000000000000000-0020000000000001-01",
            "00-463ac35c9f6413ad48485a3953bb6124-0000000000000000-01",
            "00-463ac35c9f6413ad48485a3953bb612A-0020000000000001-01",
            "ff-463ac35c9f6413ad48485a3953bb6124-0020000000000001-01",
            "00-463ac35c9f6413ad48485a3953bb6124-0020000000000001-01-00",
            "00-secret-value",
        ] {
            headers.insert("traceparent", invalid.parse().unwrap());
            assert_eq!(extract_traceparent(&headers), None);
        }
    }

    #[test]
    fn extract_correlation_id_falls_back_on_oversized_or_malformed_header() {
        let mut headers = HeaderMap::new();
        headers.insert("x-correlation-id", "my-valid-id-123".parse().unwrap());
        assert_eq!(extract_correlation_id(&headers), "my-valid-id-123");

        let mut headers_malformed = HeaderMap::new();
        headers_malformed.insert(
            "x-correlation-id",
            "invalid id with spaces".parse().unwrap(),
        );
        let extracted = extract_correlation_id(&headers_malformed);
        assert_ne!(extracted, "invalid id with spaces");
        assert!(Uuid::parse_str(&extracted).is_ok());
    }
}

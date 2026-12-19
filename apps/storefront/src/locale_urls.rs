use axum::{
    extract::{Request, State},
    http::{HeaderValue, header},
    middleware::Next,
    response::Response,
};

pub(crate) const PICKER_QUERY: &str = "storefront_language";
const SHOPPER_COOKIE: &str = "rustok-storefront-locale";

#[derive(Clone)]
pub(crate) struct LocaleUrls {
    pub(crate) locale: String,
    pub(crate) bare: bool,
    pub(crate) redirect_shopper: bool,
}

fn admitted_locale(policy: &rustok_api::SiteLocaleAdmission, raw: &str) -> Option<String> {
    rustok_api::normalize_locale_tag(raw)
        .filter(|locale| policy.enabled_locales().any(|enabled| enabled == locale))
}

fn cookie_value(request: &Request, policy: &rustok_api::SiteLocaleAdmission) -> Option<String> {
    let mut values = request
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|entry| entry.trim().split_once('='))
        .filter(|(name, _)| *name == SHOPPER_COOKIE)
        .map(|(_, value)| value);
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    admitted_locale(policy, first)
}

pub(crate) fn current() -> Option<LocaleUrls> {
    use leptos::prelude::use_context;
    use_context::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<LocaleUrls>().cloned())
}

pub(crate) fn bare_navigation() -> bool {
    current().is_some_and(|mode| mode.bare)
}

/// Convert only an owner-validated, same-locale document route.
pub(crate) fn presentation_location<'a>(canonical: &'a str, locale: &str) -> &'a str {
    if !bare_navigation() {
        return canonical;
    }
    let Some(path) = canonical
        .strip_prefix('/')
        .and_then(|path| path.strip_prefix(locale))
    else {
        return canonical;
    };
    let Some(rest) = path.strip_prefix('/') else {
        return canonical;
    };
    let route = rest.split(['?', '#']).next().unwrap_or_default();
    if bare_document_target(route).is_some() {
        path
    } else {
        canonical
    }
}

fn bare_document_target(rest: &str) -> Option<String> {
    // Known document route families only. Shop requires the owner lookup before
    // choosing the bare segment. Public feed/assets and server shell are excluded.
    let segments = rest.split('/').collect::<Vec<_>>();
    let supported = match segments.as_slice() {
        [""] | ["messages"] => true,
        ["modules", segment] => !segment.is_empty(),
        #[cfg(feature = "ui-forum")]
        ["forum", "c", slug] => !slug.is_empty(),
        #[cfg(feature = "ui-forum")]
        ["forum", "t", id, slug] => !id.is_empty() && !slug.is_empty(),
        _ => false,
    };
    if !supported
        || segments.iter().any(|segment| {
            matches!(*segment, "." | "..")
                || segment
                    .bytes()
                    .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
        })
    {
        return None;
    }
    Some(format!("/{rest}"))
}

pub(crate) fn shopper_redirect(
    bare_path: &str,
    locale: &str,
    query: impl IntoIterator<Item = (String, String)>,
) -> Response {
    let target = with_safe_query(bare_path, query);
    let mut response = super::redirect_response(&target, Some(307));
    set_preference(&mut response, locale);
    response
}

pub(crate) fn with_safe_query(
    bare_path: &str,
    query: impl IntoIterator<Item = (String, String)>,
) -> String {
    // Callers supply an owner/host-constructed path, never a caller return URL.
    let filtered = query
        .into_iter()
        .filter(|(key, _)| {
            !matches!(
                key.as_str(),
                PICKER_QUERY | "locale" | "lang" | "token" | "access_token" | "refresh_token"
            )
        })
        .collect::<Vec<_>>();
    let pairs = filtered
        .iter()
        .map(|(key, value)| (key.as_str(), Some(value.clone())))
        .collect::<Vec<_>>();
    rustok_ui_core::apply_ui_query_pairs(bare_path, &pairs)
}

fn set_preference(response: &mut Response, locale: &str) {
    if let Ok(cookie) = HeaderValue::from_str(&format!(
        "{SHOPPER_COOKIE}={locale}; Path=/; Max-Age=31536000; SameSite=Lax; HttpOnly; Secure"
    )) {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
}

pub(crate) async fn apply(
    State(runtime): State<rustok_api::HostRuntimeContext>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(policy) = request
        .extensions()
        .get::<rustok_api::SiteLocaleAdmission>()
        .cloned()
    else {
        return next.run(request).await;
    };
    let tenant = request
        .extensions()
        .get::<rustok_api::TenantContextExtension>()
        .map(|extension| extension.0.clone());
    let Some(tenant) = tenant.filter(|tenant| tenant.is_active && !tenant.id.is_nil()) else {
        return next.run(request).await;
    };
    let global_mode = rustok_tenant::TenantService::new(runtime.db_clone())
        .find_tenant_module(tenant.id, "channel")
        .await
        .ok()
        .flatten()
        .filter(|record| record.enabled != Some(false))
        .is_some_and(|record| rustok_api::request::hide_storefront_locale_prefix(&record.settings));
    let mode = if let Some(channel) = request
        .extensions()
        .get::<rustok_api::ChannelContextExtension>()
        .map(|extension| extension.0.clone())
    {
        use rustok_api::{PortActor, PortContext};
        use rustok_channel_ports::{CHANNEL_LOCALE_PREFIX_READ_CLAIM, ChannelLocalePrefixReadPort};

        if let Some(port) = runtime.shared_get::<std::sync::Arc<dyn ChannelLocalePrefixReadPort>>()
        {
            let context = PortContext::new(
                tenant.id.to_string(),
                PortActor::service("rustok-storefront.locale-urls"),
                policy.default_locale(),
                format!("storefront-locale-urls:{}", tenant.id),
            )
            .with_claim(CHANNEL_LOCALE_PREFIX_READ_CLAIM)
            .with_deadline(std::time::Duration::from_secs(2));
            match port.hide_locale_prefix(context, &channel).await {
                Ok(override_mode) => override_mode.unwrap_or(global_mode),
                Err(_) => false,
            }
        } else {
            false
        }
    } else {
        global_mode
    };
    if !mode {
        return next.run(request).await;
    }
    let query =
        rustok_ui_core::decode_single_value_ui_query(request.uri().query().unwrap_or_default())
            .unwrap_or_default();
    let picker = query.get(PICKER_QUERY).is_some_and(|value| value == "1");
    let preference = cookie_value(&request, &policy);
    let navigation = super::is_document_navigation(request.method(), request.headers());
    let redirect_shopper = navigation && (picker || preference.is_some());
    let path = request.uri().path().strip_prefix('/').unwrap_or_default();
    let (first, rest) = path.split_once('/').unwrap_or((path, ""));
    let explicit = (!matches!(first, "modules" | "messages" | "forum" | "shop" | "assets"))
        .then(|| admitted_locale(&policy, first))
        .flatten();
    let configured_section_index = rest
        .strip_prefix("modules/")
        .is_some_and(|module| crate::section_routes::is_index(module, &query));
    if let (true, Some(locale), Some(bare_path)) = (
        redirect_shopper && !configured_section_index,
        explicit.as_deref(),
        bare_document_target(rest),
    ) {
        return shopper_redirect(&bare_path, locale, query);
    }
    let bare = explicit.is_none();
    let locale = explicit
        .or_else(|| preference.clone())
        .unwrap_or_else(|| policy.default_locale().to_owned());
    let initialize_preference =
        bare && preference.is_none() && navigation && admitted_locale(&policy, &locale).is_some();
    request.extensions_mut().insert(LocaleUrls {
        locale: locale.clone(),
        bare,
        redirect_shopper,
    });
    if bare {
        request.headers_mut().remove(header::IF_NONE_MATCH);
        request.headers_mut().remove(header::IF_MODIFIED_SINCE);
    }
    let mut response = next.run(request).await;
    if bare {
        super::mark_private(&mut response);
        response.headers_mut().remove(header::ETAG);
        if initialize_preference && response.status().is_success() {
            set_preference(&mut response, &locale);
        }
    }
    response
}

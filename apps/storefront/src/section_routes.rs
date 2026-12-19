//! Host dispatch for configurable Blog/Forum index paths. Detail routes and
//! content rendering stay with their existing owner modules.
use std::collections::{BTreeMap, HashMap};

use axum::response::Response;
use rustok_api::SiteLocaleAdmission;
use rustok_pages_storefront::StorefrontSectionLocaleRoute;
use rustok_web::CspNonce;

use crate::{DEFAULT_STOREFRONT_LOCALE, SectionDocumentLinks, locale_urls};

#[derive(Clone, Copy)]
enum Index {
    Blog,
    Forum,
}

impl Index {
    fn from_module<'query>(
        module: &str,
        get: impl Fn(&str) -> Option<&'query String>,
    ) -> Option<Self> {
        let contains = |key| get(key).is_some_and(|value| !value.trim().is_empty());
        match module {
            "blog" if cfg!(feature = "ui-blog") && !contains("slug") => Some(Self::Blog),
            "forum"
                if cfg!(feature = "ui-forum") && !contains("topic") && !contains("category") =>
            {
                Some(Self::Forum)
            }
            _ => None,
        }
    }

    fn module(self) -> &'static str {
        match self {
            Self::Blog => "blog",
            Self::Forum => "forum",
        }
    }

    fn segment(self, route: &StorefrontSectionLocaleRoute) -> Option<&str> {
        let segment = match self {
            Self::Blog => route.blog_segment.as_deref(),
            Self::Forum => route.forum_segment.as_deref(),
        }?;
        (safe_segment(segment) && segment != self.module()).then_some(segment)
    }

    fn bare_path(self, segment: Option<&str>) -> String {
        segment.map_or_else(
            || format!("/modules/{}", self.module()),
            |segment| format!("/{segment}"),
        )
    }
}

fn safe_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment.len() <= 64
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn enabled_locales(admission: Option<&SiteLocaleAdmission>) -> Vec<String> {
    admission
        .map(|policy| {
            policy
                .enabled_locales()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|locales| !locales.is_empty())
        .unwrap_or_else(|| vec![DEFAULT_STOREFRONT_LOCALE.to_owned()])
}

fn language_paths(
    index: Index,
    routes: &[StorefrontSectionLocaleRoute],
    locales: &[String],
) -> HashMap<String, String> {
    locales
        .iter()
        .map(|locale| {
            let segment = routes
                .iter()
                .find(|route| &route.locale == locale)
                .and_then(|route| index.segment(route));
            (
                locale.clone(),
                format!("/{locale}{}", index.bare_path(segment)),
            )
        })
        .collect()
}

async fn configured_routes(locales: &[String]) -> Vec<StorefrontSectionLocaleRoute> {
    rustok_pages_storefront::read_admitted_section_routes(locales)
        .await
        .ok()
        .flatten()
        .map(|admitted| admitted.routes)
        .unwrap_or_default()
}

/// Direct generated-navigation shortcuts for this admitted document only.
pub(crate) async fn navigation_paths(
    locale: &str,
    modules: &[String],
) -> Vec<(&'static str, String)> {
    use leptos::prelude::use_context;

    let admission = use_context::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<SiteLocaleAdmission>().cloned());
    let Some(admission) = admission.as_ref() else {
        return Vec::new();
    };
    if !admission.enabled_locales().any(|enabled| enabled == locale) {
        return Vec::new();
    }
    let locales = admission
        .enabled_locales()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let bare = locale_urls::bare_navigation();
    let presentation_path = |path: String| {
        if bare {
            path
        } else {
            format!("/{locale}{path}")
        }
    };
    let mounted = |module| matches!(crate::module_route_lookup(module, modules), crate::StorefrontPageLookup::Found(page) if page.module_slug == module);
    let mut links = Vec::new();

    #[cfg(feature = "ui-commerce")]
    if modules.iter().any(|module| module == "commerce")
        && matches!(
            crate::module_route_lookup("products", modules),
            crate::StorefrontPageLookup::Found(page) if page.module_slug == "product",
        )
    {
        if let Ok(Some(routes)) =
            rustok_commerce_storefront::read_admitted_shop_routes(&locales).await
        {
            if let Some(route) = routes
                .iter()
                .find(|route| route.locale == locale && safe_segment(&route.segment))
            {
                links.push(("shop", presentation_path(format!("/{}", route.segment))));
            }
        }
    }

    let blog_mounted = cfg!(feature = "ui-blog") && mounted("blog");
    let forum_mounted = cfg!(feature = "ui-forum") && mounted("forum");
    if blog_mounted || forum_mounted {
        if let Ok(Some(admitted)) =
            rustok_pages_storefront::read_admitted_section_routes(&locales).await
        {
            let current = admitted.routes.iter().find(|row| row.locale == locale);
            for (index, enabled) in [
                (Index::Blog, blog_mounted && admitted.blog_enabled),
                (Index::Forum, forum_mounted && admitted.forum_enabled),
            ] {
                if enabled {
                    let path = index.bare_path(current.and_then(|row| index.segment(row)));
                    links.push((index.module(), presentation_path(path)));
                }
            }
        }
    }
    links
}

pub(crate) fn is_index(module: &str, query: &BTreeMap<String, String>) -> bool {
    Index::from_module(module, |key| query.get(key)).is_some()
}

/// Resolve only a known configured index. Unknown slugs are left to other
/// host handlers; canonical detail, module and feed paths are never replaced.
pub(crate) async fn custom_index_response(
    prefix: Option<&str>,
    requested: &str,
    admission: Option<&SiteLocaleAdmission>,
    nonce: Option<&CspNonce>,
    query: &HashMap<String, String>,
) -> Option<Response> {
    if !cfg!(any(feature = "ui-blog", feature = "ui-forum"))
        || !safe_segment(requested)
        || requested == "shop"
    {
        return None;
    }
    let locales = enabled_locales(admission);
    let mode = locale_urls::current();
    let locale = match prefix {
        Some(prefix) => rustok_api::normalize_locale_tag(prefix)?,
        None => mode.as_ref().filter(|mode| mode.bare)?.locale.clone(),
    };
    if !locales.contains(&locale) {
        return None;
    }
    let routes = configured_routes(&locales).await;
    let row = routes.iter().find(|route| route.locale == locale)?;
    let index = ["blog", "forum"]
        .into_iter()
        .filter_map(|module| Index::from_module(module, |key| query.get(key)))
        .find(|index| index.segment(row) == Some(requested))?;
    let modules = match crate::read_storefront_modules().await {
        Ok(modules) => modules,
        Err(()) => return Some(crate::policy_document_response(Err(()), &locale, nonce)),
    };
    if !matches!(crate::module_route_lookup(index.module(), &modules), crate::StorefrontPageLookup::Found(page) if page.module_slug == index.module())
    {
        return Some(crate::module_route_not_found(&locale, nonce));
    }

    // Legacy deep query selectors never match an index. Removing the language
    // picker marker before render keeps the owner’s overview eligible.
    let mut query = query.clone();
    if prefix.is_some() && mode.as_ref().is_some_and(|mode| mode.redirect_shopper) {
        return Some(locale_urls::shopper_redirect(
            &index.bare_path(Some(requested)),
            &locale,
            query,
        ));
    }
    query.remove(locale_urls::PICKER_QUERY);
    let language_paths = language_paths(index, &routes, &locales);
    let canonical = language_paths.get(&locale)?.clone();
    if prefix.is_some_and(|prefix| prefix != locale.as_str()) {
        return Some(crate::redirect_response(
            &locale_urls::with_safe_query(&canonical, query),
            Some(307),
        ));
    }
    let links = SectionDocumentLinks {
        canonical,
        language_paths,
    };
    Some(
        crate::render_admitted_module_page_response(
            &locale,
            index.module(),
            query,
            prefix,
            nonce,
            None,
            modules,
            Some(links),
        )
        .await,
    )
}

/// Module-base legacy links still work, but only the index is redirected.
/// A native default with no owner override stays on the existing module page.
pub(crate) async fn resolve_legacy_index(
    locale: &str,
    module: &str,
    prefix: Option<&str>,
    query: &HashMap<String, String>,
) -> Result<Option<SectionDocumentLinks>, Response> {
    use leptos::prelude::use_context;

    let Some(index) = Index::from_module(module, |key| query.get(key)) else {
        return Ok(None);
    };
    let admission = use_context::<axum::http::request::Parts>()
        .and_then(|parts| parts.extensions.get::<SiteLocaleAdmission>().cloned());
    let locales = enabled_locales(admission.as_ref());
    if !locales.iter().any(|enabled| enabled == locale) {
        return Ok(None);
    }
    let routes = configured_routes(&locales).await;
    let segment = routes
        .iter()
        .find(|row| row.locale == locale)
        .and_then(|row| index.segment(row));
    let mode = locale_urls::current();
    if prefix.is_some() && mode.as_ref().is_some_and(|mode| mode.redirect_shopper) {
        return Err(locale_urls::shopper_redirect(
            &index.bare_path(segment),
            locale,
            query.clone(),
        ));
    }
    if let Some(segment) = segment {
        let bare = index.bare_path(Some(segment));
        let target = if prefix.is_none() && mode.as_ref().is_some_and(|mode| mode.bare) {
            bare
        } else {
            format!("/{locale}{bare}")
        };
        return Err(crate::redirect_response(
            &locale_urls::with_safe_query(&target, query.clone()),
            Some(307),
        ));
    }
    if !routes.iter().any(|row| index.segment(row).is_some()) {
        return Ok(None);
    }
    let language_paths = language_paths(index, &routes, &locales);
    let canonical = format!("/{locale}{}", index.bare_path(None));
    Ok(Some(SectionDocumentLinks {
        canonical,
        language_paths,
    }))
}

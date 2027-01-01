use url::Url;
use uuid::Uuid;

use rustok_api::TenantContext;
use rustok_api::locale::resolve_by_locale_with_fallback;
use rustok_seo_targets::{
    SeoRouteMatchRecord, SeoTargetCapabilityKind, SeoTargetRouteResolveRequest, SeoTargetSlug,
    builtin_slug,
};

use crate::dto::{
    SeoAlternateLink, SeoDocument, SeoDocumentEffectiveState, SeoFieldSource, SeoFieldState,
    SeoImageAsset, SeoModuleSettings, SeoOpenGraph, SeoPageContext, SeoRedirectDecision,
    SeoRouteContext,
};
use crate::{SeoError, SeoResult};

use super::robots::{apply_robots, build_document, merge_open_graph, robots_from_directives};
use super::sitemaps::{PublicOrigin, sitemap_public_url};
use super::templates::render_generated_record;
use super::{LoadedMeta, SeoService, TargetState};

impl SeoService {
    async fn resolve_selected_canonical_route(
        &self,
        tenant_id: Uuid,
        locale: &str,
        route: &str,
    ) -> SeoResult<Option<rustok_content_ports::ResolvedContentRoute>> {
        let resolved = self
            .canonical_route_resolver()?
            .resolve_route(tenant_id, locale, route)
            .await
            .map_err(map_canonical_route_error)?;
        if let Some(value) = &resolved {
            value
                .validate_for_route(route)
                .map_err(map_canonical_route_error)?;
        }
        Ok(resolved)
    }

    pub async fn resolve_page_context(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
    ) -> SeoResult<Option<SeoPageContext>> {
        self.resolve_page_context_inner_entry(tenant, locale, route, None)
            .await
    }

    pub async fn resolve_page_context_for_request(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
        request: Option<&rustok_api::RequestContext>,
        admission: Option<&rustok_api::SiteLocaleAdmission>,
    ) -> SeoResult<Option<SeoPageContext>> {
        if request.is_some_and(|request| request.tenant_id != tenant.id) {
            return Err(SeoError::configuration("SEO publication scope mismatch"));
        }
        let channel_slug = request.and_then(|request| request.channel_slug.as_deref());
        let scoped = request
            .is_some_and(|request| request.channel_id.is_some() || request.channel_slug.is_some());
        if scoped {
            let Some(admission) = admission.filter(|admission| {
                request.is_some_and(|request| admission.matches_request(request))
            }) else {
                return Err(SeoError::configuration(
                    "SEO publication language unavailable",
                ));
            };
            let mut service = self.clone();
            service.publication = Some(admission.clone());
            let locale = rustok_api::SiteLocaleAdmission::resolve(
                Some(admission),
                Some(locale),
                request.map(|request| request.locale.as_str()),
                admission.default_locale(),
            );
            return service
                .resolve_page_context_inner_entry(tenant, &locale, route, channel_slug)
                .await;
        }
        if admission.is_some_and(|admission| admission.channel_scope().is_some()) {
            return Err(SeoError::configuration("SEO publication scope mismatch"));
        }
        self.resolve_page_context_inner_entry(tenant, locale, route, None)
            .await
    }

    async fn resolve_page_context_inner_entry(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<SeoPageContext>> {
        if !self.is_enabled(tenant.id).await? {
            return Ok(None);
        }

        let locale = super::normalize_effective_locale(locale, self.delivery_default())?;
        let route = super::normalize_route(route)?;
        let mut context = self
            .resolve_page_context_inner(tenant, locale.as_str(), route.as_str(), channel_slug)
            .await?;
        if let Some(context) = context.as_mut()
            && context
                .route
                .target_kind
                .as_ref()
                .is_some_and(|kind| kind.as_str() == builtin_slug::PRODUCT)
            && let Ok(origin) = PublicOrigin::resolve(tenant)
        {
            absolutize_social_images(&mut context.document, origin.as_str());
        }
        Ok(context)
    }

    async fn resolve_page_context_inner(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<SeoPageContext>> {
        if let Some(redirect) = self.match_redirect(tenant.id, route).await? {
            if redirect.target_url == route {
                // A stored self-loop must not 5xx the storefront route: serve the
                // page context without the redirect decision. Writes reject new
                // cycles up front; legacy rows stay observable via this warning.
                tracing::warn!(
                    tenant_id = %tenant.id,
                    route,
                    redirect_id = %redirect.id,
                    "SEO redirect self-loop suppressed at runtime"
                );
            } else if let Some(next) = self
                .match_redirect(tenant.id, redirect.target_url.as_str())
                .await?
                && (next.target_url == route || next.target_url == redirect.target_url)
            {
                // A stored two-hop cycle (A -> B -> A) would spin the browser:
                // suppress the redirect instead of forwarding into the loop.
                tracing::warn!(
                    tenant_id = %tenant.id,
                    route,
                    redirect_target = %redirect.target_url,
                    next_target = %next.target_url,
                    "SEO redirect two-hop cycle suppressed at runtime"
                );
            } else if redirect.target_url.starts_with('/')
                && let Some(mut context) = self
                    .resolve_redirect_target_once(
                        tenant,
                        locale,
                        redirect.target_url.as_str(),
                        channel_slug,
                    )
                    .await?
            {
                context.route.redirect = Some(SeoRedirectDecision {
                    target_url: locale_prefixed_path(locale, redirect.target_url.as_str()),
                    status_code: redirect.status_code,
                });
                return Ok(Some(context));
            } else {
                return Ok(Some(SeoPageContext {
                    route: SeoRouteContext {
                        target_kind: None,
                        target_id: None,
                        requested_locale: Some(locale.to_string()),
                        effective_locale: locale.to_string(),
                        canonical_url: route.to_string(),
                        redirect: Some(SeoRedirectDecision {
                            target_url: if redirect.target_url.starts_with('/') {
                                locale_prefixed_path(locale, redirect.target_url.as_str())
                            } else {
                                redirect.target_url
                            },
                            status_code: redirect.status_code,
                        }),
                        alternates: Vec::new(),
                    },
                    document: SeoDocument {
                        title: String::new(),
                        description: None,
                        robots: robots_from_directives(&[
                            "noindex".to_string(),
                            "nofollow".to_string(),
                        ]),
                        open_graph: None,
                        twitter: None,
                        verification: None,
                        pagination: None,
                        structured_data_blocks: Vec::new(),
                        meta_tags: Vec::new(),
                        link_tags: Vec::new(),
                        effective_state: SeoDocumentEffectiveState::default(),
                    },
                }));
            }
        }

        if self
            .load_settings(tenant.id)
            .await?
            .submodule_canonical_enabled
            && let Some(resolved) = self
                .resolve_selected_canonical_route(tenant.id, locale, route)
                .await?
            && let Ok(kind) = SeoTargetSlug::new(resolved.target_kind.as_str())
            && let Some(mut context) = self
                .load_target_page_context(
                    tenant,
                    kind,
                    resolved.target_id,
                    Some(locale.to_string()),
                    channel_slug,
                )
                .await?
        {
            if resolved.redirect_required {
                // The content URL table identifies the target and legacy alias; the
                // registered SEO provider owns the public route. Content orchestration
                // commonly stores compatibility routes such as `/modules/forum?...`,
                // which must never leak into a public redirect or override a provider's
                // localized route.
                context.route.redirect = Some(SeoRedirectDecision {
                    target_url: context.route.canonical_url.clone(),
                    status_code: 308,
                });
            }
            return Ok(Some(context));
        }

        let state = if let Some(route_match) = self
            .resolve_registered_route_match(tenant, locale, route, channel_slug)
            .await?
        {
            self.load_route_target_state(
                tenant,
                route_match.target_kind,
                route_match.target_id,
                locale,
                channel_slug,
            )
            .await?
        } else {
            None
        };

        let Some(state) = state else {
            return Ok(None);
        };
        let explicit = self
            .load_explicit_meta(tenant.id, state.target_kind.clone(), state.target_id)
            .await?;
        self.merge_page_context(tenant, state, explicit)
            .await
            .map(Some)
    }

    async fn resolve_redirect_target_once(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<SeoPageContext>> {
        if self
            .load_settings(tenant.id)
            .await?
            .submodule_canonical_enabled
            && let Some(resolved) = self
                .resolve_selected_canonical_route(tenant.id, locale, route)
                .await?
            && let Ok(kind) = SeoTargetSlug::new(resolved.target_kind.as_str())
        {
            return self
                .load_target_page_context(
                    tenant,
                    kind,
                    resolved.target_id,
                    Some(locale.to_string()),
                    channel_slug,
                )
                .await;
        }

        let state = if let Some(route_match) = self
            .resolve_registered_route_match(tenant, locale, route, channel_slug)
            .await?
        {
            self.load_route_target_state(
                tenant,
                route_match.target_kind,
                route_match.target_id,
                locale,
                channel_slug,
            )
            .await?
        } else {
            None
        };
        let Some(state) = state else {
            return Ok(None);
        };
        let explicit = self
            .load_explicit_meta(tenant.id, state.target_kind.clone(), state.target_id)
            .await?;
        self.merge_page_context(tenant, state, explicit)
            .await
            .map(Some)
    }

    async fn load_target_page_context(
        &self,
        tenant: &TenantContext,
        target_kind: SeoTargetSlug,
        target_id: Uuid,
        requested_locale: Option<String>,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<SeoPageContext>> {
        let Some(state) = self
            .load_route_target_state(
                tenant,
                target_kind.clone(),
                target_id,
                requested_locale
                    .as_deref()
                    .unwrap_or(self.delivery_default()),
                channel_slug,
            )
            .await?
        else {
            return Ok(None);
        };
        let explicit = self
            .load_explicit_meta(tenant.id, target_kind, target_id)
            .await?;
        let mut context = self.merge_page_context(tenant, state, explicit).await?;
        context.route.requested_locale = requested_locale;
        Ok(Some(context))
    }

    async fn resolve_registered_route_match(
        &self,
        tenant: &TenantContext,
        locale: &str,
        route: &str,
        channel_slug: Option<&str>,
    ) -> SeoResult<Option<SeoRouteMatchRecord>> {
        for provider in self
            .registry
            .providers_with_capability(SeoTargetCapabilityKind::Routing)
        {
            if !self
                .owner_module_enabled(tenant.id, provider.owner_module_slug())
                .await?
            {
                continue;
            }
            let route_match = provider
                .resolve_route(
                    &self.target_runtime(),
                    SeoTargetRouteResolveRequest {
                        tenant_id: tenant.id,
                        default_locale: self.delivery_default(),
                        locale,
                        route,
                        channel_slug,
                    },
                )
                .await
                .map_err(|error| {
                    SeoError::validation(format!(
                        "SEO target provider `{}` failed to resolve route: {error}",
                        provider.slug().as_str()
                    ))
                })?;
            if route_match.is_some() {
                return Ok(route_match);
            }
        }

        Ok(None)
    }

    /// Builds the effective page context for one target. This is the single
    /// formula for render, diagnostics, and previews: canonical host/slash/
    /// protocol normalization, metadata suffix/limits, OG settings, hreflang
    /// gating, and rich-snippet gating all live here so consumers cannot drift.
    #[tracing::instrument(skip(self, tenant, state, explicit), fields(tenant_id = %tenant.id))]
    pub(super) async fn merge_page_context(
        &self,
        tenant: &TenantContext,
        state: TargetState,
        explicit: Option<LoadedMeta>,
    ) -> SeoResult<SeoPageContext> {
        let settings = self.load_settings(tenant.id).await?;
        let requested_locale = state.requested_locale.clone();
        let generated = render_generated_record(
            &state,
            &settings.template_defaults,
            settings.template_overrides.get(state.target_kind.as_str()),
        );

        if let Some(explicit) = explicit {
            let translation = if let Some(policy) = &self.publication {
                let item = policy
                    .exact_candidates(&state.effective_locale)
                    .iter()
                    .find_map(|locale| {
                        explicit
                            .translations
                            .iter()
                            .find(|item| item.locale == *locale)
                    });
                // An SEO metadata overlay cannot replace the target's canonical route locale.
                rustok_api::locale::ResolvedLocale {
                    item,
                    effective_locale: state.effective_locale.clone(),
                }
            } else {
                resolve_by_locale_with_fallback(
                    explicit.translations.as_slice(),
                    state.effective_locale.as_str(),
                    Some(tenant.default_locale.as_str()),
                    |item| item.locale.as_str(),
                )
            };
            let effective_translation = translation.item.cloned();
            let effective_locale = translation.effective_locale;

            let explicit_title = effective_translation
                .as_ref()
                .and_then(|item| super::trimmed_option(item.title.clone()));
            let (title, title_source) = if let Some(title) = explicit_title {
                (title, SeoFieldSource::Explicit)
            } else if let Some(title) = generated.title.clone() {
                (title, SeoFieldSource::Generated)
            } else {
                (state.title.clone(), SeoFieldSource::Fallback)
            };

            let explicit_description = effective_translation
                .as_ref()
                .and_then(|item| super::trimmed_option(item.description.clone()));
            let (description, description_source) = if let Some(description) = explicit_description
            {
                (Some(description), SeoFieldSource::Explicit)
            } else if let Some(description) = generated.description.clone() {
                (Some(description), SeoFieldSource::Generated)
            } else {
                (state.description.clone(), SeoFieldSource::Fallback)
            };

            let (title, description) = apply_metadata_settings(title, description, &settings);

            let explicit_canonical = explicit
                .meta
                .canonical_url
                .clone()
                .filter(|value| !value.trim().is_empty());
            let (canonical_url, canonical_source) = if let Some(value) = explicit_canonical {
                let canonical = canonical_url_for_locale(effective_locale.as_str(), value.as_str());
                if canonical_host_allowed(
                    canonical.as_str(),
                    settings.allowed_canonical_hosts.as_slice(),
                ) {
                    (canonical, SeoFieldSource::Explicit)
                } else {
                    (
                        locale_prefixed_path(
                            effective_locale.as_str(),
                            state.canonical_path.as_str(),
                        ),
                        SeoFieldSource::Fallback,
                    )
                }
            } else if let Some(value) = generated.canonical_url.as_deref() {
                let canonical = canonical_url_for_locale(effective_locale.as_str(), value);
                if canonical_host_allowed(
                    canonical.as_str(),
                    settings.allowed_canonical_hosts.as_slice(),
                ) {
                    (canonical, SeoFieldSource::Generated)
                } else {
                    (
                        locale_prefixed_path(
                            effective_locale.as_str(),
                            state.canonical_path.as_str(),
                        ),
                        SeoFieldSource::Fallback,
                    )
                }
            } else {
                (
                    locale_prefixed_path(effective_locale.as_str(), state.canonical_path.as_str()),
                    SeoFieldSource::Fallback,
                )
            };

            let canonical_url = apply_canonical_protocol(
                apply_canonical_trailing_slash(
                    canonical_url,
                    settings.canonical_trailing_slash_mode.as_str(),
                ),
                settings.canonical_force_https,
            );

            let explicit_og_title = effective_translation
                .as_ref()
                .and_then(|item| super::trimmed_option(item.og_title.clone()));
            let explicit_og_desc = effective_translation
                .as_ref()
                .and_then(|item| super::trimmed_option(item.og_description.clone()));
            let explicit_og_image = effective_translation
                .as_ref()
                .and_then(|item| super::trimmed_option(item.og_image.clone()));
            let (og_title, og_desc, og_image, og_source) = resolve_open_graph_text(
                explicit_og_title,
                explicit_og_desc,
                explicit_og_image,
                generated.og_title.clone(),
                generated.og_description.clone(),
            );

            let open_graph = merge_open_graph(
                &state.open_graph,
                og_title,
                og_desc,
                og_image,
                canonical_url.as_str(),
                effective_locale.as_str(),
            );
            let open_graph = apply_open_graph_settings(open_graph, &settings);

            let (keywords, keywords_source) = if let Some(k) = effective_translation
                .as_ref()
                .and_then(|item| super::trimmed_option(item.keywords.clone()))
            {
                (Some(k), SeoFieldSource::Explicit)
            } else if let Some(k) = generated.keywords.clone() {
                (Some(k), SeoFieldSource::Generated)
            } else {
                (None, SeoFieldSource::Fallback)
            };

            let (structured_data, structured_data_source) =
                if let Some(value) = explicit.meta.structured_data.clone() {
                    (value, SeoFieldSource::Explicit)
                } else {
                    (state.structured_data, SeoFieldSource::Fallback)
                };
            let structured_data_present = !structured_data.is_null();

            return Ok(SeoPageContext {
                route: SeoRouteContext {
                    target_kind: Some(state.target_kind),
                    target_id: Some(state.target_id),
                    requested_locale,
                    effective_locale: effective_locale.clone(),
                    canonical_url: canonical_url.clone(),
                    redirect: None,
                    alternates: if settings.hreflang_enabled && settings.submodule_hreflang_enabled
                    {
                        with_x_default(
                            state.alternates,
                            settings.x_default_locale.as_deref(),
                            self.publication
                                .as_ref()
                                .map_or(tenant.default_locale.as_str(), |policy| {
                                    policy.default_locale()
                                }),
                        )
                    } else {
                        Vec::new()
                    },
                },
                document: apply_rich_snippets_setting(
                    build_document(
                        title,
                        description.clone(),
                        apply_robots(
                            explicit.meta.no_index,
                            explicit.meta.no_follow,
                            settings.default_robots.as_slice(),
                        ),
                        Some(open_graph),
                        structured_data,
                        keywords.clone(),
                        canonical_url.as_str(),
                        effective_locale.as_str(),
                        SeoDocumentEffectiveState {
                            title: field_state(title_source, true),
                            description: field_state(description_source, description.is_some()),
                            canonical_url: field_state(canonical_source, true),
                            keywords: field_state(keywords_source, keywords.is_some()),
                            robots: field_state(SeoFieldSource::Explicit, true),
                            open_graph: field_state(og_source, true),
                            twitter: field_state(
                                if generated.twitter_title.is_some()
                                    || generated.twitter_description.is_some()
                                {
                                    SeoFieldSource::Generated
                                } else {
                                    SeoFieldSource::Explicit
                                },
                                true,
                            ),
                            structured_data: field_state(
                                structured_data_source,
                                structured_data_present,
                            ),
                        },
                        generated.twitter_title,
                        generated.twitter_description,
                    ),
                    settings.submodule_rich_snippets_enabled && settings.rich_snippets_enabled,
                ),
            });
        }

        let effective_title = generated
            .title
            .clone()
            .unwrap_or_else(|| state.title.clone());
        let effective_description = generated
            .description
            .clone()
            .or_else(|| state.description.clone());
        let (effective_title, effective_description) =
            apply_metadata_settings(effective_title, effective_description, &settings);
        let canonical_url = generated
            .canonical_url
            .as_deref()
            .map(|value| canonical_url_for_locale(state.effective_locale.as_str(), value))
            .filter(|value| {
                canonical_host_allowed(value, settings.allowed_canonical_hosts.as_slice())
            })
            .unwrap_or_else(|| {
                locale_prefixed_path(
                    state.effective_locale.as_str(),
                    state.canonical_path.as_str(),
                )
            });
        let canonical_url = apply_canonical_protocol(
            apply_canonical_trailing_slash(
                canonical_url,
                settings.canonical_trailing_slash_mode.as_str(),
            ),
            settings.canonical_force_https,
        );
        let open_graph = merge_open_graph(
            &state.open_graph,
            generated.og_title.clone(),
            generated.og_description.clone(),
            None,
            canonical_url.as_str(),
            state.effective_locale.as_str(),
        );
        let open_graph = apply_open_graph_settings(open_graph, &settings);
        Ok(SeoPageContext {
            route: SeoRouteContext {
                target_kind: Some(state.target_kind),
                target_id: Some(state.target_id),
                requested_locale,
                effective_locale: state.effective_locale.clone(),
                canonical_url: canonical_url.clone(),
                redirect: None,
                alternates: if settings.hreflang_enabled && settings.submodule_hreflang_enabled {
                    with_x_default(
                        state.alternates,
                        settings.x_default_locale.as_deref(),
                        self.publication
                            .as_ref()
                            .map_or(tenant.default_locale.as_str(), |policy| {
                                policy.default_locale()
                            }),
                    )
                } else {
                    Vec::new()
                },
            },
            document: apply_rich_snippets_setting(
                build_document(
                    effective_title,
                    effective_description.clone(),
                    generated
                        .robots
                        .as_deref()
                        .map(robots_from_directives)
                        .unwrap_or_else(|| {
                            robots_from_directives(settings.default_robots.as_slice())
                        }),
                    Some(open_graph),
                    state.structured_data,
                    generated.keywords.clone(),
                    canonical_url.as_str(),
                    state.effective_locale.as_str(),
                    SeoDocumentEffectiveState {
                        title: field_state(
                            if generated.title.is_some() {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            true,
                        ),
                        description: field_state(
                            if generated.description.is_some() {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            effective_description.is_some(),
                        ),
                        canonical_url: field_state(
                            if generated.canonical_url.is_some() {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            true,
                        ),
                        keywords: field_state(
                            if generated.keywords.is_some() {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            generated.keywords.is_some(),
                        ),
                        robots: field_state(
                            if generated.robots.is_some() {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            true,
                        ),
                        open_graph: field_state(
                            if generated.og_title.is_some() || generated.og_description.is_some() {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            true,
                        ),
                        twitter: field_state(
                            if generated.twitter_title.is_some()
                                || generated.twitter_description.is_some()
                            {
                                SeoFieldSource::Generated
                            } else {
                                SeoFieldSource::Fallback
                            },
                            generated.twitter_title.is_some()
                                || generated.twitter_description.is_some(),
                        ),
                        structured_data: field_state(SeoFieldSource::Fallback, true),
                    },
                    generated.twitter_title,
                    generated.twitter_description,
                ),
                settings.submodule_rich_snippets_enabled && settings.rich_snippets_enabled,
            ),
        })
    }
}

fn field_state(source: SeoFieldSource, present: bool) -> SeoFieldState {
    SeoFieldState { source, present }
}

fn apply_rich_snippets_setting(mut document: SeoDocument, enabled: bool) -> SeoDocument {
    if !enabled {
        document.structured_data_blocks.clear();
        document.effective_state.structured_data.present = false;
    }
    document
}

/// Per-field OpenGraph text precedence shared by public render and
/// diagnostics: `explicit → generated → state` for title and description
/// independently, so a lone explicit `og:image` no longer switches the text
/// pair away from the generated template. The group source keeps its existing
/// semantics: any explicit OG input marks the group Explicit; otherwise any
/// generated text marks it Generated.
pub(super) fn resolve_open_graph_text(
    explicit_og_title: Option<String>,
    explicit_og_description: Option<String>,
    explicit_og_image: Option<String>,
    generated_og_title: Option<String>,
    generated_og_description: Option<String>,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    SeoFieldSource,
) {
    let og_title = explicit_og_title
        .clone()
        .or_else(|| generated_og_title.clone());
    let og_description = explicit_og_description
        .clone()
        .or_else(|| generated_og_description.clone());
    let og_source = if explicit_og_title.is_some()
        || explicit_og_description.is_some()
        || explicit_og_image.is_some()
    {
        SeoFieldSource::Explicit
    } else if og_title.is_some() || og_description.is_some() {
        SeoFieldSource::Generated
    } else {
        SeoFieldSource::Fallback
    };
    (og_title, og_description, explicit_og_image, og_source)
}

// Use the same trusted tenant origin as sitemap images, not the request
// Host header or the operator's (potentially cross-site) canonical page URL.
fn absolutize_social_images(document: &mut SeoDocument, origin: &str) {
    let open_graph_images = document
        .open_graph
        .iter_mut()
        .flat_map(|graph| &mut graph.images);
    let twitter_images = document
        .twitter
        .iter_mut()
        .flat_map(|card| &mut card.images);
    for image in open_graph_images.chain(twitter_images) {
        if image.url.starts_with('/') && !image.url.starts_with("//") && !image.url.contains('\\') {
            image.url = sitemap_public_url(origin, &image.url);
        }
    }
}

#[cfg(test)]
#[test]
fn product_social_images_use_trusted_origin_without_rewriting_cdn_urls() {
    let images = [
        "/api/media/public/images/id/checksum",
        "https://cdn.example.com/cover.webp",
    ]
    .into_iter()
    .map(|url| SeoImageAsset {
        url: url.into(),
        alt: Some("Product cover".into()),
        width: None,
        height: None,
        mime_type: None,
    })
    .collect::<Vec<_>>();
    let mut document = SeoDocument {
        open_graph: Some(SeoOpenGraph {
            images: images.clone(),
            ..Default::default()
        }),
        twitter: Some(crate::dto::SeoTwitterCard {
            images,
            ..Default::default()
        }),
        ..Default::default()
    };
    absolutize_social_images(&mut document, "https://store.example.com");
    for images in [
        document.open_graph.unwrap().images,
        document.twitter.unwrap().images,
    ] {
        assert_eq!(
            images[0].url,
            "https://store.example.com/api/media/public/images/id/checksum"
        );
        assert_eq!(images[0].alt.as_deref(), Some("Product cover"));
        assert_eq!(images[1].url, "https://cdn.example.com/cover.webp");
    }
}

fn apply_open_graph_settings(
    mut open_graph: SeoOpenGraph,
    settings: &SeoModuleSettings,
) -> SeoOpenGraph {
    if open_graph.site_name.is_none() {
        open_graph.site_name = settings.og_site_name.clone();
    }
    if open_graph.images.is_empty()
        && let Some(url) = settings.default_og_image_url.as_deref()
    {
        open_graph.images.push(SeoImageAsset {
            url: url.to_string(),
            alt: None,
            width: None,
            height: None,
            mime_type: None,
        });
    }
    open_graph
}

fn apply_metadata_settings(
    mut title: String,
    description: Option<String>,
    settings: &SeoModuleSettings,
) -> (String, Option<String>) {
    let max_length = settings.meta_title_max_length.max(1) as usize;
    if let Some(suffix) = settings.title_suffix.as_deref() {
        let suffix = suffix.trim();
        if !suffix.is_empty() && !title.ends_with(suffix) {
            let separator = settings.title_separator.as_str();
            // Reserve room for the separator and suffix before truncating the
            // base so a long (often generated) title can never silently drop or
            // cut the suffix; truncation happens only on the base.
            let reserved = separator.chars().count() + suffix.chars().count();
            title = truncate_chars(title, max_length.saturating_sub(reserved));
            title.push_str(separator);
            title.push_str(suffix);
        }
    }
    title = truncate_chars(title, max_length);
    let description = description
        .map(|value| truncate_chars(value, settings.meta_description_max_length.max(1) as usize));
    (title, description)
}

fn truncate_chars(value: String, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}

fn canonical_host_allowed(value: &str, allowed_hosts: &[String]) -> bool {
    if !value.starts_with("http://") && !value.starts_with("https://") {
        return true;
    }
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    if allowed_hosts.is_empty() {
        return false;
    }
    url.host_str()
        .map(|host| {
            allowed_hosts
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(host))
        })
        .unwrap_or(false)
}

fn apply_canonical_protocol(value: String, force_https: bool) -> String {
    if force_https && value.starts_with("http://") {
        format!("https://{}", &value[7..])
    } else {
        value
    }
}

fn apply_canonical_trailing_slash(value: String, mode: &str) -> String {
    if mode == "preserve" {
        return value;
    }

    if let Ok(mut url) = Url::parse(value.as_str()) {
        let normalized_path = normalize_canonical_path(url.path(), mode);
        url.set_path(normalized_path.as_str());
        return url.to_string();
    }

    let split_at = value.find(['?', '#']).unwrap_or(value.len());
    let (path, suffix) = value.split_at(split_at);
    format!("{}{}", normalize_canonical_path(path, mode), suffix)
}

fn normalize_canonical_path(path: &str, mode: &str) -> String {
    match mode {
        "always" if path != "/" && !path.ends_with('/') => format!("{path}/"),
        "never" if path != "/" => path.trim_end_matches('/').to_string(),
        _ => path.to_string(),
    }
}

pub(super) fn locale_prefixed_path(locale: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_string();
    }
    let path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let locale = locale.trim();
    if locale.is_empty() {
        return path;
    }

    // Target providers do not all share the same route authority: some return a
    // locale-neutral module route while page/forum providers return their already
    // locale-qualified public route. Keep this boundary idempotent so the SEO
    // service never turns `/en/foo` into `/en/en/foo`.
    let locale_prefix = format!("/{locale}");
    if path == locale_prefix
        || path.starts_with(format!("{locale_prefix}/").as_str())
        || path.starts_with(format!("{locale_prefix}?").as_str())
        || path.starts_with(format!("{locale_prefix}#").as_str())
    {
        return path;
    }

    if path == "/" {
        locale_prefix
    } else {
        format!("{locale_prefix}{path}")
    }
}

pub(super) fn canonical_url_for_locale(locale: &str, canonical_url: &str) -> String {
    if canonical_url.starts_with("http://") || canonical_url.starts_with("https://") {
        canonical_url.to_string()
    } else {
        locale_prefixed_path(locale, canonical_url)
    }
}

pub(super) fn with_x_default(
    mut alternates: Vec<SeoAlternateLink>,
    x_default_locale: Option<&str>,
    tenant_default_locale: &str,
) -> Vec<SeoAlternateLink> {
    let x_default_locale = x_default_locale
        .and_then(rustok_api::normalize_locale_tag)
        .unwrap_or_else(|| tenant_default_locale.to_string());
    for alternate in &mut alternates {
        alternate.x_default = alternate.locale == x_default_locale;
    }
    if let Some(href) = alternates
        .iter()
        .find(|item| item.locale == x_default_locale)
        .map(|item| item.href.clone())
    {
        alternates.push(SeoAlternateLink {
            locale: "x-default".to_string(),
            href,
            x_default: true,
        });
    }
    alternates
}

#[cfg(test)]
mod tests {
    use crate::migrations as seo_migrations;
    use crate::services::{SeoService, normalize_route};
    use crate::test_support::run_isolated_forum_migrations;
    use rustok_api::TenantContext;
    use rustok_core::events::TransactionalEventBus;
    use rustok_core::{MemoryTransport, SecurityContext};
    use rustok_forum::{CategoryService, CreateCategoryInput, CreateTopicInput, TopicService};
    use sea_orm::ActiveModelTrait;
    use sea_orm::ActiveValue::Set;
    use sea_orm::{
        ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    };
    use sea_orm_migration::SchemaManager;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn route_normalization_keeps_public_lookup_bounded() {
        assert!(normalize_route("/".to_string().as_str()).is_ok());
        assert!(normalize_route(format!("/{}", "x".repeat(511)).as_str()).is_ok());
        assert!(normalize_route(format!("/{}", "x".repeat(512)).as_str()).is_err());
        assert!(normalize_route("//external.example/path").is_err());
    }

    #[test]
    fn locale_prefixing_is_idempotent_for_provider_owned_public_routes() {
        assert_eq!(
            super::locale_prefixed_path("en", "/modules/pages?slug=about"),
            "/en/modules/pages?slug=about"
        );
        assert_eq!(
            super::locale_prefixed_path("en", "/en/modules/pages?slug=about"),
            "/en/modules/pages?slug=about"
        );
        assert_eq!(
            super::canonical_url_for_locale("en", "/en/forum/c/general"),
            "/en/forum/c/general"
        );
        assert_eq!(
            super::locale_prefixed_path("en", "/en?tab=overview"),
            "/en?tab=overview"
        );
        assert_eq!(
            super::locale_prefixed_path("en", "https://example.test/en/about"),
            "https://example.test/en/about"
        );
    }

    #[test]
    fn open_graph_text_resolves_per_field_with_explicit_image_preserved() {
        use crate::dto::SeoFieldSource;

        // A lone explicit og:image must not switch the text pair off the template.
        let (title, description, image, source) = super::resolve_open_graph_text(
            None,
            None,
            Some("/images/og.png".to_string()),
            Some("Generated title".to_string()),
            Some("Generated description".to_string()),
        );
        assert_eq!(title.as_deref(), Some("Generated title"));
        assert_eq!(description.as_deref(), Some("Generated description"));
        assert_eq!(image.as_deref(), Some("/images/og.png"));
        assert_eq!(source, SeoFieldSource::Explicit);

        // Explicit title with no explicit description falls through per field.
        let (title, description, image, source) = super::resolve_open_graph_text(
            Some("Explicit title".to_string()),
            None,
            None,
            Some("Generated title".to_string()),
            Some("Generated description".to_string()),
        );
        assert_eq!(title.as_deref(), Some("Explicit title"));
        assert_eq!(description.as_deref(), Some("Generated description"));
        assert_eq!(image, None);
        assert_eq!(source, SeoFieldSource::Explicit);

        // Fully generated text reports Generated; empty inputs report Fallback.
        let (title, _, _, source) = super::resolve_open_graph_text(
            None,
            None,
            None,
            Some("Generated title".to_string()),
            None,
        );
        assert_eq!(title.as_deref(), Some("Generated title"));
        assert_eq!(source, SeoFieldSource::Generated);

        let (_, _, _, source) = super::resolve_open_graph_text(None, None, None, None, None);
        assert_eq!(source, SeoFieldSource::Fallback);
    }

    #[test]
    fn title_suffix_survives_truncation() {
        let settings = crate::dto::SeoModuleSettings {
            title_separator: " | ".to_string(),
            title_suffix: Some("Example Site".to_string()),
            meta_title_max_length: 40,
            ..Default::default()
        };

        let base = "A".repeat(60);
        let (title, _) = super::apply_metadata_settings(base, None, &settings);
        assert_eq!(
            title.chars().count(),
            40,
            "truncated title keeps the reserved separator+suffix tail"
        );
        assert!(
            title.ends_with(" | Example Site"),
            "suffix and separator must survive truncation whole: {title}"
        );

        // Without a suffix, plain truncation is unchanged.
        let (title, _) = super::apply_metadata_settings("B".repeat(100), None, &settings);
        assert_eq!(title.chars().count(), 40);
        assert!(title.starts_with("BBB"));
    }

    #[test]
    fn canonical_trailing_slash_policy_handles_absolute_and_relative_urls() {
        assert_eq!(
            super::apply_canonical_trailing_slash(
                "https://example.test/docs?from=seo#top".to_string(),
                "always",
            ),
            "https://example.test/docs/?from=seo#top"
        );
        assert_eq!(
            super::apply_canonical_trailing_slash("/docs/?from=seo".to_string(), "never"),
            "/docs?from=seo"
        );
        assert_eq!(
            super::apply_canonical_trailing_slash("/docs/".to_string(), "preserve"),
            "/docs/"
        );
        assert!(super::canonical_host_allowed(
            "https://allowed.example/docs",
            &["allowed.example".to_string()]
        ));
        assert!(!super::canonical_host_allowed(
            "https://user:secret@allowed.example/docs",
            &[]
        ));
        assert!(!super::canonical_host_allowed(
            "https://allowed.example/docs",
            &[]
        ));
        assert!(!super::canonical_host_allowed(
            "https://other.example/docs",
            &["allowed.example".to_string()]
        ));
    }

    async fn test_db() -> DatabaseConnection {
        let db_url = format!(
            "sqlite:file:seo_routing_{}?mode=memory&cache=shared",
            Uuid::new_v4()
        );
        let mut opts = ConnectOptions::new(db_url);
        opts.max_connections(5)
            .min_connections(1)
            .sqlx_logging(false);
        Database::connect(opts)
            .await
            .expect("failed to connect seo routing sqlite db")
    }

    async fn seed_meta_tables(db: &DatabaseConnection) {
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "CREATE TABLE meta (
                id TEXT PRIMARY KEY,
                tenant_id TEXT NOT NULL,
                target_type TEXT NOT NULL,
                target_id TEXT NOT NULL,
                no_index INTEGER NOT NULL,
                no_follow INTEGER NOT NULL,
                canonical_url TEXT NULL,
                structured_data TEXT NULL
            )"
            .to_string(),
        ))
        .await
        .expect("create meta table");
        db.execute_raw(Statement::from_string(
            DbBackend::Sqlite,
            "CREATE TABLE meta_translations (
                id TEXT PRIMARY KEY,
                meta_id TEXT NOT NULL,
                locale TEXT NOT NULL,
                title TEXT NULL,
                description TEXT NULL,
                keywords TEXT NULL,
                og_title TEXT NULL,
                og_description TEXT NULL,
                og_image TEXT NULL
            )"
            .to_string(),
        ))
        .await
        .expect("create meta_translations table");
    }

    async fn enable_module(db: &DatabaseConnection, tenant_id: Uuid, module_slug: &str) {
        rustok_test_host::enable_module(db, tenant_id, module_slug, serde_json::json!({}))
            .await
            .expect("insert tenant module row");
    }

    async fn enable_seo_module(db: &DatabaseConnection, tenant_id: Uuid) {
        enable_module(db, tenant_id, "seo").await;
    }

    async fn run_seo_migrations(db: &DatabaseConnection) {
        let manager = SchemaManager::new(db);
        for migration in seo_migrations::migrations() {
            migration
                .up(&manager)
                .await
                .expect("seo migration should apply");
        }
    }

    fn tenant_context(tenant_id: Uuid) -> TenantContext {
        TenantContext {
            id: tenant_id,
            name: "SEO Forum Tenant".to_string(),
            slug: "seo-forum".to_string(),
            domain: Some("forum.example.com".to_string()),
            settings: serde_json::json!({}),
            default_locale: "en".to_string(),
            is_active: true,
        }
    }

    #[tokio::test]
    async fn resolve_page_context_supports_isolated_forum_direct_routes() {
        let db = test_db().await;
        let tenant_id = rustok_test_host::setup_module_settings(&db)
            .await
            .expect("prepare module settings");
        seed_meta_tables(&db).await;
        run_seo_migrations(&db).await;
        run_isolated_forum_migrations(&db).await;

        enable_seo_module(&db, tenant_id).await;
        enable_module(&db, tenant_id, "forum").await;
        let tenant = tenant_context(tenant_id);
        let transport = Arc::new(MemoryTransport::new());
        let _receiver = transport.subscribe();
        let event_bus = TransactionalEventBus::new(transport);
        let security = SecurityContext::system();

        let category = CategoryService::new(db.clone())
            .create(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security.clone(),
                CreateCategoryInput {
                    locale: "en".to_string(),
                    name: "General".to_string(),
                    slug: "general".to_string(),
                    description: Some("Public category".to_string()),
                    icon: None,
                    color: None,
                    parent_id: None,
                    position: Some(0),
                    moderated: false,
                },
            )
            .await
            .expect("forum category should be created");
        CategoryService::new(db.clone())
            .get_with_locale_fallback(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                SecurityContext::system(),
                category.id,
                "en",
                Some("en"),
            )
            .await
            .expect("forum category should be readable after create");

        let topic = TopicService::new(db.clone(), event_bus.clone())
            .create(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security,
                CreateTopicInput {
                    locale: "en".to_string(),
                    category_id: category.id,
                    title: "Welcome thread".to_string(),
                    slug: Some("welcome-thread".to_string()),
                    body: rustok_api::RichTextDocument::single_paragraph(
                        "Introduce yourself to the community.",
                    ),
                    metadata: serde_json::json!({}),
                    tags: vec![],
                    channel_slugs: None,
                },
            )
            .await
            .expect("forum topic should be created");

        let now = chrono::Utc::now().fixed_offset();
        rustok_forum::entities::forum_topic_route::ActiveModel {
            tenant_id: Set(tenant_id),
            locale: Set("en".to_string()),
            source_route: Set("/modules/forum?topic=legacy".to_string()),
            target_kind: Set("forum_topic".to_string()),
            target_id: Set(topic.id),
            created_at: Set(now),
            updated_at: Set(now),
        }
        .insert(&db)
        .await
        .expect("legacy forum topic redirect should be inserted");

        let service = SeoService::with_builtin_registry(db.clone(), event_bus);
        assert!(
            service
                .is_enabled(tenant.id)
                .await
                .expect("seo module enabled lookup should succeed"),
            "seo module should be enabled for tenant"
        );

        let legacy_alias_context = service
            .resolve_page_context(&tenant, "en", "/modules/forum?topic=legacy")
            .await
            .expect("legacy content alias SEO route should resolve")
            .expect("legacy content alias SEO context should exist");
        assert_eq!(
            legacy_alias_context
                .route
                .redirect
                .as_ref()
                .map(|redirect| redirect.target_url.as_str()),
            Some(legacy_alias_context.route.canonical_url.as_str())
        );
        assert!(
            legacy_alias_context
                .route
                .canonical_url
                .starts_with("/en/forum/t/"),
            "content aliases must redirect to the Forum route owner's public path"
        );
        let category_meta = service
            .seo_meta(
                &tenant,
                crate::SeoTargetSlug::new(crate::seo_builtin_slug::FORUM_CATEGORY)
                    .expect("builtin forum category slug must stay valid"),
                category.id,
                Some("en"),
            )
            .await
            .expect("forum category fallback meta should resolve");
        assert!(
            category_meta.is_some(),
            "forum category target loader should resolve"
        );

        let category_context = service
            .resolve_page_context(
                &tenant,
                "en",
                format!("/modules/forum?category={}", category.id).as_str(),
            )
            .await
            .expect("forum category SEO route should resolve")
            .expect("forum category SEO context should exist");
        assert_eq!(
            category_context.route.target_kind,
            Some(
                crate::SeoTargetSlug::new(crate::seo_builtin_slug::FORUM_CATEGORY)
                    .expect("builtin forum category slug must stay valid")
            )
        );
        assert_eq!(category_context.route.target_id, Some(category.id));
        // The isolated Forum registry has no Taxonomy adapter. The category read
        // resolves the owner identity, not localized Taxonomy copy.
        assert_eq!(category_context.document.title, category.id.to_string());

        let topic_context = service
            .resolve_page_context(
                &tenant,
                "en",
                format!("/modules/forum?category={}&topic={}", category.id, topic.id).as_str(),
            )
            .await
            .expect("forum topic SEO route should resolve")
            .expect("forum topic SEO context should exist");
        assert_eq!(
            topic_context.route.target_kind,
            Some(
                crate::SeoTargetSlug::new(crate::seo_builtin_slug::FORUM_TOPIC)
                    .expect("builtin forum topic slug must stay valid")
            )
        );
        assert_eq!(topic_context.document.title, "Welcome thread");
        assert!(
            topic_context
                .route
                .canonical_url
                .ends_with("/welcome-thread")
        );
    }

    #[tokio::test]
    async fn resolve_page_context_for_channel_supports_restricted_forum_topics() {
        let db = test_db().await;
        let tenant_id = rustok_test_host::setup_module_settings(&db)
            .await
            .expect("prepare module settings");
        seed_meta_tables(&db).await;
        run_seo_migrations(&db).await;
        run_isolated_forum_migrations(&db).await;

        enable_seo_module(&db, tenant_id).await;
        enable_module(&db, tenant_id, "forum").await;
        let tenant = tenant_context(tenant_id);
        let transport = Arc::new(MemoryTransport::new());
        let _receiver = transport.subscribe();
        let event_bus = TransactionalEventBus::new(transport);
        let security = SecurityContext::system();

        let category = CategoryService::new(db.clone())
            .create(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security.clone(),
                CreateCategoryInput {
                    locale: "en".to_string(),
                    name: "Support".to_string(),
                    slug: "support".to_string(),
                    description: Some("Restricted support".to_string()),
                    icon: None,
                    color: None,
                    parent_id: None,
                    position: Some(0),
                    moderated: false,
                },
            )
            .await
            .expect("forum category should be created");

        let topic = TopicService::new(db.clone(), event_bus.clone())
            .create(
                rustok_api::StorageScope::try_from(tenant_id).expect("fixture storage"),
                security,
                CreateTopicInput {
                    locale: "en".to_string(),
                    category_id: category.id,
                    title: "Mobile release notes".to_string(),
                    slug: Some("mobile-release-notes".to_string()),
                    body: rustok_api::RichTextDocument::single_paragraph(
                        "Visible only for the mobile channel.",
                    ),
                    metadata: serde_json::json!({}),
                    tags: vec![],
                    channel_slugs: Some(vec!["mobile".to_string()]),
                },
            )
            .await
            .expect("restricted forum topic should be created");

        let service = SeoService::with_builtin_registry(db.clone(), event_bus);
        let route = format!("/modules/forum?category={}&topic={}", category.id, topic.id);

        let without_channel = service
            .resolve_page_context(&tenant, "en", route.as_str())
            .await
            .expect("forum SEO route without channel should resolve");
        assert!(
            without_channel.is_none(),
            "restricted forum topic should stay hidden without request channel",
        );

        let channel_id = Uuid::new_v4();
        let request = rustok_api::RequestContext {
            tenant_id,
            user_id: None,
            channel_id: Some(channel_id),
            channel_slug: Some("mobile".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "seo-test".into(),
        };
        let admission = rustok_api::SiteLocaleAdmission::new(["en"], "en".into())
            .with_channel_policy(
                rustok_api::ChannelPublicationScope {
                    tenant_id,
                    channel_id,
                    slug: "mobile".into(),
                    revision: 1,
                },
                Default::default(),
            )
            .unwrap();
        assert!(
            service
                .resolve_page_context_for_request(&tenant, "en", &route, Some(&request), None)
                .await
                .is_err()
        );
        let mut foreign = request.clone();
        foreign.channel_id = Some(Uuid::new_v4());
        assert!(
            service
                .resolve_page_context_for_request(
                    &tenant,
                    "en",
                    &route,
                    Some(&foreign),
                    Some(&admission)
                )
                .await
                .is_err()
        );
        let with_channel = service
            .resolve_page_context_for_request(
                &tenant,
                "fr",
                route.as_str(),
                Some(&request),
                Some(&admission),
            )
            .await
            .expect("forum SEO route with channel should resolve")
            .expect("restricted forum topic should resolve for matching channel");
        assert_eq!(
            with_channel.route.target_kind,
            Some(
                crate::SeoTargetSlug::new(crate::seo_builtin_slug::FORUM_TOPIC)
                    .expect("builtin forum topic slug must stay valid")
            )
        );
        assert_eq!(with_channel.document.title, "Mobile release notes");
    }
}

fn map_canonical_route_error(error: rustok_api::PortError) -> SeoError {
    use rustok_api::PortErrorKind;
    match error.kind {
        PortErrorKind::Validation => SeoError::validation(error.message),
        PortErrorKind::NotFound => SeoError::NotFound,
        PortErrorKind::Forbidden => SeoError::PermissionDenied,
        PortErrorKind::Unavailable | PortErrorKind::Timeout => SeoError::Database(
            sea_orm::DbErr::Custom("Canonical route provider unavailable".into()),
        ),
        PortErrorKind::Conflict | PortErrorKind::InvariantViolation => {
            SeoError::configuration("Canonical route projection contract rejected")
        }
    }
}

#[cfg(test)]
mod canonical_route_port_error_tests {
    use super::*;
    use rustok_api::PortError;

    #[test]
    fn canonical_route_errors_preserve_retryability_without_native_details() {
        let unavailable = map_canonical_route_error(PortError::unavailable(
            "content.route_unavailable",
            "private storage error",
        ));
        assert!(unavailable.is_retryable());
        assert!(!unavailable.to_string().contains("private storage error"));
        assert!(matches!(
            map_canonical_route_error(PortError::validation(
                "content.route_invalid",
                "invalid path"
            )),
            SeoError::Validation(_)
        ));
        assert!(matches!(
            map_canonical_route_error(PortError::invariant_violation(
                "content.route_projection_invalid",
                "invalid result"
            )),
            SeoError::Configuration(_)
        ));
    }
}

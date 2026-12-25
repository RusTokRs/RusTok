use std::time::Instant;

use async_graphql::{Context, FieldError, Object, Result, SimpleObject};
use rustok_api::{PortError, PortErrorKind, TenantContext, graphql::GraphQLError};
use rustok_telemetry::metrics;
use uuid::Uuid;

use rustok_content_ports::{ResolvedContentRoute, SharedCanonicalRouteResolver};

#[derive(Default)]
pub struct ContentQuery;

#[Object]
impl ContentQuery {
    async fn resolve_canonical_route(
        &self,
        ctx: &Context<'_>,
        route: String,
        locale: String,
    ) -> Result<Option<ResolvedCanonicalRoute>> {
        let resolver = ctx.data::<SharedCanonicalRouteResolver>()?;
        let tenant = ctx.data::<TenantContext>()?;
        if tenant.id.is_nil() {
            return Err(FieldError::new("Tenant ID must not be nil"));
        }
        let route = route.trim();
        if route.is_empty() {
            return Err(FieldError::new("route must not be empty"));
        }
        if route.len() > 512 {
            return Err(FieldError::new("route must be <= 512 chars"));
        }
        let locale = locale.trim();
        if locale.is_empty() {
            return Err(FieldError::new("locale must not be empty"));
        }
        if locale.len() > 32 {
            return Err(FieldError::new("locale must be <= 32 chars"));
        }
        let lookup_started_at = Instant::now();
        let resolved = resolver
            .0
            .resolve_route(tenant.id, locale, route)
            .await
            .map_err(map_route_error)?;
        if let Some(value) = &resolved {
            value.validate_for_route(route).map_err(map_route_error)?;
        }

        metrics::record_read_path_query(
            "graphql",
            "content.resolve_canonical_route",
            "canonical_lookup",
            lookup_started_at.elapsed().as_secs_f64(),
            resolved.is_some() as u64,
        );

        Ok(resolved.map(ResolvedCanonicalRoute::from))
    }
}

#[derive(SimpleObject, Debug, Clone)]
pub struct ResolvedCanonicalRoute {
    pub target_kind: String,
    pub target_id: Uuid,
    pub locale: String,
    pub matched_url: String,
    pub canonical_url: String,
    pub redirect_required: bool,
}

impl From<ResolvedContentRoute> for ResolvedCanonicalRoute {
    fn from(value: ResolvedContentRoute) -> Self {
        Self {
            target_kind: value.target_kind,
            target_id: value.target_id,
            locale: value.locale,
            matched_url: value.matched_url,
            canonical_url: value.canonical_url,
            redirect_required: value.redirect_required,
        }
    }
}

fn map_route_error(error: PortError) -> FieldError {
    match error.kind {
        PortErrorKind::Validation
        | PortErrorKind::Forbidden
        | PortErrorKind::NotFound
        | PortErrorKind::Conflict => FieldError::new(error.message),
        PortErrorKind::Unavailable | PortErrorKind::Timeout | PortErrorKind::InvariantViolation => {
            <FieldError as GraphQLError>::internal_error("Canonical route lookup failed")
        }
    }
}

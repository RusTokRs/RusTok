use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub use rustok_api::{
    PortActor, PortCallPolicy, PortContext, PortError, PortErrorKind, TenantLocale,
};

/// Transport-neutral selector for tenant resolution/read consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TenantReadSelector {
    Id(Uuid),
    Slug(String),
    Domain(String),
}

/// Transport-neutral request for tenant read-projection consumers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantReadRequest {
    pub selector: TenantReadSelector,
    pub include_inactive: bool,
}

/// Transport-neutral tenant projection exposed by the tenant owner module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantReadProjection {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub domain: Option<String>,
    pub is_active: bool,
    pub default_locale: String,
    pub settings: serde_json::Value,
}

/// Installed Tenant owner factory. Consumers resolve this published runtime
/// binding instead of constructing a local TenantService or silently falling
/// back to the embedded owner when the selected binding is missing.
#[derive(Clone, Copy)]
pub struct TenantReadFactory(
    pub fn(sea_orm::DatabaseConnection) -> std::sync::Arc<dyn TenantReadPort>,
);

pub(crate) fn tenant_read_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn TenantReadPort> {
    std::sync::Arc::new(crate::TenantService::new(db))
}

/// Build the owner-controlled tenant read capabilities used by directly embedded hosts.
pub fn in_process_tenant_storefront_ports(
    db: sea_orm::DatabaseConnection,
) -> (
    std::sync::Arc<dyn TenantReadPort>,
    std::sync::Arc<dyn TenantLocalePolicyPort>,
) {
    let service = std::sync::Arc::new(crate::TenantService::new(db));
    (service.clone(), service)
}

/// Transport-neutral owner boundary for tenant read projections.
#[async_trait]
pub trait TenantReadPort: Send + Sync {
    async fn read_tenant(
        &self,
        context: PortContext,
        request: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError>;

    async fn read_default_active_tenant(
        &self,
        context: PortContext,
    ) -> Result<TenantReadProjection, PortError>;
}

/// One canonical tenant locale-policy entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantLocalePolicyEntry {
    pub locale: TenantLocale,
    pub name: String,
    pub native_name: String,
    pub is_default: bool,
    pub is_enabled: bool,
    pub fallback_locale: Option<TenantLocale>,
}

/// Revisioned tenant-owned locale policy consumed by runtime and translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantLocalePolicyProjection {
    pub tenant_id: Uuid,
    pub revision: i64,
    pub default_locale: TenantLocale,
    pub locales: Vec<TenantLocalePolicyEntry>,
}

/// Atomic replacement command for the locale-policy aggregate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceTenantLocalePolicyRequest {
    pub expected_revision: i64,
    pub locales: Vec<TenantLocalePolicyEntry>,
}

/// Read-only locale policy shared with other modules.
#[async_trait]
pub trait TenantLocalePolicyPort: Send + Sync {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<TenantLocalePolicyProjection, PortError>;
}

#[async_trait]
impl TenantReadPort for crate::TenantService {
    async fn read_tenant(
        &self,
        context: PortContext,
        request: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError> {
        Self::read_tenant_on(self.read_connection(), context, request).await
    }

    async fn read_default_active_tenant(
        &self,
        context: PortContext,
    ) -> Result<TenantReadProjection, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        tracing::debug!("TenantReadPort::read_default_active_tenant");
        let tenant = within_read_deadline(&context, self.first_active_tenant()).await?;

        Ok(TenantReadProjection {
            id: tenant.id,
            name: tenant.name,
            slug: tenant.slug,
            domain: tenant.domain,
            is_active: tenant.is_active,
            default_locale: tenant.default_locale,
            settings: tenant.settings,
        })
    }
}

#[async_trait]
impl TenantLocalePolicyPort for crate::TenantService {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let tenant_id = parse_context_tenant_id(&context)?;
        tracing::debug!(tenant_id = %tenant_id, "TenantLocalePolicyPort::read_locale_policy");
        within_read_deadline(&context, self.read_locale_policy_owned(tenant_id)).await
    }
}

impl crate::TenantService {
    /// Read the same owner projection through a caller-owned connection or
    /// transaction, without opening a second connection or changing its isolation.
    pub async fn read_tenant_on(
        db: &impl sea_orm::ConnectionTrait,
        context: PortContext,
        request: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        validate_tenant_read_request(&request)?;
        tracing::debug!(?request.selector, request.include_inactive, "TenantReadPort::read_tenant");

        let tenant = within_read_deadline(&context, async {
            match request.selector {
                TenantReadSelector::Id(id) => Self::get_tenant_on(db, id).await,
                TenantReadSelector::Slug(slug) => Self::get_tenant_by_slug_on(db, &slug).await,
                TenantReadSelector::Domain(domain) => {
                    Self::get_tenant_by_domain_on(db, &domain).await
                }
            }
        })
        .await?;

        if !request.include_inactive && !tenant.is_active {
            return Err(PortError::new(
                PortErrorKind::NotFound,
                "tenant.inactive",
                "tenant read port hides inactive tenants unless explicitly requested",
                false,
            ));
        }

        Ok(TenantReadProjection {
            id: tenant.id,
            name: tenant.name,
            slug: tenant.slug,
            domain: tenant.domain,
            is_active: tenant.is_active,
            default_locale: tenant.default_locale,
            settings: tenant.settings,
        })
    }

    /// Owner command for the Tenant administration boundary. Module consumers
    /// receive the read-only locale-policy port, never a writer.
    pub async fn replace_locale_policy(
        &self,
        context: PortContext,
        request: ReplaceTenantLocalePolicyRequest,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        context.require_policy(PortCallPolicy::write())?;
        let required = rustok_api::Permission::TENANTS_MANAGE.to_string();
        if context.actor.kind != rustok_api::PortActorKind::User
            || !context.claims.contains(&required)
        {
            return Err(PortError::forbidden(
                "tenant.locale_policy_manage_required",
                "Site language management requires tenant management permission",
            ));
        }
        let tenant_id = parse_context_tenant_id(&context)?;
        let idempotency_key = context
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| {
                PortError::validation(
                    "tenant.locale_policy_idempotency_required",
                    "tenant locale policy writes require an idempotency key",
                )
            })?
            .to_string();

        tracing::debug!(
            tenant_id = %tenant_id,
            idempotency_key = %idempotency_key,
            "TenantLocalePolicyPort::replace_locale_policy"
        );

        self.replace_locale_policy_owned(tenant_id, request, &idempotency_key)
            .await
            .map_err(map_tenant_error)
    }
}

// Read policy validation rejects a missing budget before starting storage work.
async fn within_read_deadline<T>(
    context: &PortContext,
    read: impl std::future::Future<Output = Result<T, crate::TenantError>>,
) -> Result<T, PortError> {
    let budget = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    tokio::time::timeout(budget, read)
        .await
        .map_err(|_| {
            PortError::timeout(
                "port.deadline_exceeded",
                "Tenant read exceeded the caller's deadline budget",
            )
        })?
        .map_err(map_tenant_error)
}

fn parse_context_tenant_id(context: &PortContext) -> Result<Uuid, PortError> {
    let trimmed = context.tenant_id.trim();
    if trimmed.is_empty() {
        return Err(PortError::validation(
            "tenant.context_tenant_id_empty",
            "tenant port context requires a non-empty tenant_id",
        ));
    }
    let parsed = Uuid::parse_str(trimmed).map_err(|_| {
        PortError::validation(
            "tenant.context_tenant_id_invalid",
            "tenant port context requires a valid UUID tenant_id",
        )
    })?;
    if parsed.is_nil() {
        return Err(PortError::validation(
            "tenant.context_tenant_id_nil",
            "tenant port context requires a non-nil tenant_id",
        ));
    }
    Ok(parsed)
}

fn validate_tenant_read_request(request: &TenantReadRequest) -> Result<(), PortError> {
    match &request.selector {
        TenantReadSelector::Id(id) if id.is_nil() => {
            return Err(PortError::new(
                PortErrorKind::Validation,
                "tenant.id_nil",
                "tenant read port requires a non-nil tenant id selector",
                false,
            ));
        }
        TenantReadSelector::Slug(slug) if slug.trim().is_empty() => {
            return Err(PortError::new(
                PortErrorKind::Validation,
                "tenant.slug_empty",
                "tenant read port requires a non-empty slug selector",
                false,
            ));
        }
        TenantReadSelector::Domain(domain) if domain.trim().is_empty() => {
            return Err(PortError::new(
                PortErrorKind::Validation,
                "tenant.domain_empty",
                "tenant read port requires a non-empty domain selector",
                false,
            ));
        }
        _ => {}
    }
    Ok(())
}

fn map_tenant_error(error: crate::TenantError) -> PortError {
    match error {
        crate::TenantError::NotFound => PortError::new(
            PortErrorKind::NotFound,
            "tenant.not_found",
            "tenant read projection was not found",
            false,
        ),
        crate::TenantError::InvalidLocalePolicy(message) => {
            PortError::validation("tenant.locale_policy_invalid", message)
        }
        crate::TenantError::LocalePolicyConflict { expected, actual } => PortError::conflict(
            "tenant.locale_policy_conflict",
            format!("tenant locale policy revision conflict: expected {expected}, actual {actual}"),
        ),
        crate::TenantError::LocalePolicyIdempotencyConflict => PortError::conflict(
            "tenant.locale_policy_idempotency_conflict",
            "tenant locale policy idempotency key was already used for a different request",
        ),
        // A claimed host is a caller-fixable conflict, not a transient outage:
        // reporting it as `Unavailable` would mark it retryable and invite a retry
        // that can never succeed.
        crate::TenantError::ProvisioningDomainMismatch(slug) => PortError::conflict(
            "tenant.provisioning_domain_mismatch",
            format!("tenant slug `{slug}` already exists with a different domain"),
        ),
        crate::TenantError::DomainAlreadyExists(domain) => PortError::conflict(
            "tenant.domain_already_exists",
            format!("tenant domain `{domain}` is already assigned to another tenant"),
        ),
        // The same applies to a claimed slug: it is permanently taken, so a
        // retry with the same input can never succeed.
        crate::TenantError::SlugAlreadyExists(slug) => PortError::conflict(
            "tenant.slug_already_exists",
            format!("tenant slug `{slug}` is already assigned to another tenant"),
        ),
        crate::TenantError::LocalePolicyInvariant(message) => {
            PortError::invariant_violation("tenant.locale_policy_invariant", message)
        }
        crate::TenantError::Validation(message) => {
            PortError::validation("tenant.validation_failed", message)
        }
        other => PortError::new(
            PortErrorKind::Unavailable,
            "tenant.read_failed",
            other.to_string(),
            true,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_context_tenant_id_rejects_empty_invalid_and_nil() {
        let empty_ctx = PortContext::new("   ", PortActor::system(), "en", "c1");
        assert_eq!(
            parse_context_tenant_id(&empty_ctx).unwrap_err().code,
            "tenant.context_tenant_id_empty"
        );

        let invalid_ctx = PortContext::new("not-a-uuid", PortActor::system(), "en", "c1");
        assert_eq!(
            parse_context_tenant_id(&invalid_ctx).unwrap_err().code,
            "tenant.context_tenant_id_invalid"
        );

        let nil_ctx = PortContext::new(Uuid::nil().to_string(), PortActor::system(), "en", "c1");
        assert_eq!(
            parse_context_tenant_id(&nil_ctx).unwrap_err().code,
            "tenant.context_tenant_id_nil"
        );

        let valid_id = Uuid::new_v4();
        let valid_ctx = PortContext::new(valid_id.to_string(), PortActor::system(), "en", "c1");
        assert_eq!(parse_context_tenant_id(&valid_ctx).unwrap(), valid_id);
    }

    #[test]
    fn validate_tenant_read_request_rejects_nil_id_and_empty_selectors() {
        let nil_req = TenantReadRequest {
            selector: TenantReadSelector::Id(Uuid::nil()),
            include_inactive: false,
        };
        assert_eq!(
            validate_tenant_read_request(&nil_req).unwrap_err().code,
            "tenant.id_nil"
        );

        let empty_slug_req = TenantReadRequest {
            selector: TenantReadSelector::Slug("  ".to_string()),
            include_inactive: false,
        };
        assert_eq!(
            validate_tenant_read_request(&empty_slug_req)
                .unwrap_err()
                .code,
            "tenant.slug_empty"
        );

        let empty_domain_req = TenantReadRequest {
            selector: TenantReadSelector::Domain("  ".to_string()),
            include_inactive: false,
        };
        assert_eq!(
            validate_tenant_read_request(&empty_domain_req)
                .unwrap_err()
                .code,
            "tenant.domain_empty"
        );
    }

    #[test]
    fn a_claimed_slug_maps_to_a_non_retryable_conflict() {
        let error = map_tenant_error(crate::TenantError::SlugAlreadyExists("acme".to_string()));
        assert_eq!(error.kind, PortErrorKind::Conflict, "{error:?}");
        assert_eq!(error.code, "tenant.slug_already_exists");
        assert!(!error.retryable, "a claimed slug must not be retryable");
        assert!(
            error.message.contains("acme"),
            "the rejected slug must be identifiable: {}",
            error.message
        );
    }

    #[test]
    fn a_claimed_domain_maps_to_a_non_retryable_conflict() {
        // Both the code and the retryability matter: a hard host collision is
        // caller-fixable, so advertising it as retryable would invite a retry
        // loop that can never succeed.
        let error = map_tenant_error(crate::TenantError::DomainAlreadyExists(
            "admin.example.com".to_string(),
        ));
        assert_eq!(error.kind, PortErrorKind::Conflict, "{error:?}");
        assert_eq!(error.code, "tenant.domain_already_exists");
        assert!(!error.retryable, "a claimed domain must not be retryable");
        assert!(
            error.message.contains("admin.example.com"),
            "the rejected host must be identifiable: {}",
            error.message
        );
    }
}

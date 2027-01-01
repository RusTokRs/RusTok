use async_trait::async_trait;
use uuid::Uuid;

pub use rustok_tenant_ports::*;

/// Embedded reader for hosts that only require workspace metadata.
pub fn tenant_read_port(db: sea_orm::DatabaseConnection) -> std::sync::Arc<dyn TenantReadPort> {
    std::sync::Arc::new(crate::TenantService::new(db))
}

struct RoutingReader(std::sync::Arc<dyn TenantReadPort>);

pub fn job_context_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn rustok_api::JobContextPort> {
    std::sync::Arc::new(RoutingReader(tenant_read_port(db)))
}

pub fn webhook_route_port(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn rustok_api::WebhookRoutePort> {
    std::sync::Arc::new(RoutingReader(tenant_read_port(db)))
}

#[async_trait]
impl rustok_api::JobContextPort for RoutingReader {
    async fn restore(&self, context: PortContext) -> Result<rustok_api::TenantContext, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let expected = parse_context_tenant_id(&context)?;
        let row = self
            .0
            .read_tenant(
                context,
                TenantReadRequest {
                    selector: TenantReadSelector::Id(expected),
                    // Restoring persisted work does not authorize incoming requests.
                    include_inactive: true,
                },
            )
            .await?;
        if row.id != expected {
            return Err(PortError::invariant_violation(
                "job.context_mismatch",
                "Unexpected job context",
            ));
        }
        Ok(rustok_api::TenantContext {
            id: row.id,
            name: row.name,
            slug: row.slug,
            domain: row.domain,
            settings: row.settings,
            default_locale: row.default_locale,
            is_active: row.is_active,
        })
    }
}

#[async_trait]
impl rustok_api::WebhookRoutePort for RoutingReader {
    async fn resolve(&self, context: PortContext, route: &str) -> Result<Option<Uuid>, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let row = self
            .0
            .read_tenant(
                context,
                TenantReadRequest {
                    selector: TenantReadSelector::Slug(route.to_owned()),
                    include_inactive: false,
                },
            )
            .await?;
        Ok(
            (!row.id.is_nil() && row.is_active && row.slug == route.trim().to_lowercase())
                .then_some(row.id),
        )
    }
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

/// Explicit co-located host binding for both portable storefront capabilities.
pub fn in_process_tenant_storefront_binding(
    db: sea_orm::DatabaseConnection,
) -> TenantStorefrontReadBinding {
    let (tenant, locales) = in_process_tenant_storefront_ports(db);
    TenantStorefrontReadBinding::new(tenant, locales)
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

/// A storefront must admit the exact active project before reading its
/// current language revision. Never use the admission row's cached default.
pub fn storefront_languages(
    binding: TenantStorefrontReadBinding,
) -> rustok_api::StorefrontLanguages {
    rustok_api::StorefrontLanguages(std::sync::Arc::new(StorefrontPolicy(binding)))
}

struct StorefrontPolicy(TenantStorefrontReadBinding);

#[async_trait]
impl rustok_api::LocalePolicyPort for StorefrontPolicy {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<rustok_api::LocalePolicy, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let expected = parse_context_tenant_id(&context)?;
        let budget = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
        let read = self.0.tenant.read_tenant(
            context.clone(),
            TenantReadRequest {
                selector: TenantReadSelector::Id(expected),
                include_inactive: false,
            },
        );
        let row = tokio::time::timeout(budget, read).await.map_err(|_| {
            PortError::timeout("port.deadline_exceeded", "Storefront admission timed out")
        })??;
        if row.id != expected {
            return Err(PortError::invariant_violation(
                "tenant.read_identity_mismatch",
                "Unexpected storefront identity",
            ));
        }
        if !row.is_active {
            return Err(PortError::not_found(
                "tenant.inactive",
                "Storefront unavailable",
            ));
        }
        read_languages(
            self.0.locales.as_ref(),
            context,
            expected,
            "tenant.locale_policy_identity_mismatch",
        )
        .await
    }
}

/// Project the host-selected owner into application language settings.
/// An explicitly withheld provider stays unavailable even on an embedded host.
pub fn application_locale_policy_port(
    selected: Option<std::sync::Arc<dyn TenantLocalePolicyPort>>,
) -> std::sync::Arc<dyn rustok_api::LocalePolicyPort> {
    std::sync::Arc::new(ApplicationLocalePolicies(selected))
}

struct ApplicationLocalePolicies(Option<std::sync::Arc<dyn TenantLocalePolicyPort>>);

#[async_trait]
impl rustok_api::LocalePolicyPort for ApplicationLocalePolicies {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<rustok_api::LocalePolicy, PortError> {
        context.require_policy(PortCallPolicy::read())?;
        let expected = parse_context_tenant_id(&context)?;
        let provider = self.0.as_ref().ok_or_else(|| {
            PortError::unavailable("locale.policy_unavailable", "Language settings unavailable")
        })?;
        read_languages(
            provider.as_ref(),
            context,
            expected,
            "locale.policy_scope_mismatch",
        )
        .await
    }
}

async fn read_languages(
    provider: &dyn TenantLocalePolicyPort,
    context: PortContext,
    expected: Uuid,
    mismatch_code: &'static str,
) -> Result<rustok_api::LocalePolicy, PortError> {
    let budget = std::time::Duration::from_millis(context.deadline_ms.unwrap_or_default());
    let policy = tokio::time::timeout(budget, provider.read_locale_policy(context))
        .await
        .map_err(|_| {
            PortError::timeout("port.deadline_exceeded", "Language settings timed out")
        })??;
    if policy.tenant_id != expected {
        return Err(PortError::invariant_violation(
            mismatch_code,
            "Language settings returned for another project",
        ));
    }
    Ok(rustok_api::LocalePolicy {
        revision: policy.revision,
        default_locale: policy.default_locale,
        locales: policy.locales,
    })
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

struct NativeTenantLocalePolicy;
pub fn in_process_tenant_locale_policy_transaction_port()
-> SharedTenantLocalePolicyTransactionPort<sea_orm::DatabaseTransaction> {
    std::sync::Arc::new(NativeTenantLocalePolicy)
}
#[async_trait]
impl TenantLocalePolicyTransactionPort<sea_orm::DatabaseTransaction> for NativeTenantLocalePolicy {
    async fn read_on(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        crate::TenantService::read_locale_policy_on(tx, tenant_id)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "Tenant locale transaction projection unavailable");
                PortError::unavailable(
                    "tenant.locale_policy_unavailable",
                    "Tenant locale policy unavailable",
                )
            })
    }

    async fn read_for_authoring_on(
        &self,
        tx: &sea_orm::DatabaseTransaction,
        tenant_id: Uuid,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        crate::TenantService::read_locale_policy_for_authoring_on(tx, tenant_id)
            .await
            .map_err(map_tenant_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SelectedReader {
        id: Uuid,
        active: bool,
        request: TenantReadRequest,
    }

    #[async_trait]
    impl TenantReadPort for SelectedReader {
        async fn read_tenant(
            &self,
            context: PortContext,
            request: TenantReadRequest,
        ) -> Result<TenantReadProjection, PortError> {
            context.require_policy(PortCallPolicy::read())?;
            assert_eq!(request, self.request);
            Ok(TenantReadProjection {
                id: self.id,
                name: "Example".into(),
                slug: "example".into(),
                is_active: self.active,
                domain: None,
                default_locale: "en".into(),
                settings: serde_json::json!({}),
            })
        }

        async fn read_default_active_tenant(
            &self,
            _: PortContext,
        ) -> Result<TenantReadProjection, PortError> {
            panic!("Explicit selections must never fall back to the first project")
        }
    }

    #[tokio::test]
    async fn webhook_requires_exact_active_route_while_jobs_can_restore_inactive_projects() {
        use rustok_api::{JobContextPort, WebhookRoutePort};
        let id = Uuid::new_v4();
        let context = || {
            PortContext::new(id.to_string(), PortActor::system(), "en", "route")
                .with_deadline(std::time::Duration::from_secs(1))
        };
        for (route, active, response, expected) in [
            ("Example", true, id, Some(id)),
            ("other", true, id, None),
            ("Example", false, id, None),
            ("Example", true, Uuid::nil(), None),
        ] {
            let reader = RoutingReader(std::sync::Arc::new(SelectedReader {
                id: response,
                active,
                request: TenantReadRequest {
                    selector: TenantReadSelector::Slug(route.into()),
                    include_inactive: false,
                },
            }));
            assert_eq!(reader.resolve(context(), route).await.unwrap(), expected);
        }
        for response in [id, Uuid::new_v4()] {
            let reader = RoutingReader(std::sync::Arc::new(SelectedReader {
                id: response,
                active: false,
                request: TenantReadRequest {
                    selector: TenantReadSelector::Id(id),
                    include_inactive: true,
                },
            }));
            let restored = reader.restore(context()).await;
            if response == id {
                assert!(!restored.unwrap().is_active);
            } else {
                assert_eq!(
                    restored.unwrap_err().kind,
                    PortErrorKind::InvariantViolation
                );
            }
        }
    }

    #[tokio::test]
    async fn storefront_requires_active_identity_and_the_current_policy_for_that_identity() {
        struct Languages(Uuid);
        #[async_trait]
        impl TenantLocalePolicyPort for Languages {
            async fn read_locale_policy(
                &self,
                _: PortContext,
            ) -> Result<TenantLocalePolicyProjection, PortError> {
                Ok(TenantLocalePolicyProjection {
                    tenant_id: self.0,
                    revision: 0,
                    default_locale: TenantLocale::new("fr").unwrap(),
                    locales: vec![],
                })
            }
        }
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        for (response, active, policy, error) in [
            (other, true, id, Some("tenant.read_identity_mismatch")),
            (id, false, id, Some("tenant.inactive")),
            (
                id,
                true,
                other,
                Some("tenant.locale_policy_identity_mismatch"),
            ),
            (id, true, id, None),
        ] {
            let admission = std::sync::Arc::new(SelectedReader {
                id: response,
                active,
                request: TenantReadRequest {
                    selector: TenantReadSelector::Id(id),
                    include_inactive: false,
                },
            });
            let provider = storefront_languages(TenantStorefrontReadBinding::new(
                admission,
                std::sync::Arc::new(Languages(policy)),
            ));
            let context = PortContext::new(id.to_string(), PortActor::system(), "en", "store")
                .with_deadline(std::time::Duration::from_secs(1));
            let result = provider.0.read_locale_policy(context).await;
            if let Some(code) = error {
                assert_eq!(result.unwrap_err().code, code);
            } else {
                assert_eq!(result.unwrap().default_locale.as_str(), "fr");
            }
        }
    }

    #[tokio::test]
    async fn application_languages_require_the_selected_project_and_provider() {
        struct Selected(Uuid);

        #[async_trait]
        impl TenantLocalePolicyPort for Selected {
            async fn read_locale_policy(
                &self,
                context: PortContext,
            ) -> Result<TenantLocalePolicyProjection, PortError> {
                assert_eq!(context.correlation_id, "language-read");
                Ok(TenantLocalePolicyProjection {
                    tenant_id: self.0,
                    revision: 7,
                    default_locale: TenantLocale::new("en").unwrap(),
                    locales: vec![],
                })
            }
        }

        let id = Uuid::new_v4();
        let context = |id: Uuid| {
            PortContext::new(id.to_string(), PortActor::system(), "en", "language-read")
                .with_deadline(std::time::Duration::from_secs(1))
        };
        let port = application_locale_policy_port(Some(std::sync::Arc::new(Selected(id))));
        let policy = port.read_locale_policy(context(id)).await.unwrap();
        assert_eq!(policy.revision, 7);
        assert_eq!(policy.default_locale.as_str(), "en");
        assert_eq!(
            port.read_locale_policy(context(Uuid::new_v4()))
                .await
                .unwrap_err()
                .code,
            "locale.policy_scope_mismatch"
        );
        assert_eq!(
            application_locale_policy_port(None)
                .read_locale_policy(context(id))
                .await
                .unwrap_err()
                .kind,
            PortErrorKind::Unavailable
        );
    }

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

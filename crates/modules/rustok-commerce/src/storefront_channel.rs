use std::{sync::Arc, time::Duration};

use rustok_api::{
    HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind, RequestContext,
    module_policy::SharedModuleEffectivePolicyReader,
};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, ChannelSelection,
    normalize_channel_selection_slug,
};
use rustok_inventory::{
    is_metadata_visible_for_public_channel as inventory_metadata_visible_for_public_channel,
    normalize_public_channel_slug as inventory_normalize_public_channel_slug,
};
#[cfg(test)]
use sea_orm::DatabaseConnection;
use uuid::Uuid;

type ActiveChannelRead = Arc<dyn ActiveChannelSelectionPort>;

/// An explicit missing selection must not revive a legacy bare provider.
pub(crate) fn selected_channel_admission_from_host(
    host: &HostRuntimeContext,
) -> Option<ActiveChannelRead> {
    host.shared_get::<Option<ActiveChannelRead>>()
        .unwrap_or_else(|| host.shared_get::<ActiveChannelRead>())
}

/// Public reads use the exact live Channel identity selected by the host.
pub(crate) async fn public_channel_identity_available(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    let provider = host.and_then(selected_channel_admission_from_host);
    public_channel_identity_available_with_port(provider.as_deref(), tenant_id, request).await
}

pub(crate) async fn public_channel_identity_available_with_port(
    provider: Option<&dyn ActiveChannelSelectionPort>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<bool, PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Ok(false);
    }
    let (id, slug) = match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => return Ok(true),
        (Some(id), Some(slug))
            if !id.is_nil()
                && normalize_channel_selection_slug(slug)
                    .is_ok_and(|canonical| canonical == slug) =>
        {
            (id, slug)
        }
        _ => return Ok(false),
    };
    let provider = provider.ok_or_else(|| {
        PortError::unavailable(
            "commerce.channel_provider_unavailable",
            "Storefront channel availability is temporarily unavailable",
        )
    })?;
    let deadline = Duration::from_secs(2);
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce"),
        request.locale.as_str(),
        request.correlation_id.as_str(),
    )
    .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
    .with_deadline(deadline);
    let result = tokio::time::timeout(
        deadline,
        provider.resolve_active_selection(
            context,
            ChannelSelection::IdAndSlug {
                id,
                slug: slug.into(),
            },
        ),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "commerce.channel_timeout",
            "Storefront channel verification exceeded its deadline",
        )
    })?;
    match result {
        Ok(identity)
            if identity.tenant_id == tenant_id && identity.id == id && identity.slug == slug =>
        {
            Ok(true)
        }
        Ok(_) => Err(PortError::invariant_violation(
            "commerce.channel_projection_invalid",
            "Channel owner returned a different identity",
        )),
        Err(error)
            if matches!(
                error.kind,
                PortErrorKind::NotFound | PortErrorKind::Validation
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

pub(crate) fn normalize_public_channel_slug(value: Option<&str>) -> Option<String> {
    inventory_normalize_public_channel_slug(value)
}

pub(crate) fn is_metadata_visible_for_public_channel(
    metadata: &serde_json::Value,
    public_channel_slug: Option<&str>,
) -> bool {
    inventory_metadata_visible_for_public_channel(metadata, public_channel_slug)
}

pub(crate) fn public_channel_slug_from_request(request_context: &RequestContext) -> Option<String> {
    normalize_public_channel_slug(request_context.channel_slug.as_deref())
}

/// Buyer admission uses the trusted request identity and the host's Channel ports.
/// A scoped request cannot fall back to an embedded SQL service or unscoped admission.
pub async fn admit_storefront_buyer_request(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<(), PortError> {
    admit_buyer_modules(host, tenant_id, request, &["commerce"]).await
}

/// Cart admission uses one effective platform/tenant policy observation for
/// both owners. Channel only verifies the frontend identity.
pub async fn admit_storefront_cart_request(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<(), PortError> {
    admit_buyer_modules(host, tenant_id, request, &["commerce", "cart"]).await
}

async fn admit_buyer_modules(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
    modules: &[&str],
) -> Result<(), PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Err(PortError::forbidden(
            "commerce.cart_tenant_mismatch",
            "Storefront request scope was refused",
        ));
    }
    require_buyer_tenant_modules(host, tenant_id, modules).await?;
    require_buyer_channel_identity(host, tenant_id, request).await
}

async fn require_buyer_channel_identity(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<(), PortError> {
    match public_channel_identity_available(host, tenant_id, request).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(buyer_channel_mismatch()),
        Err(error) if error.code == "commerce.channel_projection_invalid" => {
            Err(buyer_channel_mismatch())
        }
        Err(_) => Err(buyer_channel_unavailable()),
    }
}

fn buyer_channel_mismatch() -> PortError {
    PortError::forbidden(
        "commerce.cart_channel_mismatch",
        "Storefront channel scope was refused",
    )
}

fn buyer_channel_unavailable() -> PortError {
    PortError::unavailable(
        "commerce.cart_channel_state_unavailable",
        "Storefront channel availability could not be established",
    )
}

fn buyer_module_disabled() -> PortError {
    PortError::forbidden(
        "commerce.cart_module_disabled",
        "The module is not available in this storefront scope",
    )
}

async fn require_buyer_tenant_modules(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    modules: &[&str],
) -> Result<(), PortError> {
    let unavailable = || {
        PortError::unavailable(
            "commerce.cart_module_state_unavailable",
            "Storefront availability could not be established",
        )
    };
    let reader = host
        .and_then(|host| host.shared_get::<SharedModuleEffectivePolicyReader>())
        .ok_or_else(unavailable)?;
    let policy = tokio::time::timeout(Duration::from_secs(2), reader.0.resolve(tenant_id))
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())?;
    if !modules.iter().all(|slug| {
        policy
            .decisions
            .iter()
            .any(|decision| decision.module_slug == *slug && decision.enabled)
    }) {
        return Err(buyer_module_disabled());
    }
    Ok(())
}

/// Resolve saved Cart selectors, never the current page or a default channel. The pair is
/// read-only: immutable Cart/checkpoint payloads keep their original representation.
/// A timeout bounds waiting; it does not certify cancellation of the underlying DB query.
#[cfg(test)]
pub(crate) async fn resolve_cart_channel(
    db: &DatabaseConnection,
    context: &PortContext,
    cart: &rustok_cart::CartResponse,
) -> Result<Option<String>, PortError> {
    let owner = rustok_channel::ports::in_process_active_selection_port(db.clone());
    resolve_cart_channel_with_port(Some(owner.as_ref()), context, cart).await
}

pub(crate) async fn resolve_cart_channel_with_port(
    owner: Option<&dyn ActiveChannelSelectionPort>,
    context: &PortContext,
    cart: &rustok_cart::CartResponse,
) -> Result<Option<String>, PortError> {
    context.require_policy(rustok_api::PortCallPolicy::read())?;
    if cart.id.is_nil()
        || cart.tenant_id.is_nil()
        || Uuid::parse_str(context.tenant_id.trim()).ok() != Some(cart.tenant_id)
    {
        return Err(PortError::validation(
            "commerce.checkout_cart_scope_invalid",
            "Cart identity does not match the checkout scope; inspect the cart before retrying",
        ));
    }
    resolve_saved_checkout_channel_with_port(
        owner,
        context,
        cart.channel_id,
        cart.channel_slug.as_deref(),
    )
    .await
}

/// Verify the saved frontend identity without borrowing a page/default
/// channel. Commerce/Cart tenant-module admission is performed independently
/// by the owning request/lifecycle boundary, not by Channel.
pub(crate) async fn resolve_saved_checkout_channel_with_port(
    owner: Option<&dyn ActiveChannelSelectionPort>,
    context: &PortContext,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> Result<Option<String>, PortError> {
    use rustok_channel_ports::normalize_channel_selection_slug;

    context.require_read_semantics()?;
    let tenant = Uuid::parse_str(&context.tenant_id).map_err(|_| {
        PortError::validation(
            "channel.tenant_id_invalid",
            "Channel read port requires a UUID tenant_id in context",
        )
    })?;
    if tenant.is_nil() {
        return Err(PortError::validation(
            "channel.tenant_id_nil",
            "Channel read port requires a non-nil UUID tenant_id in context",
        ));
    }
    if channel_id.is_some_and(|id| id.is_nil()) {
        return Err(PortError::validation(
            "channel.selector_invalid",
            "Channel selection requires non-nil identities",
        ));
    }
    let slug = channel_slug
        .map(normalize_channel_selection_slug)
        .transpose()?;
    let selector = match (channel_id, slug.as_ref()) {
        (Some(id), Some(slug)) => ChannelSelection::IdAndSlug {
            id,
            slug: slug.clone(),
        },
        (Some(id), None) => ChannelSelection::Id(id),
        (None, Some(slug)) => ChannelSelection::Slug(slug.clone()),
        (None, None) => return Ok(None),
    };
    let owner = owner.ok_or_else(|| {
        PortError::unavailable(
            "commerce.checkout_channel_provider_unavailable",
            "Saved checkout channel verification is temporarily unavailable",
        )
    })?;
    let mut read_context = context.clone().with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM);
    read_context.actor = PortActor::service("commerce");
    read_context.channel = channel_slug.map(str::to_owned);
    let deadline = Duration::from_millis(context.deadline_ms.unwrap_or(2000).min(2000));
    let identity = tokio::time::timeout(
        deadline,
        owner.resolve_active_selection(read_context.with_deadline(deadline), selector),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "commerce.checkout_channel_timeout",
            "Cart channel verification exceeded its deadline",
        )
    })??;
    if identity.tenant_id != tenant
        || identity.id.is_nil()
        || channel_id.is_some_and(|expected| identity.id != expected)
        || slug
            .as_ref()
            .is_some_and(|expected| &identity.slug != expected)
        || !normalize_channel_selection_slug(&identity.slug)
            .is_ok_and(|canonical| canonical == identity.slug)
    {
        return Err(PortError::invariant_violation(
            "commerce.checkout_channel_projection_invalid",
            "Channel owner returned a different or invalid saved identity",
        ));
    }
    Ok(Some(identity.slug))
}

#[cfg(test)]
mod tests {
    use rustok_inventory::{
        extract_allowed_channel_slugs, is_allowlist_visible_for_public_channel,
        is_metadata_visible_for_public_channel, normalize_public_channel_slug,
    };

    struct BuyerFixturePolicy(sea_orm::DatabaseConnection);

    #[async_trait::async_trait]
    impl rustok_api::module_policy::ModuleEffectivePolicyReader for BuyerFixturePolicy {
        async fn resolve(
            &self,
            tenant_id: uuid::Uuid,
        ) -> Result<
            rustok_api::ModuleEffectivePolicyView,
            rustok_api::module_policy::ModuleEffectivePolicyReaderError,
        > {
            let mut decisions = Vec::new();
            for slug in ["commerce", "cart"] {
                let enabled = rustok_api::is_tenant_module_enabled(&self.0, tenant_id, slug)
                    .await
                    .map_err(|_| {
                        rustok_api::module_policy::ModuleEffectivePolicyReaderError::Unavailable
                    })?;
                decisions.push(rustok_api::ModuleEffectivePolicyDecisionView {
                    module_slug: slug.into(),
                    enabled,
                    selection_source:
                        rustok_api::ModuleEffectivePolicySelectionSource::ManifestDefault,
                    denial_reasons: if enabled {
                        vec![]
                    } else {
                        vec![rustok_api::ModuleEffectivePolicyDenialReasonView::TenantDisabled]
                    },
                    policy_revision: "fixture".into(),
                });
            }
            Ok(rustok_api::ModuleEffectivePolicyView {
                policy_revision: "fixture".into(),
                decisions,
            })
        }
    }

    #[tokio::test]
    async fn buyer_uses_only_the_effective_owner_policy_without_override_tables() {
        use rustok_api::{
            HostRuntimeContext, ModuleEffectivePolicyDecisionView,
            ModuleEffectivePolicySelectionSource, ModuleEffectivePolicyView, RequestContext,
            module_policy::{
                ModuleEffectivePolicyReader, ModuleEffectivePolicyReaderError,
                SharedModuleEffectivePolicyReader,
            },
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use uuid::Uuid;
        struct EffectiveDefaults(AtomicUsize, Uuid);
        #[async_trait::async_trait]
        impl ModuleEffectivePolicyReader for EffectiveDefaults {
            async fn resolve(
                &self,
                tenant: Uuid,
            ) -> Result<ModuleEffectivePolicyView, ModuleEffectivePolicyReaderError> {
                assert_eq!(tenant, self.1);
                self.0.fetch_add(1, Ordering::Relaxed);
                Ok(ModuleEffectivePolicyView {
                    policy_revision: "fixture".into(),
                    decisions: ["commerce", "cart"]
                        .into_iter()
                        .map(|slug| ModuleEffectivePolicyDecisionView {
                            module_slug: slug.into(),
                            enabled: true,
                            selection_source: ModuleEffectivePolicySelectionSource::ManifestDefault,
                            denial_reasons: vec![],
                            policy_revision: "fixture".into(),
                        })
                        .collect(),
                })
            }
        }
        let tenant = Uuid::new_v4();
        let reader = Arc::new(EffectiveDefaults(AtomicUsize::new(0), tenant));
        let host = HostRuntimeContext::new(sea_orm::DatabaseConnection::default())
            .with_shared_value(SharedModuleEffectivePolicyReader(reader.clone()));
        let request = RequestContext {
            tenant_id: tenant,
            user_id: None,
            channel_id: None,
            channel_slug: None,
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "effective-defaults".into(),
        };
        super::admit_storefront_cart_request(Some(&host), tenant, &request)
            .await
            .unwrap();
        assert_eq!(
            reader.0.load(Ordering::Relaxed),
            1,
            "Commerce and Cart use one owner policy snapshot"
        );
    }

    #[tokio::test]
    async fn absent_stored_channel_provider_only_allows_unscoped_checkout() {
        let tenant = uuid::Uuid::new_v4();
        let context = rustok_api::PortContext::new(
            tenant.to_string(),
            rustok_api::PortActor::service("checkout-test"),
            "en",
            "saved-checkout-channel",
        )
        .with_deadline(std::time::Duration::from_secs(2));
        let error = super::resolve_saved_checkout_channel_with_port(
            None,
            &context,
            Some(uuid::Uuid::new_v4()),
            Some("saved"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "commerce.checkout_channel_provider_unavailable");
        assert!(error.retryable);
        assert_eq!(
            super::resolve_saved_checkout_channel_with_port(None, &context, None, None)
                .await
                .unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn buyer_admission_checks_both_owners_and_the_selected_channel() {
        use rustok_api::RequestContext;
        use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
        use uuid::Uuid;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT, module_slug TEXT, enabled BOOLEAN)",
        )
        .await
        .unwrap();
        db.execute_unprepared("CREATE TABLE channels (id TEXT PRIMARY KEY, tenant_id TEXT, slug TEXT, is_active BOOLEAN, is_default BOOLEAN, settings TEXT, created_at TEXT, updated_at TEXT)")
            .await.unwrap();
        db.execute_unprepared("CREATE TABLE channel_translations (tenant_id TEXT, channel_id TEXT, locale TEXT, name TEXT)")
            .await.unwrap();
        let host = rustok_api::HostRuntimeContext::new(db.clone())
            .with_shared_value(
                rustok_api::module_policy::SharedModuleEffectivePolicyReader(std::sync::Arc::new(
                    BuyerFixturePolicy(db.clone()),
                )),
            )
            .with_shared_value(rustok_channel::ports::in_process_active_selection_port(
                db.clone(),
            ));
        let tenant = Uuid::new_v4();
        let channel = Uuid::new_v4();
        for slug in ["commerce", "cart"] {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES (?, ?, 1)",
                vec![tenant.into(), slug.into()],
            ))
            .await
            .unwrap();
        }
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO channels VALUES (?, ?, 'web', 1, 0, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            vec![channel.into(), tenant.into()],
        )).await.unwrap();
        let mut request = RequestContext {
            tenant_id: tenant,
            user_id: None,
            channel_id: Some(channel),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "admission-test".into(),
        };
        let unavailable = host
            .clone()
            .with_shared_value::<Option<super::ActiveChannelRead>>(None);
        let error = super::admit_storefront_cart_request(Some(&unavailable), tenant, &request)
            .await
            .unwrap_err();
        assert_eq!(error.code, "commerce.cart_channel_state_unavailable");
        assert!(error.retryable);
        assert!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .is_ok()
        );
        let missing = super::admit_storefront_buyer_request(None, tenant, &request)
            .await
            .unwrap_err();
        assert_eq!(missing.code, "commerce.cart_module_state_unavailable");
        request.channel_slug = Some("WEB".into());
        assert_eq!(
            super::admit_storefront_buyer_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_slug = Some("other".into());
        assert_eq!(
            super::admit_storefront_buyer_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        assert_eq!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_id = None;
        assert_eq!(
            super::admit_storefront_buyer_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        assert_eq!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_id = Some(channel);
        request.channel_slug = Some("web".into());
        assert!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .is_ok()
        );
        request.channel_id = None;
        request.channel_slug = None;
        assert!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .is_ok()
        );
        db.execute_unprepared("UPDATE tenant_modules SET enabled = 0 WHERE module_slug = 'cart'")
            .await
            .unwrap();
        assert_eq!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_module_disabled"
        );
        // Product catalog admission remains Commerce-only when Cart is disabled.
        assert!(
            super::admit_storefront_buyer_request(Some(&host), tenant, &request)
                .await
                .is_ok()
        );
        db.execute_unprepared("UPDATE tenant_modules SET enabled = 1 WHERE module_slug = 'cart'")
            .await
            .unwrap();
        db.execute_unprepared(
            "UPDATE tenant_modules SET enabled = 0 WHERE module_slug = 'commerce'",
        )
        .await
        .unwrap();
        assert_eq!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_module_disabled"
        );
        db.execute_unprepared(
            "UPDATE tenant_modules SET enabled = 1 WHERE module_slug = 'commerce'",
        )
        .await
        .unwrap();
        request.channel_id = Some(channel);
        request.channel_slug = Some("web".into());
        db.execute_unprepared(
            "UPDATE channels SET tenant_id = '00000000-0000-0000-0000-000000000002'",
        )
        .await
        .unwrap();
        assert_eq!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_id = None;
        request.channel_slug = None;
        request.tenant_id = Uuid::new_v4();
        assert_eq!(
            super::admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_tenant_mismatch"
        );
    }

    #[tokio::test]
    async fn buyer_channel_admission_uses_selected_ports_without_channel_tables() {
        use super::*;
        use rustok_channel_ports::ActiveChannelSelection;
        use sea_orm::{ConnectionTrait, DbBackend, Statement};

        struct ChannelOwner {
            identity: ActiveChannelSelection,
            calls: std::sync::Mutex<Vec<String>>,
        }
        #[async_trait::async_trait]
        impl ActiveChannelSelectionPort for ChannelOwner {
            async fn resolve_active_selection(
                &self,
                context: PortContext,
                selector: ChannelSelection,
            ) -> Result<ActiveChannelSelection, PortError> {
                assert_eq!(context.tenant_id, self.identity.tenant_id.to_string());
                assert!(matches!(selector, ChannelSelection::IdAndSlug { .. }));
                self.calls.lock().unwrap().push("identity".into());
                Ok(self.identity.clone())
            }
        }
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (allowed BOOLEAN NOT NULL DEFAULT TRUE, tenant_id TEXT, module_slug TEXT, enabled BOOLEAN)",
        )
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        for slug in ["commerce", "cart"] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenant_modules (tenant_id, module_slug, enabled) VALUES (?, ?, 1)",
                [tenant.into(), slug.into()],
            ))
            .await
            .unwrap();
        }
        let id = Uuid::new_v4();
        let owner = Arc::new(ChannelOwner {
            identity: ActiveChannelSelection {
                tenant_id: tenant,
                id,
                slug: "web".into(),
            },
            calls: Default::default(),
        });
        let selection: Arc<dyn ActiveChannelSelectionPort> = owner.clone();
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(selection)
            .with_shared_value(SharedModuleEffectivePolicyReader(Arc::new(
                BuyerFixturePolicy(db.clone()),
            )));
        let mut request = RequestContext {
            tenant_id: tenant,
            user_id: None,
            channel_id: Some(id),
            channel_slug: Some("web".into()),
            channel_resolution_source: None,
            locale: "en".into(),
            correlation_id: "buyer-ports".into(),
        };
        admit_storefront_buyer_request(Some(&host), tenant, &request)
            .await
            .unwrap();
        admit_storefront_cart_request(Some(&host), tenant, &request)
            .await
            .unwrap();
        db.execute_unprepared("UPDATE tenant_modules SET enabled = 0 WHERE module_slug = 'cart'")
            .await
            .unwrap();
        assert_eq!(
            admit_storefront_cart_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_module_disabled",
        );
        request.channel_id = Some(Uuid::new_v4());
        assert_eq!(
            admit_storefront_buyer_request(Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch",
        );
        assert_eq!(
            *owner.calls.lock().unwrap(),
            ["identity", "identity", "identity"]
        );
    }

    #[tokio::test]
    async fn foreign_saved_cart_refuses_before_channel_owner_io() {
        let (mut cart, _) = crate::services::checkout_catalog::tests::fixture();
        cart.channel_id = Some(uuid::Uuid::from_u128(100));
        let context = rustok_api::PortContext::new(
            uuid::Uuid::from_u128(200).to_string(),
            rustok_api::PortActor::service("checkout-scope-test"),
            "en-GB",
            "checkout-scope-test",
        )
        .with_deadline(std::time::Duration::from_secs(2));
        // No Channel schema: reaching the owner lookup would be a storage failure, not this
        // exact admission refusal. The test must not rely on a seeded default channel.
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let error = super::resolve_cart_channel(&db, &context, &cart)
            .await
            .unwrap_err();
        assert_eq!(error.code, "commerce.checkout_cart_scope_invalid");
    }

    #[tokio::test]
    async fn saved_checkout_channel_refuses_inactive_retired_and_replaced_identity() {
        use rustok_channel::entities::channel;
        use sea_orm::{ConnectionTrait, DatabaseBackend, Schema, Statement};
        use uuid::Uuid;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let backend = DatabaseBackend::Sqlite;
        let schema = Schema::new(backend);
        db.execute_raw(backend.build(&schema.create_table_from_entity(channel::Entity)))
            .await
            .unwrap();
        let (mut cart, _) = crate::services::checkout_catalog::tests::fixture();
        let channel = Uuid::new_v4();
        cart.channel_id = Some(channel);
        cart.channel_slug = Some("web".into());
        let context = rustok_api::PortContext::new(
            cart.tenant_id.to_string(),
            rustok_api::PortActor::system(),
            "en",
            "checkout-channel-test",
        )
        .with_channel("different-page")
        .with_deadline(std::time::Duration::from_secs(2));
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO channels (id, tenant_id, slug, is_active, is_default, settings, created_at, updated_at)
             VALUES (?, ?, 'web', 1, 0, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [channel.into(), cart.tenant_id.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            super::resolve_cart_channel(&db, &context, &cart)
                .await
                .unwrap()
                .as_deref(),
            Some("web")
        );

        let owner = rustok_channel::ports::in_process_active_selection_port(db.clone());
        for (id, slug) in [
            (Some(channel), None),
            (None, Some("web")),
            (Some(channel), Some(" WEB ")),
        ] {
            assert_eq!(
                super::resolve_saved_checkout_channel_with_port(
                    Some(owner.as_ref()),
                    &context,
                    id,
                    slug
                )
                .await
                .unwrap()
                .as_deref(),
                Some("web")
            );
        }
        assert_eq!(
            super::resolve_saved_checkout_channel_with_port(
                Some(owner.as_ref()),
                &context,
                Some(channel),
                Some("other")
            )
            .await
            .unwrap_err()
            .code,
            "channel.selector_mismatch",
        );

        let foreign_context = rustok_api::PortContext::new(
            Uuid::new_v4().to_string(),
            rustok_api::PortActor::service("commerce"),
            "en",
            "foreign",
        )
        .with_deadline(std::time::Duration::from_secs(2));
        assert_eq!(
            super::resolve_saved_checkout_channel_with_port(
                Some(owner.as_ref()),
                &foreign_context,
                Some(channel),
                None
            )
            .await
            .unwrap_err()
            .code,
            "channel.not_found",
        );
        let port = rustok_channel::ports::in_process_active_selection_port(db.clone());
        assert_eq!(
            port.resolve_active_selection(
                foreign_context,
                rustok_channel_ports::ChannelSelection::Id(channel),
            )
            .await
            .unwrap_err()
            .kind,
            rustok_api::PortErrorKind::Forbidden,
        );

        db.execute_unprepared("UPDATE channels SET is_active = 0")
            .await
            .unwrap();
        assert_eq!(
            super::resolve_cart_channel(&db, &context, &cart)
                .await
                .unwrap_err()
                .code,
            "channel.not_found"
        );
        db.execute_unprepared("DELETE FROM channels").await.unwrap();
        assert_eq!(
            super::resolve_cart_channel(&db, &context, &cart)
                .await
                .unwrap_err()
                .code,
            "channel.not_found"
        );
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "INSERT INTO channels (id, tenant_id, slug, is_active, is_default, settings, created_at, updated_at)
             VALUES (?, ?, 'web', 1, 0, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [Uuid::new_v4().into(), cart.tenant_id.into()],
        ))
        .await
        .unwrap();
        assert_eq!(
            super::resolve_cart_channel(&db, &context, &cart)
                .await
                .unwrap_err()
                .code,
            "channel.not_found"
        );
        assert_eq!(
            super::resolve_saved_checkout_channel_with_port(
                Some(owner.as_ref()),
                &context,
                None,
                None
            )
            .await
            .unwrap(),
            None
        );
    }

    #[test]
    fn normalize_public_channel_slug_trims_and_lowercases() {
        assert_eq!(
            normalize_public_channel_slug(Some(" Web-Store ")).as_deref(),
            Some("web-store")
        );
        assert_eq!(normalize_public_channel_slug(Some("   ")), None);
        assert_eq!(normalize_public_channel_slug(None), None);
    }

    #[test]
    fn extract_allowed_channel_slugs_normalizes_and_deduplicates() {
        let metadata = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": [" Web ", "mobile", "web", "", null]
            }
        });

        assert_eq!(
            extract_allowed_channel_slugs(&metadata),
            vec!["mobile".to_string(), "web".to_string()]
        );
    }

    #[test]
    fn allowlist_visibility_requires_matching_public_channel() {
        let allowlist = vec!["web".to_string()];

        assert!(is_allowlist_visible_for_public_channel(
            &allowlist,
            Some("web")
        ));
        assert!(!is_allowlist_visible_for_public_channel(
            &allowlist,
            Some("mobile")
        ));
        assert!(!is_allowlist_visible_for_public_channel(&allowlist, None));
    }

    #[test]
    fn metadata_visibility_defaults_to_public_when_no_allowlist_exists() {
        let unrestricted = serde_json::json!({});
        let restricted = serde_json::json!({
            "channel_visibility": {
                "allowed_channel_slugs": ["web"]
            }
        });

        assert!(is_metadata_visible_for_public_channel(&unrestricted, None));
        assert!(is_metadata_visible_for_public_channel(
            &restricted,
            Some("web")
        ));
        assert!(!is_metadata_visible_for_public_channel(
            &restricted,
            Some("mobile")
        ));
    }
}

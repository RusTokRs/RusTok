use std::{sync::Arc, time::Duration};

use rustok_api::{HostRuntimeContext, PortActor, PortContext, PortError, PortErrorKind, RequestContext};
use rustok_channel::{ChannelService, error::ChannelError};
use rustok_channel_ports::{
    ActiveChannelSelectionPort, CHANNEL_ACTIVE_SELECTION_CLAIM, CHANNEL_PUBLIC_MODULE_READ_CLAIM,
    ChannelPublicModuleReadPort, ChannelPublicModuleSelector, ChannelSelection, ReadChannelPublicModule,
};
use rustok_inventory::{
    is_metadata_visible_for_public_channel as inventory_metadata_visible_for_public_channel,
    normalize_public_channel_slug as inventory_normalize_public_channel_slug,
};
use sea_orm::DatabaseConnection;
use uuid::Uuid;

/// Public reads use the exact live Channel identity selected by the host.
pub(crate) async fn public_channel_modules_available(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
    modules: &[&str],
) -> Result<bool, PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Ok(false);
    }
    let channel = match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => return Ok(true),
        (Some(id), Some(slug)) if !id.is_nil() && !slug.trim().is_empty() => {
            ChannelPublicModuleSelector::IdAndSlug {
                id,
                slug: slug.to_owned(),
            }
        }
        _ => return Ok(false),
    };
    let provider = host
        .and_then(|host| host.shared_get::<Arc<dyn ChannelPublicModuleReadPort>>())
        .ok_or_else(|| {
            PortError::unavailable(
                "commerce.channel_provider_unavailable",
                "Storefront channel availability is temporarily unavailable",
            )
        })?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce"),
        request.locale.as_str(),
        request.correlation_id.as_str(),
    )
    .with_claim(CHANNEL_PUBLIC_MODULE_READ_CLAIM)
    .with_deadline(Duration::from_secs(2));
    for &module in modules {
        let enabled = provider
            .is_public_module_available(
                context.clone(),
                ReadChannelPublicModule {
                    channel: channel.clone(),
                    module_slug: module.into(),
                },
            )
            .await?;
        if !enabled {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) async fn is_module_enabled_for_request_channel(
    db: &DatabaseConnection,
    request_context: &RequestContext,
    module_slug: &str,
) -> Result<bool, ChannelError> {
    let Some(channel_id) = request_context.channel_id else {
        return Ok(true);
    };

    ChannelService::new(db.clone())
        .is_module_enabled_for_tenant(request_context.tenant_id, channel_id, module_slug)
        .await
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
    db: &DatabaseConnection,
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<(), PortError> {
    if tenant_id.is_nil() || request.tenant_id != tenant_id {
        return Err(PortError::forbidden(
            "commerce.cart_tenant_mismatch",
            "Storefront request scope was refused",
        ));
    }
    require_buyer_tenant_module(db, tenant_id, "commerce").await?;
    require_buyer_channel_identity(host, tenant_id, request).await?;
    require_buyer_channel_module(host, tenant_id, request, "commerce").await
}

/// Cart reads and writes require both owners. Catalog/quote callers may still use the
/// Commerce-only admission above when the tenant does not enable Cart.
pub async fn admit_storefront_cart_request(
    db: &DatabaseConnection,
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<(), PortError> {
    admit_storefront_buyer_request(db, host, tenant_id, request).await?;
    require_buyer_tenant_module(db, tenant_id, "cart").await?;
    require_buyer_channel_module(host, tenant_id, request, "cart").await
}

async fn require_buyer_channel_identity(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
) -> Result<(), PortError> {
    let (id, slug) = match (request.channel_id, request.channel_slug.as_deref()) {
        (None, None) => return Ok(()),
        (Some(id), Some(slug)) if !id.is_nil() && !slug.trim().is_empty() => (id, slug),
        _ => return Err(buyer_channel_mismatch()),
    };
    let provider = host
        .and_then(|host| host.shared_get::<Arc<dyn ActiveChannelSelectionPort>>())
        .ok_or_else(buyer_channel_unavailable)?;
    let context = PortContext::new(
        tenant_id.to_string(),
        PortActor::service("commerce"),
        request.locale.as_str(),
        request.correlation_id.as_str(),
    )
    .with_claim(CHANNEL_ACTIVE_SELECTION_CLAIM)
    .with_deadline(Duration::from_secs(2));
    let selected = provider
        .resolve_active_selection(context, ChannelSelection::IdAndSlug { id, slug: slug.into() })
        .await
        .map_err(|error| match error.kind {
            PortErrorKind::NotFound | PortErrorKind::Validation => buyer_channel_mismatch(),
            _ => buyer_channel_unavailable(),
        })?;
    if selected.tenant_id != tenant_id || selected.id != id || selected.slug != slug {
        return Err(buyer_channel_mismatch());
    }
    Ok(())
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

async fn require_buyer_tenant_module(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    slug: &str,
) -> Result<(), PortError> {
    let enabled = rustok_api::is_tenant_module_enabled(db, tenant_id, slug)
        .await
        .map_err(|_| {
            PortError::unavailable(
                "commerce.cart_module_state_unavailable",
                "Storefront availability could not be established",
            )
        })?;
    if !enabled {
        return Err(buyer_module_disabled());
    }
    Ok(())
}

async fn require_buyer_channel_module(
    host: Option<&HostRuntimeContext>,
    tenant_id: Uuid,
    request: &RequestContext,
    slug: &str,
) -> Result<(), PortError> {
    let channel_enabled = public_channel_modules_available(host, tenant_id, request, &[slug])
        .await
        .map_err(|error| match error.kind {
            PortErrorKind::NotFound => buyer_channel_mismatch(),
            _ => buyer_channel_unavailable(),
        })?;
    if !channel_enabled {
        return Err(buyer_module_disabled());
    }
    Ok(())
}

/// Resolve saved Cart selectors, never the current page or a default channel. The pair is
/// read-only: immutable Cart/checkpoint payloads keep their original representation.
/// A timeout bounds waiting; it does not certify cancellation of the underlying DB query.
pub(crate) async fn resolve_cart_channel(
    db: &DatabaseConnection,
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
    resolve_saved_checkout_channel(db, context, cart.channel_id, cart.channel_slug.as_deref())
        .await
}

/// Verify a saved checkout selector without borrowing a page/default channel.
/// The active identity and explicit module denials come from one Channel owner
/// snapshot. This is admission at read time, not a lock across owner transactions.
pub(crate) async fn resolve_saved_checkout_channel(
    db: &DatabaseConnection,
    context: &PortContext,
    channel_id: Option<Uuid>,
    channel_slug: Option<&str>,
) -> Result<Option<String>, PortError> {
    let mut read_context = context.clone();
    read_context.channel = channel_slug.map(str::to_owned);
    let channel_port = rustok_channel::in_process_channel_read_port(db.clone());
    let deadline = std::time::Duration::from_millis(context.deadline_ms.unwrap_or(2000).min(2000));
    let projection = tokio::time::timeout(
        deadline,
        channel_port.read_selected_channel(
            read_context,
            channel_id,
            channel_slug.map(str::to_owned),
        ),
    )
    .await
    .map_err(|_| {
        PortError::timeout(
            "commerce.checkout_channel_timeout",
            "Cart channel verification exceeded its deadline",
        )
    })??;
    if let Some(projection) = projection {
        if projection.detail.module_bindings.iter().any(|binding| {
            !binding.is_enabled && matches!(binding.module_slug.as_str(), "commerce" | "cart")
        }) {
            return Err(PortError::forbidden(
                "commerce.checkout_channel_module_disabled",
                "Checkout is not available in the saved channel",
            ));
        }
        return Ok(Some(projection.detail.channel.slug));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use rustok_inventory::{
        extract_allowed_channel_slugs, is_allowlist_visible_for_public_channel,
        is_metadata_visible_for_public_channel, normalize_public_channel_slug,
    };

    #[tokio::test]
    async fn buyer_admission_checks_both_owners_and_the_selected_channel() {
        use rustok_api::RequestContext;
        use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
        use uuid::Uuid;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (tenant_id TEXT, module_slug TEXT, enabled BOOLEAN)",
        )
        .await
        .unwrap();
        db.execute_unprepared("CREATE TABLE channels (id TEXT PRIMARY KEY, tenant_id TEXT, slug TEXT, is_active BOOLEAN, is_default BOOLEAN, settings TEXT, created_at TEXT, updated_at TEXT)")
            .await.unwrap();
        db.execute_unprepared("CREATE TABLE channel_translations (tenant_id TEXT, channel_id TEXT, locale TEXT, name TEXT)")
            .await.unwrap();
        db.execute_unprepared("CREATE TABLE channel_module_bindings (id TEXT PRIMARY KEY, channel_id TEXT, module_slug TEXT, is_enabled BOOLEAN, settings TEXT, created_at TEXT, updated_at TEXT)")
            .await.unwrap();
        let host = rustok_api::HostRuntimeContext::new(db.clone())
            .with_shared_value(rustok_channel::ports::in_process_active_selection_port(db.clone()))
            .with_shared_value(rustok_channel::in_process_public_module_read_port(db.clone()));
        let tenant = Uuid::new_v4();
        let channel = Uuid::new_v4();
        for slug in ["commerce", "cart"] {
            db.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Sqlite,
                "INSERT INTO tenant_modules VALUES (?, ?, 1)",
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
        assert!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .is_ok()
        );
        let missing = super::admit_storefront_buyer_request(&db, None, tenant, &request)
            .await.unwrap_err();
        assert_eq!(missing.code, "commerce.cart_channel_state_unavailable");
        request.channel_slug = Some("WEB".into());
        assert_eq!(
            super::admit_storefront_buyer_request(&db, Some(&host), tenant, &request)
                .await.unwrap_err().code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_slug = Some("other".into());
        assert_eq!(
            super::admit_storefront_buyer_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        assert_eq!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_id = None;
        assert_eq!(
            super::admit_storefront_buyer_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        assert_eq!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_id = Some(channel);
        request.channel_slug = Some("web".into());
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO channel_module_bindings VALUES (?, ?, 'cart', 0, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            vec![Uuid::new_v4().into(), channel.into()],
        )).await.unwrap();
        assert_eq!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_module_disabled"
        );
        request.channel_id = None;
        request.channel_slug = None;
        assert!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .is_ok()
        );
        db.execute_unprepared("UPDATE tenant_modules SET enabled = 0 WHERE module_slug = 'cart'")
            .await
            .unwrap();
        assert_eq!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_module_disabled"
        );
        // Product catalog admission remains Commerce-only when Cart is disabled.
        assert!(
            super::admit_storefront_buyer_request(&db, Some(&host), tenant, &request)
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
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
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
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
                .await
                .unwrap_err()
                .code,
            "commerce.cart_channel_mismatch"
        );
        request.channel_id = None;
        request.channel_slug = None;
        request.tenant_id = Uuid::new_v4();
        assert_eq!(
            super::admit_storefront_cart_request(&db, Some(&host), tenant, &request)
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
                &self, context: PortContext, selector: ChannelSelection,
            ) -> Result<ActiveChannelSelection, PortError> {
                assert_eq!(context.tenant_id, self.identity.tenant_id.to_string());
                assert!(matches!(selector, ChannelSelection::IdAndSlug { .. }));
                self.calls.lock().unwrap().push("identity".into());
                Ok(self.identity.clone())
            }
        }
        #[async_trait::async_trait]
        impl ChannelPublicModuleReadPort for ChannelOwner {
            async fn is_public_module_available(
                &self, context: PortContext, request: ReadChannelPublicModule,
            ) -> Result<bool, PortError> {
                assert_eq!(context.tenant_id, self.identity.tenant_id.to_string());
                assert_eq!(request.channel, ChannelPublicModuleSelector::IdAndSlug {
                    id: self.identity.id, slug: self.identity.slug.clone(),
                });
                self.calls.lock().unwrap().push(request.module_slug.clone());
                Ok(request.module_slug == "commerce")
            }
        }

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE tenant_modules (tenant_id TEXT, module_slug TEXT, enabled BOOLEAN)"
        ).await.unwrap();
        let tenant = Uuid::new_v4();
        for slug in ["commerce", "cart"] {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO tenant_modules VALUES (?, ?, 1)",
                [tenant.into(), slug.into()],
            )).await.unwrap();
        }
        let id = Uuid::new_v4();
        let owner = Arc::new(ChannelOwner {
            identity: ActiveChannelSelection { tenant_id: tenant, id, slug: "web".into() },
            calls: Default::default(),
        });
        let selection: Arc<dyn ActiveChannelSelectionPort> = owner.clone();
        let availability: Arc<dyn ChannelPublicModuleReadPort> = owner.clone();
        let host = HostRuntimeContext::new(db.clone())
            .with_shared_value(selection)
            .with_shared_value(availability);
        let mut request = RequestContext {
            tenant_id: tenant, user_id: None, channel_id: Some(id), channel_slug: Some("web".into()),
            channel_resolution_source: None, locale: "en".into(), correlation_id: "buyer-ports".into(),
        };
        admit_storefront_buyer_request(&db, Some(&host), tenant, &request).await.unwrap();
        assert_eq!(
            admit_storefront_cart_request(&db, Some(&host), tenant, &request).await.unwrap_err().code,
            "commerce.cart_module_disabled",
        );
        request.channel_id = Some(Uuid::new_v4());
        assert_eq!(
            admit_storefront_buyer_request(&db, Some(&host), tenant, &request).await.unwrap_err().code,
            "commerce.cart_channel_mismatch",
        );
        assert_eq!(*owner.calls.lock().unwrap(), ["identity", "commerce", "identity", "commerce", "cart", "identity"]);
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
    async fn saved_checkout_channel_refuses_disabled_retired_and_replaced_identity() {
        use rustok_channel::entities::{
            channel, channel_module_binding, channel_oauth_app, channel_target,
        };
        use sea_orm::{ConnectionTrait, DatabaseBackend, Schema, Statement};
        use uuid::Uuid;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let backend = DatabaseBackend::Sqlite;
        let schema = Schema::new(backend);
        for table in [
            schema.create_table_from_entity(channel::Entity),
            schema.create_table_from_entity(channel_target::Entity),
            schema.create_table_from_entity(channel_module_binding::Entity),
            schema.create_table_from_entity(channel_oauth_app::Entity),
        ] {
            db.execute_raw(backend.build(&table)).await.unwrap();
        }
        db.execute_unprepared(
            "CREATE TABLE channel_translations (tenant_id TEXT, channel_id TEXT, locale TEXT, name TEXT)",
        )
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

        for module in ["commerce", "cart"] {
            db.execute_raw(Statement::from_sql_and_values(
                backend,
                "INSERT INTO channel_module_bindings (id, channel_id, module_slug, is_enabled, settings, created_at, updated_at)
                 VALUES (?, ?, ?, 0, '{}', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
                [Uuid::new_v4().into(), channel.into(), module.into()],
            ))
            .await
            .unwrap();
            assert_eq!(
                super::resolve_cart_channel(&db, &context, &cart)
                    .await
                    .unwrap_err()
                    .code,
                "commerce.checkout_channel_module_disabled"
            );
            db.execute_unprepared("DELETE FROM channel_module_bindings")
                .await
                .unwrap();
        }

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
            super::resolve_saved_checkout_channel(&db, &context, None, None)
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

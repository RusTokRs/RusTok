use rust_decimal::Decimal;
use rustok_commerce::dto::ResolveStoreContextInput;
use rustok_commerce::services::StoreContextService;
use rustok_region::dto::{CreateRegionInput, RegionTranslationInput};
use rustok_region::services::RegionService;
use rustok_tenant::{
    PortContext, PortError, TenantLocale, TenantLocalePolicyEntry, TenantLocalePolicyPort,
    TenantLocalePolicyProjection, TenantReadPort, TenantReadProjection, TenantReadRequest,
    TenantReadSelector,
};
use rustok_test_utils::db::setup_test_db;
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseConnection, Statement};
use std::str::FromStr;
use uuid::Uuid;

mod support;

async fn setup() -> (DatabaseConnection, StoreContextService, RegionService) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    (
        db.clone(),
        StoreContextService::new(
            rustok_tenant::in_process_tenant_storefront_binding(db.clone()),
            std::sync::Arc::new(RegionService::new(db.clone())),
        ),
        RegionService::new(db),
    )
}

#[tokio::test]
async fn resolve_context_uses_tenant_locales_and_region_currency() {
    let (db, service, regions) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = regions
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "eur".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string(), "fr".to_string()],
                metadata: serde_json::json!({ "source": "context-test" }),
            },
        )
        .await
        .expect("region should be created");

    let resolved = service
        .resolve_context(
            tenant_id,
            ResolveStoreContextInput {
                region_id: Some(region.id),
                country_code: None,
                locale: Some("de".to_string()),
                currency_code: None,
            },
        )
        .await
        .expect("context should resolve");

    assert_eq!(resolved.locale, "de");
    assert_eq!(resolved.default_locale, "en");
    assert_eq!(
        resolved.available_locales,
        vec!["en".to_string(), "de".to_string()]
    );
    assert_eq!(resolved.currency_code.as_deref(), Some("EUR"));
    assert_eq!(
        resolved.region.as_ref().map(|value| value.id),
        Some(region.id)
    );
}

#[tokio::test]
async fn resolve_context_uses_owner_canonical_locale_tags() {
    let (db, service, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    insert_tenant_locale(&db, tenant_id, "pt-BR", "Portuguese", "Português", false).await;

    let resolved = service
        .resolve_context(
            tenant_id,
            ResolveStoreContextInput {
                region_id: None,
                country_code: None,
                locale: Some("pt_br".to_string()),
                currency_code: None,
            },
        )
        .await
        .expect("canonical tenant locale should resolve");

    assert_eq!(resolved.locale, "pt-BR");
    assert!(resolved.available_locales.contains(&"pt-BR".to_string()));
}

struct AdmittedTenant(TenantReadProjection);

#[async_trait::async_trait]
impl TenantReadPort for AdmittedTenant {
    async fn read_tenant(
        &self,
        context: PortContext,
        request: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError> {
        let requested_id = Uuid::parse_str(&context.tenant_id).unwrap();
        assert_eq!(request.selector, TenantReadSelector::Id(requested_id));
        assert!(!request.include_inactive);
        Ok(self.0.clone())
    }

    async fn read_default_active_tenant(
        &self,
        _context: PortContext,
    ) -> Result<TenantReadProjection, PortError> {
        panic!("store context must admit the requested tenant, not pick an active default")
    }
}

struct CurrentLocalePolicy(TenantLocalePolicyProjection);

#[async_trait::async_trait]
impl TenantLocalePolicyPort for CurrentLocalePolicy {
    async fn read_locale_policy(
        &self,
        context: PortContext,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        assert_eq!(context.locale, rustok_api::PLATFORM_FALLBACK_LOCALE);
        Ok(self.0.clone())
    }
}

fn admitted_tenant(tenant_id: Uuid, is_active: bool) -> AdmittedTenant {
    AdmittedTenant(TenantReadProjection {
        id: tenant_id,
        name: "Context tenant".into(),
        slug: "context".into(),
        domain: None,
        is_active,
        default_locale: "en".into(),
        settings: serde_json::json!({}),
    })
}

fn french_locale_policy(tenant_id: Uuid) -> TenantLocalePolicyProjection {
    let french = TenantLocale::new("fr").unwrap();
    TenantLocalePolicyProjection {
        tenant_id,
        revision: 2,
        default_locale: french.clone(),
        locales: vec![TenantLocalePolicyEntry {
            locale: french,
            name: "French".into(),
            native_name: "Français".into(),
            is_default: true,
            is_enabled: true,
            fallback_locale: None,
        }],
    }
}

fn english_store_context_request() -> ResolveStoreContextInput {
    ResolveStoreContextInput {
        locale: Some("en".into()),
        region_id: None,
        country_code: None,
        currency_code: None,
    }
}

#[tokio::test]
async fn resolve_context_uses_current_policy_after_a_tenant_default_switch() {
    let (_, _, regions) = setup().await;
    let tenant_id = Uuid::new_v4();
    let service = StoreContextService::with_ports(
        std::sync::Arc::new(admitted_tenant(tenant_id, true)),
        std::sync::Arc::new(CurrentLocalePolicy(french_locale_policy(tenant_id))),
        std::sync::Arc::new(regions),
    );
    let result = service
        .resolve_context(tenant_id, english_store_context_request())
        .await
        .expect("a newer valid locale policy is not a failed tenant admission");

    assert_eq!(result.default_locale, "fr");
    assert_eq!(result.locale, "fr");
    assert_eq!(result.available_locales, vec!["fr".to_string()]);
    assert_eq!(
        service.load_tenant_default_locale(tenant_id).await.unwrap(),
        "fr"
    );
}

#[tokio::test]
async fn host_selected_tenant_binding_cannot_be_recreated_from_local_storage() {
    use rustok_tenant_ports::TenantStorefrontReadBinding;
    use std::sync::Arc;

    let (db, _, _) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    let local = rustok_tenant::in_process_tenant_storefront_binding(db.clone());
    let selected = TenantStorefrontReadBinding::new(
        Arc::new(admitted_tenant(tenant, true)),
        Arc::new(CurrentLocalePolicy(french_locale_policy(tenant))),
    );
    let host = rustok_api::HostRuntimeContext::new(db.clone()).with_shared_value(local);
    let withdrawn = host
        .clone()
        .with_shared_value::<Option<TenantStorefrontReadBinding>>(None);
    for host in [rustok_api::HostRuntimeContext::new(db), withdrawn] {
        let error = StoreContextService::from_host(&host)
            .resolve_context(tenant, english_store_context_request())
            .await
            .unwrap_err();
        assert!(
            matches!(error, rustok_commerce::StoreContextError::TenantBoundary {
            code, retryable: true, ..
        } if code == "commerce.storefront_tenant_provider_missing")
        );
    }
    let remote = host.with_shared_value(Some(selected));
    let actual = StoreContextService::from_host(&remote)
        .resolve_context(tenant, english_store_context_request())
        .await
        .unwrap();
    assert_eq!(actual.default_locale, "fr");
    assert_eq!(actual.locale, "fr");
}

struct PendingTenant;
#[async_trait::async_trait]
impl TenantReadPort for PendingTenant {
    async fn read_tenant(
        &self,
        _: PortContext,
        _: TenantReadRequest,
    ) -> Result<TenantReadProjection, PortError> {
        std::future::pending().await
    }
    async fn read_default_active_tenant(
        &self,
        _: PortContext,
    ) -> Result<TenantReadProjection, PortError> {
        panic!("no default tenant fallback")
    }
}
struct PendingLocales;
#[async_trait::async_trait]
impl TenantLocalePolicyPort for PendingLocales {
    async fn read_locale_policy(
        &self,
        _: PortContext,
    ) -> Result<TenantLocalePolicyProjection, PortError> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn selected_tenant_admission_and_locale_reads_have_caller_deadlines() {
    use rustok_tenant_ports::TenantStorefrontReadBinding;
    use std::sync::Arc;

    let tenant = Uuid::new_v4();
    for binding in [
        TenantStorefrontReadBinding::new(
            Arc::new(PendingTenant),
            Arc::new(CurrentLocalePolicy(french_locale_policy(tenant))),
        ),
        TenantStorefrontReadBinding::new(
            Arc::new(admitted_tenant(tenant, true)),
            Arc::new(PendingLocales),
        ),
    ] {
        let service = StoreContextService::with_selected_ports(Some(binding), None);
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(6),
            service.resolve_context(tenant, english_store_context_request()),
        )
        .await
        .expect("Commerce must enforce the three-second caller deadline")
        .unwrap_err();
        assert!(
            matches!(error, rustok_commerce::StoreContextError::TenantBoundary {
            code, kind: rustok_api::PortErrorKind::Timeout, retryable: true, ..
        } if code == "commerce.tenant_read_deadline_exceeded")
        );
    }
}

#[tokio::test]
async fn resolve_context_preserves_default_for_the_legacy_empty_locale_policy() {
    let (_, _, regions) = setup().await;
    let tenant_id = Uuid::new_v4();
    let mut legacy_policy = french_locale_policy(tenant_id);
    legacy_policy.revision = 0;
    legacy_policy.locales.clear();
    let service = StoreContextService::with_ports(
        std::sync::Arc::new(admitted_tenant(tenant_id, true)),
        std::sync::Arc::new(CurrentLocalePolicy(legacy_policy)),
        std::sync::Arc::new(regions),
    );

    let result = service
        .resolve_context(tenant_id, english_store_context_request())
        .await
        .unwrap();
    assert_eq!(result.locale, "fr");
    assert_eq!(result.available_locales, vec!["fr".to_string()]);
}

#[tokio::test]
async fn resolve_context_rejects_foreign_or_invalid_locale_policy() {
    let (db, _, _) = setup().await;
    let tenant_id = Uuid::new_v4();
    let mut disabled_default = french_locale_policy(tenant_id);
    disabled_default.locales[0].is_enabled = false;

    let mut duplicate = french_locale_policy(tenant_id);
    duplicate.locales.push(duplicate.locales[0].clone());
    for (policy, expected_code) in [
        (duplicate, "tenant.locale_policy_duplicate_locale"),
        (
            french_locale_policy(Uuid::new_v4()),
            "tenant.locale_policy_identity_mismatch",
        ),
        (disabled_default, "tenant.locale_policy_invalid_default"),
    ] {
        let service = StoreContextService::with_ports(
            std::sync::Arc::new(admitted_tenant(tenant_id, true)),
            std::sync::Arc::new(CurrentLocalePolicy(policy)),
            std::sync::Arc::new(RegionService::new(db.clone())),
        );
        assert!(matches!(
            service
                .resolve_context(tenant_id, english_store_context_request())
                .await
                .unwrap_err(),
            rustok_commerce::StoreContextError::TenantBoundary { code, .. } if code == expected_code
        ));
    }

    let foreign = StoreContextService::with_ports(
        std::sync::Arc::new(admitted_tenant(Uuid::new_v4(), true)),
        std::sync::Arc::new(CurrentLocalePolicy(french_locale_policy(tenant_id))),
        std::sync::Arc::new(RegionService::new(db.clone())),
    );
    assert!(matches!(
        foreign.load_tenant_default_locale(tenant_id).await,
        Err(rustok_commerce::StoreContextError::TenantBoundary { code, .. })
            if code == "tenant.read_identity_mismatch"
    ));

    let inactive = StoreContextService::with_ports(
        std::sync::Arc::new(admitted_tenant(tenant_id, false)),
        std::sync::Arc::new(CurrentLocalePolicy(french_locale_policy(tenant_id))),
        std::sync::Arc::new(RegionService::new(db)),
    );
    assert!(matches!(
        inactive.load_tenant_default_locale(tenant_id).await,
        Err(rustok_commerce::StoreContextError::TenantNotFound(id)) if id == tenant_id
    ));
}

#[tokio::test]
async fn resolve_context_rejects_currency_mismatch_for_region() {
    let (db, service, regions) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let region = regions
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![RegionTranslationInput {
                    locale: "en".to_string(),
                    name: "Europe".to_string(),
                }],
                currency_code: "eur".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "context-mismatch-test" }),
            },
        )
        .await
        .expect("region should be created");

    let error = service
        .resolve_context(
            tenant_id,
            ResolveStoreContextInput {
                region_id: Some(region.id),
                country_code: None,
                locale: Some("de".to_string()),
                currency_code: Some("usd".to_string()),
            },
        )
        .await
        .expect_err("currency mismatch must be rejected");

    let error_message = error.to_string();
    assert!(error_message.contains("USD"));
    assert!(error_message.contains("EUR"));
    assert!(error_message.contains(&region.id.to_string()));
}

#[tokio::test]
async fn resolve_context_falls_back_to_default_locale_when_requested_locale_disabled() {
    let (db, service, regions) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    disable_tenant_locale(&db, tenant_id, "de").await;
    let region = regions
        .create_region(
            tenant_id,
            CreateRegionInput {
                translations: vec![
                    RegionTranslationInput {
                        locale: "en".into(),
                        name: "Europe".into(),
                    },
                    RegionTranslationInput {
                        locale: "de".into(),
                        name: "Europa".into(),
                    },
                ],
                currency_code: "eur".to_string(),
                tax_provider_id: None,
                tax_rate: Decimal::from_str("20.00").expect("valid decimal"),
                tax_included: true,
                country_tax_policies: None,
                countries: vec!["de".to_string()],
                metadata: serde_json::json!({ "source": "context-disabled-locale-test" }),
            },
        )
        .await
        .expect("region should be created");

    let resolved = service
        .resolve_context(
            tenant_id,
            ResolveStoreContextInput {
                region_id: Some(region.id),
                country_code: None,
                locale: Some("de".to_string()),
                currency_code: None,
            },
        )
        .await
        .expect("context should resolve with default locale fallback");

    assert_eq!(resolved.locale, "en");
    assert_eq!(resolved.default_locale, "en");
    assert_eq!(resolved.available_locales, vec!["en".to_string()]);
    let region = resolved.region.expect("region still resolves");
    assert_eq!(region.name, "Europe");
    assert_eq!(region.effective_locale.as_deref(), Some("en"));
}

async fn seed_tenant_context(db: &DatabaseConnection, tenant_id: Uuid) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO tenants (id, name, slug, domain, settings, default_locale, is_active, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            tenant_id.into(),
            "Context Tenant".into(),
            format!("context-tenant-{tenant_id}").into(),
            sea_orm::Value::String(None),
            serde_json::json!({}).to_string().into(),
            "en".into(),
            true.into(),
        ],
    ))
    .await
    .unwrap();
    for (locale, name, native_name, is_default) in [
        ("en", "English", "English", true),
        ("de", "German", "Deutsch", false),
    ] {
        insert_tenant_locale(db, tenant_id, locale, name, native_name, is_default).await;
    }
}

async fn insert_tenant_locale(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    locale: &str,
    name: &str,
    native_name: &str,
    is_default: bool,
) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled, fallback_locale, policy_revision, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        vec![
            Uuid::new_v4().into(),
            tenant_id.into(),
            locale.into(),
            name.into(),
            native_name.into(),
            is_default.into(),
            true.into(),
            sea_orm::Value::String(None),
        ],
    ))
    .await
    .unwrap();
}

async fn disable_tenant_locale(db: &DatabaseConnection, tenant_id: Uuid, locale: &str) {
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Sqlite,
        "UPDATE tenant_locales SET is_enabled = 0 WHERE tenant_id = ? AND locale = ?",
        vec![tenant_id.into(), locale.into()],
    ))
    .await
    .unwrap();
}

#[tokio::test]
async fn explicit_region_preserves_country_choice_but_rejects_foreign_country_and_missing_region() {
    let (db, service, regions) = setup().await;
    let tenant_id = Uuid::new_v4();
    seed_tenant_context(&db, tenant_id).await;
    let input = CreateRegionInput {
        translations: vec![RegionTranslationInput {
            locale: "en".into(),
            name: "Europe".into(),
        }],
        currency_code: "EUR".into(),
        tax_provider_id: None,
        tax_rate: Decimal::ZERO,
        tax_included: false,
        country_tax_policies: None,
        countries: vec!["DE".into(), "FR".into()],
        metadata: serde_json::json!({}),
    };
    let region = regions
        .create_region(tenant_id, input.clone())
        .await
        .unwrap();
    let foreign_region = regions.create_region(Uuid::new_v4(), input).await.unwrap();
    let request = ResolveStoreContextInput {
        region_id: Some(region.id),
        country_code: Some("fr".into()),
        locale: Some("en".into()),
        currency_code: Some("EUR".into()),
    };
    let resolved = service
        .resolve_context(tenant_id, request.clone())
        .await
        .unwrap();
    assert_eq!(resolved.region.unwrap().id, region.id);
    assert!(matches!(
        service
            .resolve_context(
                tenant_id,
                ResolveStoreContextInput {
                    country_code: Some("GB".into()),
                    ..request.clone()
                }
            )
            .await
            .unwrap_err(),
        rustok_commerce::StoreContextError::Validation(_)
    ));
    // Explicit-ID absence retains the selected Region port's stable error.
    // A foreign Region must produce the same outcome as an unknown identity.
    for region_id in [Uuid::new_v4(), foreign_region.id] {
        assert!(matches!(
            service
                .resolve_context(
                    tenant_id,
                    ResolveStoreContextInput {
                        region_id: Some(region_id),
                        ..request.clone()
                    }
                )
                .await
                .unwrap_err(),
            rustok_commerce::StoreContextError::RegionBoundary { code, .. }
                if code == "region.not_found"
        ));
    }
}

#[tokio::test]
async fn external_region_deadline_is_enforced_by_commerce() {
    use rustok_region_ports::{
        RegionListRequest, RegionReadPort, RegionReadProjection, RegionReadRequest,
    };
    struct PendingRegion;
    #[async_trait::async_trait]
    impl RegionReadPort for PendingRegion {
        async fn read_region(
            &self,
            _: PortContext,
            _: RegionReadRequest,
        ) -> Result<Option<RegionReadProjection>, PortError> {
            std::future::pending().await
        }
        async fn list_regions_for_tenant(
            &self,
            _: PortContext,
            _: RegionListRequest,
        ) -> Result<Vec<RegionReadProjection>, PortError> {
            std::future::pending().await
        }
    }
    let (db, _, _) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    let service = StoreContextService::new(
        rustok_tenant::in_process_tenant_storefront_binding(db),
        std::sync::Arc::new(PendingRegion),
    );
    let unscoped = service
        .resolve_context(
            tenant,
            ResolveStoreContextInput {
                region_id: None,
                country_code: None,
                locale: Some("en".into()),
                currency_code: Some("USD".into()),
            },
        )
        .await
        .unwrap();
    assert!(unscoped.region.is_none());
    let error = tokio::time::timeout(
        std::time::Duration::from_secs(4),
        service.resolve_context(
            tenant,
            ResolveStoreContextInput {
                region_id: Some(Uuid::new_v4()),
                country_code: None,
                locale: Some("en".into()),
                currency_code: None,
            },
        ),
    )
    .await
    .expect("Commerce must enforce a wait budget")
    .unwrap_err();
    assert!(matches!(
        error,
        rustok_commerce::StoreContextError::RegionBoundary {
            kind: rustok_api::PortErrorKind::Timeout,
            retryable: true,
            ..
        }
    ));
}

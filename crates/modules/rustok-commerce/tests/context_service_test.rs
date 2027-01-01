use rust_decimal::Decimal;
use rustok_api::{PortContext, PortError, RuntimeLocale};
use rustok_channel_ports::{
    CHANNEL_LOCALE_POLICY_KEY, ChannelLocaleConfiguration, ChannelLocalePolicy,
    ChannelLocalePolicyPort, ChannelLocaleProjection, ReplaceChannelLocalePolicy,
    SharedChannelLocalePolicyPort,
};
use rustok_commerce::{
    StoreContextError, dto::ResolveStoreContextInput, services::StoreContextService,
};
use rustok_region::dto::{CreateRegionInput, RegionTranslationInput};
use rustok_region::services::RegionService;
use rustok_test_utils::db::setup_test_db;
use sea_orm::{ActiveModelTrait, DatabaseConnection, EntityTrait, Set};
use std::{str::FromStr, sync::Arc};
use uuid::Uuid;

mod support;

async fn setup() -> (DatabaseConnection, StoreContextService, RegionService) {
    let db = setup_test_db().await;
    support::ensure_commerce_schema(&db).await;
    let selected =
        rustok_channel::locale_policy::in_process_channel_locale_policy_port(db.clone(), None);
    (
        db.clone(),
        StoreContextService::new(selected, Arc::new(RegionService::new(db.clone()))),
        RegionService::new(db),
    )
}

async fn seed_tenant_context(db: &DatabaseConnection, tenant_id: Uuid) {
    rustok_test_host::insert_project(
        db,
        tenant_id,
        "Context project",
        &format!("context-{tenant_id}"),
        "en",
        None,
    )
    .await
    .unwrap();
}

fn policy(default: &str, enabled: &[&str], revision: i64) -> ChannelLocaleConfiguration {
    ChannelLocaleConfiguration {
        revision,
        policy: ChannelLocalePolicy {
            default_locale: RuntimeLocale::new(default).unwrap(),
            locales: enabled
                .iter()
                .map(|tag| RuntimeLocale::new(tag).unwrap())
                .collect(),
            fallbacks: Default::default(),
        },
    }
}

async fn seed_channel(
    db: &DatabaseConnection,
    tenant: Uuid,
    slug: &str,
    config: ChannelLocaleConfiguration,
) -> Uuid {
    let id = Uuid::new_v4();
    let now = chrono::Utc::now().fixed_offset();
    rustok_channel::entities::channel::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant),
        slug: Set(slug.into()),
        is_active: Set(true),
        is_default: Set(false),
        settings: Set(serde_json::json!({(CHANNEL_LOCALE_POLICY_KEY): config})),
        created_at: Set(now),
        updated_at: Set(now),
    }
    .insert(db)
    .await
    .unwrap();
    id
}

fn input(locale: Option<&str>) -> ResolveStoreContextInput {
    ResolveStoreContextInput {
        locale: locale.map(str::to_owned),
        ..Default::default()
    }
}

#[tokio::test]
async fn exact_channel_language_is_independent_of_tenant_and_other_channels() {
    let (db, service, _) = setup().await;
    let tenant = Uuid::new_v4();
    seed_tenant_context(&db, tenant).await;
    // No Tenant locale rows; two unrelated Channel defaults.
    let shop = seed_channel(
        &db,
        tenant,
        "shop",
        policy("sr-Latn-RS", &["sr-Latn-RS", "en"], 1),
    )
    .await;
    let other = seed_channel(&db, tenant, "other", policy("fr", &["fr"], 1)).await;
    let first = service
        .resolve_context(tenant, Some(shop), Some("shop"), input(None))
        .await
        .unwrap();
    assert_eq!(first.locale, "sr-Latn-RS");
    assert_eq!(first.available_locales, ["sr-Latn-RS", "en"]);
    assert_eq!(
        service
            .resolve_context(tenant, Some(shop), None, input(Some("sr_latn_rs")))
            .await
            .unwrap()
            .locale,
        "sr-Latn-RS"
    );
    assert_eq!(
        service
            .resolve_context(tenant, Some(other), None, input(None))
            .await
            .unwrap()
            .locale,
        "fr"
    );
    assert!(matches!(
        service
            .resolve_context(tenant, Some(shop), None, input(Some("fr")))
            .await,
        Err(StoreContextError::Validation(_))
    ));
    assert!(
        service
            .resolve_context(tenant, Some(shop), Some("other"), input(None))
            .await
            .is_err()
    );
    assert!(
        service
            .resolve_context(tenant, None, Some("shop"), input(None))
            .await
            .is_err()
    );
    assert!(
        service
            .resolve_context(Uuid::new_v4(), Some(shop), None, input(None))
            .await
            .is_err()
    );
    let mut row: rustok_channel::entities::channel::ActiveModel =
        rustok_channel::entities::channel::Entity::find_by_id(shop)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .into();
    row.settings = Set(serde_json::json!({(CHANNEL_LOCALE_POLICY_KEY): policy("en", &["en"], 2)}));
    row.update(&db).await.unwrap();
    assert_eq!(
        service
            .resolve_context(tenant, Some(shop), None, input(None))
            .await
            .unwrap()
            .locale,
        "en"
    );
    assert!(
        service
            .resolve_context(tenant, Some(shop), None, input(Some("sr-Latn-RS")))
            .await
            .is_err()
    );
    assert_eq!(
        service
            .resolve_context(tenant, Some(other), None, input(None))
            .await
            .unwrap()
            .locale,
        "fr"
    );
    let detached = StoreContextService::with_selected_ports(None, None);
    assert_eq!(
        detached
            .resolve_context(tenant, None, None, input(Some("pt-BR")))
            .await
            .unwrap()
            .locale,
        "pt-BR"
    );
    assert_eq!(
        detached
            .resolve_context(tenant, None, None, input(None))
            .await
            .unwrap()
            .locale,
        rustok_api::PLATFORM_FALLBACK_LOCALE
    );
}

struct LocaleProbe(Option<ChannelLocaleProjection>);
#[async_trait::async_trait]
impl ChannelLocalePolicyPort for LocaleProbe {
    async fn read_locale_policy(
        &self,
        context: PortContext,
        _: Uuid,
    ) -> Result<ChannelLocaleProjection, PortError> {
        assert_eq!(context.deadline_ms, Some(3000));
        assert!(
            context
                .claims
                .contains(&rustok_channel_ports::CHANNEL_LOCALE_POLICY_READ_CLAIM.to_string())
        );
        match &self.0 {
            Some(proof) => Ok(proof.clone()),
            None => std::future::pending().await,
        }
    }
    async fn replace_publication_locale_policy(
        &self,
        _: PortContext,
        _: Uuid,
        _: ReplaceChannelLocalePolicy,
    ) -> Result<ChannelLocaleProjection, PortError> {
        panic!("read must not mutate policy")
    }
}
#[tokio::test]
async fn selected_channel_proof_refuses_foreign_inactive_and_invalid_policy() {
    let tenant = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let exact = ChannelLocaleProjection {
        tenant_id: tenant,
        channel_id: channel,
        slug: "shop".into(),
        is_active: true,
        configuration: policy("en", &["en"], 1),
    };
    let mut foreign = exact.clone();
    foreign.tenant_id = Uuid::new_v4();
    let mut inactive = exact.clone();
    inactive.is_active = false;
    let mut invalid = exact.clone();
    invalid.configuration.policy.locales.clear();
    let mut wrong_channel = exact.clone();
    wrong_channel.channel_id = Uuid::new_v4();
    for proof in [foreign, inactive, invalid, wrong_channel] {
        let service = StoreContextService::with_selected_ports(
            Some(Arc::new(LocaleProbe(Some(proof)))),
            None,
        );
        assert!(
            service
                .resolve_context(tenant, Some(channel), Some("shop"), input(None))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn explicit_withdrawal_masks_bare_channel_provider_and_stalled_provider_is_bounded() {
    let db = setup_test_db().await;
    let tenant = Uuid::new_v4();
    let channel = Uuid::new_v4();
    let stalled: SharedChannelLocalePolicyPort = Arc::new(LocaleProbe(None));
    let host = rustok_api::HostRuntimeContext::new(db)
        .with_shared_value(stalled.clone())
        .with_shared_value(None::<SharedChannelLocalePolicyPort>);
    let service = StoreContextService::from_host(&host);
    assert!(
        matches!(service.resolve_context(tenant, Some(channel), None, input(None)).await,
        Err(StoreContextError::ChannelBoundary { code, .. }) if code == "commerce.storefront_channel_locale_provider_missing")
    );
    let service = StoreContextService::with_selected_ports(Some(stalled), None);
    assert!(
        matches!(service.resolve_context(tenant, Some(channel), None, input(None)).await,
        Err(StoreContextError::ChannelBoundary { code, .. }) if code == "commerce.channel_locale_deadline_exceeded")
    );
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
            None,
            None,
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
        .resolve_context(tenant_id, None, None, request.clone())
        .await
        .unwrap();
    assert_eq!(resolved.region.unwrap().id, region.id);
    assert!(matches!(
        service
            .resolve_context(
                tenant_id,
                None,
                None,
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
                .resolve_context(tenant_id, None, None,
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
        rustok_channel::locale_policy::in_process_channel_locale_policy_port(db, None),
        std::sync::Arc::new(PendingRegion),
    );
    let unscoped = service
        .resolve_context(
            tenant,
            None,
            None,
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
            None,
            None,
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

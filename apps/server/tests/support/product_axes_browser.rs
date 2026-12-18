use std::{net::SocketAddr, path::Path, time::Duration};

use rustok_auth::{AuthUserBootstrapDbWriter, AuthUserBootstrapRequest};
use rustok_core::UserRole;
use rustok_modules::ModuleControlPlane;
use rustok_product_ports::ProductResponse;
use rustok_rbac::RbacRoleAssignmentDbWriter;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serde_json::json;
use tokio::{net::TcpListener, process::Command};
use uuid::Uuid;

use super::{
    ManifestManager, PlatformCompositionService, RustokSettings, SIZE, ServerAuthRuntime,
    ServerRuntimeContext, TenantResolutionMode, TenantRuntimeProfile, TestResult,
    bootstrap_application_router, build_application_router, build_registry,
    initialize_server_context, shutdown_runtime_workers,
};

pub(super) async fn verify(
    db_url: &str,
    db: &DatabaseConnection,
    tenant: Uuid,
    collision: &ProductResponse,
    run_next: bool,
    run_leptos: bool,
) -> TestResult<()> {
    if run_leptos && !cfg!(feature = "embed-admin") {
        return Err(
            "The Leptos browser scenario requires the embed-admin feature and Admin assets".into(),
        );
    }
    let instance = std::env::var("RUSTOK_INSTANCE_ROOT")?;
    let instance = Path::new(&instance);
    if !instance.is_absolute() || std::fs::read_dir(instance)?.next().is_some() {
        return Err("The axes browser requires an empty absolute RUSTOK_INSTANCE_ROOT".into());
    }
    assert_eq!(collision.variants.len(), 2);
    let product = collision.id;
    // The browser works against a fresh DB, a real owner login and the usual grants.
    let email = "product-axis-operator@example.test";
    let password = format!("Fixture-9!{}", Uuid::new_v4());
    let txn = db.begin().await?;
    let operator = AuthUserBootstrapDbWriter::ensure_user_on(
        &txn,
        AuthUserBootstrapRequest {
            tenant_id: tenant,
            email: email.into(),
            name: "Product axis operator".into(),
            password: password.clone(),
            email_verified: true,
        },
    )
    .await?;
    assert!(operator.created);
    RbacRoleAssignmentDbWriter::assign_role_on(&txn, tenant, operator.id, UserRole::Admin).await?;
    txn.execute_unprepared(&format!(
        "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled)
             VALUES (gen_random_uuid(), '{tenant}', 'ru', 'Russian', 'Русский', FALSE, TRUE);
         INSERT INTO product_attribute_translations (id, attribute_id, locale, label) VALUES
             (gen_random_uuid(), '{SIZE}', 'en', 'Size'),
             (gen_random_uuid(), '{SIZE}', 'ru', 'Размер');
         INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
             VALUES (gen_random_uuid(), '{product}', '{tenant}', 'ru', 'Тестовая лампа', 'test-lamp-ru');"
    )).await?;
    txn.commit().await?;

    let registry = build_registry();
    let mut manifest = ManifestManager::load()?;
    manifest.modules.retain(|slug, _| registry.contains(slug));
    manifest
        .settings
        .default_enabled
        .retain(|slug| registry.contains(slug));
    manifest.build.server.embed_admin = run_leptos;
    manifest.build.server.embed_storefront = true;
    ManifestManager::validate(&manifest)?;
    ManifestManager::validate_with_registry(&manifest, &registry)?;
    let snapshot = PlatformCompositionService::manifest_snapshot_json(&manifest)?;
    ModuleControlPlane::new(db.clone())
        .composition()
        .ensure_active_snapshot(&snapshot, "product-axes-browser-fixture")
        .await?;

    let mut settings = RustokSettings::default();
    settings.tenant.profile = TenantRuntimeProfile::Development;
    settings.tenant.resolution = TenantResolutionMode::Header;
    settings.rate_limit.burst = 100;
    let ctx = ServerRuntimeContext::new(db.clone(), settings.clone());
    let auth = super::support::test_auth_config();
    let router = build_application_router(settings.runtime.host_mode, &settings)
        .with_state(ServerAuthRuntime::new(ctx.clone(), auth.clone()));
    initialize_server_context(&ctx, "test-only-mac-root", db_url).await?;
    let result = async {
        let app =
            bootstrap_application_router(router, ctx.clone(), auth, json!({}), settings).await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let backend = format!("http://{}", listener.local_addr()?);
        let port = TcpListener::bind("127.0.0.1:0").await?.local_addr()?.port();
        let base = format!("http://127.0.0.1:{port}");
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
        });
        let next_admin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../next-admin");
        let variants = collision
            .variants
            .iter()
            .map(|row| row.id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let owner_state = || async {
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT revision,
                     (SELECT jsonb_agg(jsonb_build_array(v.id, v.sku) ORDER BY v.id)
                        FROM product_variants v WHERE v.product_id = $1 AND v.tenant_id = $2) AS skus,
                     (SELECT jsonb_agg(a.attribute_id ORDER BY a.position)
                        FROM product_variant_axes a WHERE a.product_id = $1 AND a.tenant_id = $2) AS axes
                 FROM products WHERE id = $1 AND tenant_id = $2",
                [product.into(), tenant.into()],
            )).await?.ok_or("browser fixture Product missing")?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                row.try_get::<i32>("", "revision")?,
                row.try_get::<serde_json::Value>("", "skus")?,
                row.try_get::<serde_json::Value>("", "axes")?,
            ))
        };
        let prior = owner_state().await?;
        let mut browser = Command::new("node");
        browser
            .arg("node_modules/@playwright/test/cli.js")
            .args(["test", "--config=playwright.product-admin.config.ts", "variant-axis-collision", "--grep"])
            .arg(match (run_next, run_leptos) {
                (true, true) => "next|leptos",
                (true, false) => "next",
                (false, true) => "leptos",
                (false, false) => return Err("No editor selected".into()),
            })
            .arg("--output")
            .arg(instance.join("product-axes-browser"))
            .current_dir(next_admin)
            .kill_on_drop(true)
            .env("RUSTOK_PRODUCT_AXES_COLLISION_SKU_IDS", variants)
            .env("RUSTOK_PRODUCT_AXES_EN_SIZE_LABEL", "Size")
            .env("RUSTOK_PRODUCT_AXES_RU_SIZE_LABEL", "Размер");
        if run_next {
            browser
                .env_remove("RUSTOK_PRODUCT_AXES_NEXT_STORAGE_STATE")
                .env("RUSTOK_PRODUCT_AXES_LOCAL_NEXT_EMAIL", email)
                .env("RUSTOK_PRODUCT_AXES_LOCAL_NEXT_PASSWORD", &password)
                .env("RUSTOK_PRODUCT_AXES_LOCAL_NEXT_PORT", port.to_string())
                .env("RUSTOK_API_URL", &backend)
                .env("AUTH_URL", &base)
                .env("AUTH_SECRET", format!("local-test-{}", Uuid::new_v4()))
                .env("AUTH_TRUST_HOST", "true")
                .env("NEXT_PUBLIC_SENTRY_DISABLED", "1")
                .env("NEXT_TELEMETRY_DISABLED", "1")
                .env("RUSTOK_PRODUCT_AXES_NEXT_EN_EDITOR_URL", format!("{base}/dashboard/product/{product}?locale=en"))
                .env("RUSTOK_PRODUCT_AXES_NEXT_RU_EDITOR_URL", format!("{base}/dashboard/product/{product}?locale=ru"));
        } else {
            browser.env_remove("RUSTOK_PRODUCT_AXES_LOCAL_NEXT_PORT");
        }
        if run_leptos {
            browser
                .env_remove("RUSTOK_PRODUCT_AXES_LEPTOS_STORAGE_STATE")
                .env("RUSTOK_PRODUCT_AXES_LOCAL_LEPTOS_EMAIL", email)
                .env("RUSTOK_PRODUCT_AXES_LOCAL_LEPTOS_PASSWORD", &password)
                .env("RUSTOK_PRODUCT_AXES_LOCAL_LEPTOS_ORIGIN", &backend)
                .env("RUSTOK_PRODUCT_AXES_LEPTOS_EN_EDITOR_URL", format!("{backend}/admin/modules/product/edit/{product}"))
                .env("RUSTOK_PRODUCT_AXES_LEPTOS_RU_EDITOR_URL", format!("{backend}/admin/modules/product/edit/{product}"));
        }
        let status = tokio::time::timeout(Duration::from_secs(300), browser.status()).await;
        server.abort();
        let _ = server.await;
        if !status??.success() {
            return Err("Product admin browser scenario failed".into());
        }
        assert_eq!(owner_state().await?, prior, "Preview changed saved Product");
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let shutdown = shutdown_runtime_workers(&ctx).await;
    result?;
    shutdown?;
    Ok(())
}

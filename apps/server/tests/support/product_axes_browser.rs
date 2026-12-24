use std::{net::SocketAddr, path::Path, time::Duration};

use rustok_api::Patch;
use rustok_auth::{AuthUserBootstrapDbWriter, AuthUserBootstrapRequest};
use rustok_core::UserRole;
use rustok_modules::ModuleControlPlane;
use rustok_product::CatalogService;
use rustok_product_ports::{ProductResponse, UpdateProductInput};
use rustok_rbac::RbacRoleAssignmentDbWriter;
use sea_orm::{ConnectionTrait, DatabaseConnection, DbBackend, Statement, TransactionTrait};
use serde_json::json;
use tokio::{net::TcpListener, process::Command};
use uuid::Uuid;

use super::{
    BLUE, COLOR, LARGE, ManifestManager, PlatformCompositionService, RED, RustokSettings, SIZE,
    SMALL, ServerAuthRuntime, ServerRuntimeContext, TenantResolutionMode, TenantRuntimeProfile,
    TestResult, bootstrap_application_router, build_application_router, build_registry,
    initialize_server_context, shutdown_runtime_workers,
};

const EXTRA_SIZE: Uuid = Uuid::from_u128(0xa2518);

pub(super) async fn verify(
    db_url: &str,
    db: &DatabaseConnection,
    tenant: Uuid,
    collision: &ProductResponse,
    apply_products: &[(String, Uuid)],
    hosts: (bool, bool),
    peer: (&CatalogService, Uuid),
) -> TestResult<()> {
    let (run_next, run_leptos) = hosts;
    let stale = std::env::var("RUSTOK_PRODUCT_AXES_STALE_BROWSER").as_deref() == Ok("1");
    let lost_reply = std::env::var("RUSTOK_PRODUCT_AXES_LOST_REPLY_BROWSER").as_deref() == Ok("1");
    let create_sparse = std::env::var("RUSTOK_PRODUCT_AXES_CREATE_BROWSER").as_deref() == Ok("1");
    let limited = std::env::var("RUSTOK_PRODUCT_AXES_LIMITED_BROWSER").as_deref() == Ok("1");
    let shared_reload =
        std::env::var("RUSTOK_PRODUCT_AXES_SHARED_OPTION_RELOAD").as_deref() == Ok("1");
    if shared_reload && (!create_sparse || limited) {
        return Err("Shared option reload requires the authorized sparse creation fixture".into());
    }
    if limited && !create_sparse {
        return Err("The limited Product role scenario requires sparse creation mode".into());
    }
    if create_sparse && !apply_products.is_empty() {
        return Err("Sparse creation is a separate fixture mode".into());
    }
    let category = collision
        .primary_category_id
        .ok_or("missing browser fixture category")?;
    if ((stale || lost_reply) && apply_products.is_empty()) || (stale && lost_reply) {
        return Err("Choose one recovery scenario with writable disposable fixtures".into());
    }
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
    let role = if limited {
        UserRole::Manager
    } else {
        UserRole::Admin
    };
    RbacRoleAssignmentDbWriter::assign_role_on(&txn, tenant, operator.id, role).await?;
    txn.execute_unprepared(&format!(
        "INSERT INTO tenant_locales (id, tenant_id, locale, name, native_name, is_default, is_enabled)
             VALUES (gen_random_uuid(), '{tenant}', 'ru', 'Russian', 'Русский', FALSE, TRUE);
         INSERT INTO product_attribute_translations (id, attribute_id, locale, label) VALUES
             (gen_random_uuid(), '{SIZE}', 'en', 'Size'),
             (gen_random_uuid(), '{SIZE}', 'ru', 'Размер');
         INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
             VALUES (gen_random_uuid(), '{product}', '{tenant}', 'ru', 'Тестовая лампа', 'test-lamp-ru');"
    )).await?;
    for (_, product_id) in apply_products {
        txn.execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "INSERT INTO product_translations (id, product_id, tenant_id, locale, title, handle)
             VALUES (gen_random_uuid(), $1, $2, 'ru', 'Лампа для проверки осей', 'safe-axis-ru-' || CAST($1 AS text))",
            [(*product_id).into(), tenant.into()],
        )).await?;
    }
    if create_sparse {
        txn.execute_unprepared(&format!(
            "INSERT INTO product_attribute_options (id, tenant_id, attribute_id, code, position)
               VALUES ('{EXTRA_SIZE}', '{tenant}', '{SIZE}', 'extra-large', 2);
             INSERT INTO product_attribute_translations (id, attribute_id, locale, label) VALUES
                 (gen_random_uuid(), '{COLOR}', 'en', 'Color'),
                 (gen_random_uuid(), '{COLOR}', 'ru', 'Цвет');
             INSERT INTO product_attribute_option_translations (id, option_id, locale, label) VALUES
                 (gen_random_uuid(), '{RED}', 'ru', 'Красный'),
                 (gen_random_uuid(), '{BLUE}', 'ru', 'Синий'),
                 (gen_random_uuid(), '{SMALL}', 'ru', 'Маленький'),
                 (gen_random_uuid(), '{LARGE}', 'ru', 'Большой'),
                 (gen_random_uuid(), '{EXTRA_SIZE}', 'en', 'Extra Large'),
                 (gen_random_uuid(), '{EXTRA_SIZE}', 'ru', 'Очень большой');"
        ))
        .await?;
    }
    txn.commit().await?;

    let session_diagnostics =
        std::env::var("RUSTOK_PRODUCT_AXES_SESSION_DIAGNOSTICS").as_deref() == Ok("1");
    if session_diagnostics {
        rustok_telemetry::init(rustok_telemetry::TelemetryConfig {
            service_name: "product-axes-browser-fixture".into(),
            log_format: rustok_telemetry::LogFormat::Json,
            metrics: false,
            otel: None,
        })?;
    }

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
    // All four browser cases share one loopback IP and a disposable server.
    // Keep throttling enabled, but size its API budget for the complete matrix.
    settings.rate_limit.requests_per_minute = 240;
    settings.rate_limit.burst = 240;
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
        let owner_state = |product: Uuid| async move {
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT revision, vendor,
                     (SELECT jsonb_agg(jsonb_build_array(v.id, v.sku) ORDER BY v.id)
                        FROM product_variants v WHERE v.product_id = $1 AND v.tenant_id = $2) AS skus,
                     (SELECT jsonb_agg(a.attribute_id ORDER BY a.position)
                        FROM product_variant_axes a WHERE a.product_id = $1 AND a.tenant_id = $2) AS axes,
                     (SELECT jsonb_object_agg(t.locale, t.title)
                        FROM product_translations t WHERE t.product_id = $1 AND t.tenant_id = $2) AS titles
                 FROM products WHERE id = $1 AND tenant_id = $2",
                [product.into(), tenant.into()],
            )).await?.ok_or("browser fixture Product missing")?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
                row.try_get::<i32>("", "revision")?,
                row.try_get::<serde_json::Value>("", "skus")?,
                row.try_get::<serde_json::Value>("", "axes")?,
                row.try_get::<serde_json::Value>("", "titles")?,
                row.try_get::<Option<String>>("", "vendor")?,
            ))
        };
        let prior = owner_state(product).await?;
        let operator_axis_events = || async {
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS count FROM sys_events WHERE tenant_id = $1 AND event_type = 'product.updated'
                 AND payload ->> 'actor_id' = $2",
                [tenant.into(), operator.id.to_string().into()],
            )).await?.ok_or("missing browser operator event count")?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(row.try_get::<i64>("", "count")?)
        };
        let event_baseline = operator_axis_events().await?;

        let mut before_apply = Vec::new();
        for (case, id) in apply_products {
            let baseline = owner_state(*id).await?;
            let links = super::product_create_publication::axis_preserved_links(db, tenant, *id).await?;
            assert_eq!(links.as_array().map(Vec::len), Some(2));
            assert_eq!(baseline.2, json!([COLOR, SIZE]));
            before_apply.push((case, id, baseline, links));
        }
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
        if !apply_products.is_empty() {
            browser.env("RUSTOK_PRODUCT_AXES_APPLY_BROWSER", "1");
            for (case, id) in apply_products {
                let locale = if case.ends_with("_RU") { "ru" } else { "en" };
                let url = if case.starts_with("NEXT_") {
                    format!("{base}/dashboard/product/{id}?locale={locale}")
                } else {
                    format!("{backend}/admin/modules/product/edit/{id}")
                };
                browser.env(format!("RUSTOK_PRODUCT_AXES_{case}_EDITOR_URL"), url);
            }
        } else {
            browser.env_remove("RUSTOK_PRODUCT_AXES_APPLY_BROWSER");
        }
        let mut create_cases = Vec::new();
        browser.env_remove("RUSTOK_PRODUCT_AXES_CREATE_CATEGORY");
        if create_sparse {
            browser.env("RUSTOK_PRODUCT_AXES_CREATE_CATEGORY", category.to_string())
                .env("RUSTOK_PRODUCT_AXES_CREATE_SIZE", SIZE.to_string());
            for (host, enabled) in [("NEXT", run_next), ("LEPTOS", run_leptos)] {
                if !enabled { continue; }
                for lang in ["en", "ru"] {
                    let case = format!("{host}_{}", lang.to_ascii_uppercase());
                    let url = if host == "NEXT" {
                        format!("{base}/dashboard/product/new?locale={lang}")
                    } else {
                        format!("{backend}/admin/modules/product/new")
                    };
                    let title = format!("Sparse browser draft {case}");
                    browser.env(format!("RUSTOK_PRODUCT_AXES_{case}_EDITOR_URL"), url)
                        .env(format!("RUSTOK_PRODUCT_AXES_{case}_CREATE_TITLE"), &title);
                    create_cases.push((case, lang, title));
                }
            }
        }
        // A filesystem rendezvous lets the test issue a legitimate owner command only after
        // the browser holds a preview. It is not a new HTTP surface or a mocked owner response.
        let sync = instance.join("product-axes-commands");
        browser.env_remove("RUSTOK_PRODUCT_AXES_STALE_SYNC")
            .env_remove("RUSTOK_PRODUCT_AXES_LOST_REPLY_SYNC");
        if stale || lost_reply {
            std::fs::create_dir(&sync)?;
            browser.env(
                if stale { "RUSTOK_PRODUCT_AXES_STALE_SYNC" } else { "RUSTOK_PRODUCT_AXES_LOST_REPLY_SYNC" },
                &sync,
            );
        }
        let browser_run = async {
            if !browser.status().await?.success() {
                if session_diagnostics {
                    let clock_available = rustok_auth::application_clock::check_local().is_ok();
                    tracing::warn!(clock_available, "Product browser fixture: local Auth clock availability");
                }
                return Err("Product admin browser scenario failed".into());
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        let coordinate = async {
            if stale || lost_reply {
                let (catalog, actor) = peer;
                let mut pending = before_apply.iter().collect::<Vec<_>>();
                while !pending.is_empty() {
                    if let Some(index) = pending.iter().position(|(case, ..)| {
                        sync.join(format!("{case}.request")).is_file()
                    }) {
                        let (case, id, baseline, _) = pending.swap_remove(index);
                        if stale {
                            let changed = catalog.update_product(tenant, actor, **id, UpdateProductInput {
                                expected_revision: Some(baseline.0),
                                vendor: Patch::Set("Concurrent catalog edit".into()),
                                ..Default::default()
                            }).await?;
                            assert_eq!(changed.revision, baseline.0 + 1);
                        } else {
                            // The browser is holding the actual successful HTTP reply.
                            // Verify the commit independently before it drops that reply.
                            let after = owner_state(**id).await?;
                            assert_eq!(after.0, baseline.0 + 1, "{case}: first write must already be committed");
                            assert_eq!(after.2, json!([COLOR]));
                        }
                        std::fs::write(sync.join(format!("{case}.committed")), b"ok")?;
                    } else {
                        tokio::time::sleep(Duration::from_millis(35)).await;
                    }
                }
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        let outcome = tokio::time::timeout(Duration::from_secs(300), async {
            tokio::try_join!(browser_run, coordinate)
        }).await;
        server.abort();
        match server.await {
            Ok(result) => result?,
            Err(error) if error.is_cancelled() => {}
            Err(error) => return Err(error.into()),
        }
        outcome??;
        assert_eq!(owner_state(product).await?, prior, "Collision fixture changed");
        for (case, locale, title) in &create_cases {
            let rows = db.query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT p.primary_category_id, p.status::text AS status,
                    (SELECT jsonb_agg(a.attribute_id ORDER BY a.position) FROM product_variant_axes a
                       WHERE a.tenant_id = p.tenant_id AND a.product_id = p.id) AS axes,
                    (SELECT jsonb_agg(v.option_id ORDER BY v.position)
                       FROM product_variant_axes a
                       JOIN product_variant_axis_values v ON v.tenant_id = a.tenant_id AND v.axis_id = a.id
                       WHERE a.tenant_id = p.tenant_id AND a.product_id = p.id
                         AND a.attribute_id = $5) AS allowed_sizes,
                    (SELECT COUNT(*) FROM product_attribute_values a
                       WHERE a.tenant_id = p.tenant_id AND a.product_id = p.id
                         AND a.attribute_id IN ($4, $5)) AS duplicate_root_values,
                    (SELECT jsonb_agg((SELECT jsonb_object_agg(a.attribute_id::text, o.option_id)
                        FROM product_variant_attribute_values a
                        JOIN product_variant_attribute_value_options o ON o.tenant_id = a.tenant_id
                          AND o.value_id = a.id
                        WHERE a.tenant_id = v.tenant_id AND a.variant_id = v.id))
                      FROM product_variants v WHERE v.tenant_id = p.tenant_id AND v.product_id = p.id) AS tuples
                 FROM products p
                 JOIN product_translations t ON t.tenant_id = p.tenant_id AND t.product_id = p.id
                 WHERE p.tenant_id = $1 AND t.locale = $2 AND t.title = $3",
                [tenant.into(), (*locale).into(), title.clone().into(), COLOR.into(), SIZE.into()],
            )).await?;
            assert_eq!(rows.len(), 1, "{case}: one correctly localized Product");
            let row = &rows[0];
            assert_eq!(row.try_get::<Uuid>("", "primary_category_id")?, category);
            assert_eq!(row.try_get::<String>("", "status")?, "draft");
            assert_eq!(row.try_get::<serde_json::Value>("", "axes")?, json!([COLOR, SIZE]));
            let sizes = row.try_get::<serde_json::Value>("", "allowed_sizes")?;
            let sizes = sizes.as_array().ok_or("missing allowed Size values")?;
            assert_eq!(sizes.len(), 2);
            assert!(sizes.contains(&json!(SMALL)) && sizes.contains(&json!(LARGE)));
            assert_eq!(row.try_get::<i64>("", "duplicate_root_values")?, 0);
            let tuples = row.try_get::<serde_json::Value>("", "tuples")?;
            let tuples = tuples.as_array().ok_or("missing created SKU tuples")?;
            assert_eq!(tuples.len(), 2, "{case}: no Cartesian expansion");
            for (color, size) in [(RED, SMALL), (BLUE, LARGE)] {
                assert!(tuples.contains(&json!({ (COLOR.to_string()): color, (SIZE.to_string()): size })),
                    "{case}: missing selected SKU tuple");
            }
        }
        if shared_reload {
            for (enabled, code, label) in [
                (run_next, "editor-shared-size", "Тестовый размер"),
                (run_leptos, "leptos-shared-size", "Размер из Leptos"),
            ] {
                if !enabled { continue; }
                let rows = db.query_all_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    "SELECT t.label FROM product_attribute_options o
                     JOIN product_attribute_option_translations t ON t.option_id = o.id
                     WHERE o.tenant_id = $1 AND o.attribute_id = $2 AND o.code = $3
                       AND t.locale = 'ru' AND o.archived_at IS NULL",
                    [tenant.into(), SIZE.into(), code.into()],
                )).await?;
                assert_eq!(rows.len(), 1, "{code}: exactly one committed localized option");
                assert_eq!(rows[0].try_get::<String>("", "label")?, label);
            }
        }
        if limited {
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS count FROM product_attribute_options
                 WHERE tenant_id = $1 AND attribute_id = $2",
                [tenant.into(), SIZE.into()],
            )).await?.ok_or("missing dictionary count")?;
            assert_eq!(row.try_get::<i64>("", "count")?, 3, "limited role must not change the shared Size dictionary");
        }
        if create_sparse {
            let shared_size = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS count FROM product_attribute_options
                 WHERE tenant_id = $1 AND attribute_id = $2 AND id = $3
                   AND code = 'extra-large' AND archived_at IS NULL",
                [tenant.into(), SIZE.into(), EXTRA_SIZE.into()],
            )).await?.ok_or("missing shared Size option count")?;
            assert_eq!(shared_size.try_get::<i64>("", "count")?, 1);
            let row = db.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT COUNT(*) AS count FROM sys_events WHERE tenant_id = $1
                  AND event_type = 'product.created' AND payload ->> 'actor_id' = $2",
                [tenant.into(), operator.id.to_string().into()],
            )).await?.ok_or("missing browser create event count")?;
            assert_eq!(row.try_get::<i64>("", "count")?, i64::try_from(create_cases.len())?);
        }
        if lost_reply {
            assert_eq!(
                operator_axis_events().await? - event_baseline,
                i64::try_from(apply_products.len())?,
                "a lost acknowledgement and retry must not emit a second Product update"
            );
        }
        for (case, id, (revision, skus, axes, titles, vendor), links) in before_apply {
            let after = owner_state(*id).await?;
            let (expected_axes, expected_vendor) = if stale {
                (axes, Some("Concurrent catalog edit".into()))
            } else {
                (json!([COLOR]), vendor)
            };
            assert_eq!(
                after, (revision + 1, skus, expected_axes, titles, expected_vendor),
                "{case}: only the authorized write may advance the predecessor"
            );
            assert_eq!(
                super::product_create_publication::axis_preserved_links(db, tenant, *id).await?,
                links,
                "{case}: SKU, pricing, inventory, image and ordinary Size selections must be unchanged"
            );
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
    }
    .await;
    let shutdown = shutdown_runtime_workers(&ctx).await;
    result?;
    shutdown?;
    Ok(())
}

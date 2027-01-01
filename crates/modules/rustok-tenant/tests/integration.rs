use std::{any::Any, sync::Arc, time::Duration};

use rustok_core::events::{EventTransport, ReliabilityLevel, TransactionalEventBus};
use rustok_events::EventEnvelope;
use rustok_outbox::entity as outbox_entity;
use rustok_outbox::{OutboxTransport, SysEvents, SysEventsMigration};
use rustok_tenant::{
    CreateTenantInput, PortActor, PortContext, PortErrorKind, ReplaceTenantLocalePolicyRequest,
    TenantError, TenantLocale, TenantLocalePolicyEntry, TenantLocalePolicyPort, TenantReadPort,
    TenantReadRequest, TenantReadSelector, TenantService, UpdateTenantInput,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, EntityTrait, QueryOrder, Statement, TransactionTrait,
};
use sea_orm_migration::{MigrationTrait, SchemaManager};

async fn setup_db() -> DatabaseConnection {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("failed to connect in-memory sqlite");

    create_sqlite_test_tables(&db).await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();

    db
}

async fn create_sqlite_test_tables(db: &DatabaseConnection) {
    for sql in [
        "CREATE TABLE IF NOT EXISTS tenants (
            id TEXT PRIMARY KEY NOT NULL,
            name TEXT NOT NULL,
            slug TEXT NOT NULL UNIQUE,
            domain TEXT UNIQUE,
            settings TEXT NOT NULL DEFAULT '{}',
            default_locale TEXT NOT NULL,
            is_active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS tenant_modules (
            allowed BOOLEAN NOT NULL DEFAULT TRUE, id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            module_slug TEXT NOT NULL,
            enabled INTEGER DEFAULT 1,
            settings TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        )",
        "CREATE TABLE IF NOT EXISTS tenant_locales (
            id TEXT PRIMARY KEY NOT NULL,
            tenant_id TEXT NOT NULL,
            locale TEXT NOT NULL,
            name TEXT NOT NULL,
            native_name TEXT NOT NULL,
            is_default INTEGER NOT NULL DEFAULT 0,
            is_enabled INTEGER NOT NULL DEFAULT 1,
            fallback_locale TEXT,
            policy_revision INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE (tenant_id, locale)
        )",
        "CREATE UNIQUE INDEX IF NOT EXISTS uq_tenant_locales_one_default
            ON tenant_locales (tenant_id) WHERE is_default = 1",
        "CREATE TABLE IF NOT EXISTS tenant_locale_policy_receipts (
            tenant_id TEXT NOT NULL,
            idempotency_key TEXT NOT NULL,
            request_hash TEXT NOT NULL,
            response TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            PRIMARY KEY (tenant_id, idempotency_key)
        )",
    ] {
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            sql.to_string(),
        ))
        .await
        .expect("failed to create tenant test table");
    }
    rustok_tenant::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261225_000010_root_tenant")
        .unwrap()
        .up(&SchemaManager::new(db))
        .await
        .unwrap();
}

#[tokio::test]
async fn root_tenant_binding_is_permanent_and_protects_only_the_root() {
    let db = setup_db().await;
    rustok_tenant::migrations::migrations()
        .into_iter()
        .find(|migration| migration.name() == "m20261127_000015_preserve_tenant_uuid")
        .unwrap()
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let service = TenantService::with_event_bus(
        db.clone(),
        TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone()))),
    );
    let root = service
        .create_tenant(CreateTenantInput {
            slug: "root-workspace".into(),
            name: "Root".into(),
            domain: None,
        })
        .await
        .unwrap();
    let other = service
        .create_tenant(CreateTenantInput {
            slug: "other".into(),
            name: "Other".into(),
            domain: None,
        })
        .await
        .unwrap();
    let transaction = db.begin().await.unwrap();
    assert!(matches!(
        service
            .create_tenant_in_transaction(
                &transaction,
                CreateTenantInput {
                    name: "Duplicate".into(),
                    slug: root.slug.clone(),
                    domain: None,
                },
            )
            .await,
        Err(TenantError::SlugAlreadyExists(slug)) if slug == root.slug
    ));
    TenantService::bind_root_tenant_in_transaction(&transaction, root.id)
        .await
        .unwrap();
    TenantService::bind_root_tenant_in_transaction(&transaction, root.id)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(
        TenantService::root_tenant_id(&db).await.unwrap(),
        Some(root.id)
    );
    assert!(service.has_other_tenants(root.id).await.unwrap());

    let transaction = db.begin().await.unwrap();
    assert!(
        TenantService::bind_root_tenant_in_transaction(&transaction, other.id)
            .await
            .is_err()
    );
    transaction.rollback().await.unwrap();
    let pause = || UpdateTenantInput {
        name: None,
        domain: None,
        is_active: Some(false),
        settings: None,
    };
    assert!(service.update_tenant(root.id, pause()).await.is_err());
    assert!(service.get_tenant(root.id).await.unwrap().is_active);
    assert!(
        !service
            .update_tenant(other.id, pause())
            .await
            .unwrap()
            .is_active
    );
}

fn locale_port_context(tenant_id: uuid::Uuid, idempotency_key: Option<&str>) -> PortContext {
    let mut context = PortContext::new(
        tenant_id.to_string(),
        PortActor::user("locale-admin"),
        "en",
        format!("tenant-locale-policy-{tenant_id}"),
    )
    .with_deadline(Duration::from_secs(5));
    if let Some(idempotency_key) = idempotency_key {
        context = context
            .with_idempotency_key(idempotency_key)
            .with_claim(rustok_api::Permission::TENANTS_MANAGE.to_string());
    }
    context
}

fn locale_entry(
    locale: &str,
    is_default: bool,
    is_enabled: bool,
    fallback_locale: Option<&str>,
) -> TenantLocalePolicyEntry {
    TenantLocalePolicyEntry {
        locale: TenantLocale::new(locale).expect("test locale must be valid"),
        name: locale.to_string(),
        native_name: locale.to_string(),
        is_default,
        is_enabled,
        fallback_locale: fallback_locale
            .map(TenantLocale::new)
            .transpose()
            .expect("test fallback locale must be valid"),
    }
}

#[tokio::test]
async fn tenant_provisioning_reuse_checks_an_explicit_canonical_domain() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let input = CreateTenantInput {
        name: "Original site".into(),
        slug: "provisioned-site".into(),
        domain: Some("shop.example.test".into()),
    };
    let (created, true) = service.ensure_tenant(input.clone()).await.unwrap() else {
        panic!("first provisioning must create the tenant");
    };
    let (existing, changed) = service
        .ensure_tenant(CreateTenantInput {
            name: "Different display label".into(),
            domain: Some(" SHOP.EXAMPLE.TEST. ".into()),
            ..input.clone()
        })
        .await
        .unwrap();
    assert!(!changed);
    assert_eq!(existing.id, created.id);
    assert_eq!(existing.name, created.name);
    assert!(matches!(
        service.ensure_tenant(CreateTenantInput {
            domain: Some("another.example.test".into()),
            ..input.clone()
        }).await,
        Err(TenantError::ProvisioningDomainMismatch(slug)) if slug == "provisioned-site"
    ));
    assert!(matches!(
        service
            .ensure_tenant(CreateTenantInput {
                domain: Some("shop.example.test..".into()),
                ..input.clone()
            })
            .await,
        Err(TenantError::Validation(_))
    ));
    let (no_domain_assertion, changed) = service
        .ensure_tenant(CreateTenantInput {
            domain: None,
            ..input
        })
        .await
        .unwrap();
    assert!(!changed);
    assert_eq!(
        no_domain_assertion.domain.as_deref(),
        Some("shop.example.test")
    );
    assert_eq!(SysEvents::find().all(&db).await.unwrap().len(), 1);
}

#[tokio::test]
async fn tenant_crud_flow() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());

    let created = service
        .create_tenant(CreateTenantInput {
            name: "Acme".to_string(),
            slug: "acme".to_string(),
            domain: Some("acme.example".to_string()),
        })
        .await
        .expect("tenant should be created");

    assert_eq!(created.name, "Acme");
    assert_eq!(created.slug, "acme");
    assert!(created.is_active);

    let fetched = service
        .get_tenant(created.id)
        .await
        .expect("tenant should be fetched by id");
    assert_eq!(fetched.id, created.id);

    let fetched_by_slug = service
        .get_tenant_by_slug("acme")
        .await
        .expect("tenant should be fetched by slug");
    assert_eq!(fetched_by_slug.id, created.id);

    let updated = service
        .update_tenant(
            created.id,
            UpdateTenantInput {
                name: Some("Acme Updated".to_string()),
                domain: Some("shop.acme.example".to_string()),
                is_active: Some(false),
                settings: Some(serde_json::json!({
                    "features": {"checkout": true}
                })),
            },
        )
        .await
        .expect("tenant should be updated");

    assert_eq!(updated.name, "Acme Updated");
    assert_eq!(updated.domain.as_deref(), Some("shop.acme.example"));
    assert!(!updated.is_active);
    assert_eq!(
        updated.settings["features"]["checkout"],
        serde_json::json!(true)
    );

    let (items, total) = service
        .list_tenants(1, 10)
        .await
        .expect("tenant list should load");
    assert_eq!(total, 1);
    assert_eq!(items.len(), 1);
}

#[tokio::test]
async fn active_tenant_id_cursor_survives_deletion_and_activation_changes() {
    use rustok_tenant::entities::tenant;
    use sea_orm::{ActiveModelTrait, Set};
    use uuid::Uuid;

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    for i in 1..=5_u128 {
        let mut model =
            tenant::ActiveModel::new(&format!("Cursor Tenant {i}"), &format!("cursor-tenant-{i}"));
        model.id = Set(Uuid::from_u128(i));
        model.is_active = Set(i != 3);
        model.insert(&db).await.expect("insert tenant");
    }

    assert_eq!(
        service.list_active_tenant_ids_after(None, 0).await.unwrap(),
        vec![Uuid::from_u128(1)]
    );
    let first = service
        .list_active_tenant_ids_after(None, 2)
        .await
        .expect("first page");
    assert_eq!(first, vec![Uuid::from_u128(1), Uuid::from_u128(2)]);

    tenant::Entity::delete_by_id(Uuid::from_u128(1))
        .exec(&db)
        .await
        .expect("delete earlier tenant");
    let third = tenant::Entity::find_by_id(Uuid::from_u128(3))
        .one(&db)
        .await
        .expect("load tenant")
        .expect("tenant exists");
    let mut third: tenant::ActiveModel = third.into();
    third.is_active = Set(true);
    third.update(&db).await.expect("activate later tenant");
    let fourth = tenant::Entity::find_by_id(Uuid::from_u128(4))
        .one(&db)
        .await
        .expect("load tenant")
        .expect("tenant exists");
    let mut fourth: tenant::ActiveModel = fourth.into();
    fourth.is_active = Set(false);
    fourth.update(&db).await.expect("deactivate later tenant");

    let second = service
        .list_active_tenant_ids_after(first.last().copied(), 2)
        .await
        .expect("second page");
    assert_eq!(second, vec![Uuid::from_u128(3), Uuid::from_u128(5)]);
    assert!(
        service
            .list_active_tenant_ids_after(second.last().copied(), 2)
            .await
            .expect("end of enumeration")
            .is_empty()
    );
}

#[tokio::test]
async fn sqlite_tenant_metadata_reads_legacy_text_ids_without_rewriting_keys() {
    use uuid::Uuid;

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    db.execute_unprepared(
        "INSERT INTO tenants (id, name, slug, domain, default_locale) VALUES
         ('00000000-0000-0000-0000-00000000000A', 'Legacy', 'legacy', 'legacy.example', 'en'),
         ('0000000000000000000000000000000B', 'Compact', 'compact', NULL, 'en')",
    )
    .await
    .unwrap();
    let legacy_id = Uuid::from_u128(10);
    let compact_id = Uuid::from_u128(11);
    for selector in [
        TenantReadSelector::Id(legacy_id),
        TenantReadSelector::Slug(" LEGACY ".into()),
        TenantReadSelector::Domain("LEGACY.EXAMPLE.".into()),
    ] {
        let tenant = service
            .read_tenant(
                PortContext::new(
                    legacy_id.to_string(),
                    PortActor::system(),
                    "en",
                    "legacy-read",
                )
                .with_deadline(Duration::from_secs(5)),
                TenantReadRequest {
                    selector,
                    include_inactive: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(tenant.id, legacy_id);
    }
    assert_eq!(service.get_tenant(compact_id).await.unwrap().id, compact_id);
    assert_eq!(service.first_active_tenant().await.unwrap().id, legacy_id);

    let (tenants, total) = service.list_tenants(1, 10).await.unwrap();
    assert_eq!(total, 2);
    assert!(tenants.iter().any(|tenant| tenant.id == legacy_id));
    assert!(tenants.iter().any(|tenant| tenant.id == compact_id));

    let (resolved, created) = service
        .ensure_tenant(CreateTenantInput {
            name: "Do not rename".into(),
            slug: "legacy".into(),
            domain: Some("legacy.example".into()),
        })
        .await
        .unwrap();
    assert!(!created);
    assert_eq!(resolved.id, legacy_id);
    assert_eq!(resolved.name, "Legacy");

    let duplicate_slug = service
        .create_tenant(CreateTenantInput {
            name: "Duplicate".into(),
            slug: "legacy".into(),
            domain: None,
        })
        .await
        .unwrap_err();
    assert!(matches!(duplicate_slug, TenantError::SlugAlreadyExists(_)));
    let duplicate_domain = service
        .create_tenant(CreateTenantInput {
            name: "Duplicate".into(),
            slug: "new-tenant".into(),
            domain: Some("legacy.example".into()),
        })
        .await
        .unwrap_err();
    assert!(matches!(
        duplicate_domain,
        TenantError::DomainAlreadyExists(_)
    ));

    let raw = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Sqlite,
            "SELECT id, typeof(id) AS storage_class FROM tenants WHERE slug = 'legacy'",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(raw.try_get::<String>("", "storage_class").unwrap(), "text");
    assert_eq!(
        raw.try_get::<String>("", "id").unwrap(),
        "00000000-0000-0000-0000-00000000000A"
    );
}

#[tokio::test]
async fn sqlite_tenant_id_metadata_read_rejects_duplicate_legacy_storage_forms() {
    let db = setup_db().await;
    db.execute_unprepared(
        "INSERT INTO tenants (id, name, slug, default_locale) VALUES
         ('00000000-0000-0000-0000-00000000000A', 'Text', 'text-id', 'en'),
         (x'0000000000000000000000000000000a', 'Blob', 'blob-id', 'en')",
    )
    .await
    .unwrap();
    let service = outbox_service(db);
    let error = service
        .get_tenant(uuid::Uuid::from_u128(10))
        .await
        .unwrap_err();
    assert!(matches!(error, TenantError::Database(_)));
    assert!(
        error
            .to_string()
            .contains("ambiguous persisted tenant UUID")
    );
}

#[tokio::test]
async fn sqlite_locale_policy_follows_the_exact_text_backed_tenant_identity() {
    use uuid::Uuid;

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    db.execute_unprepared(
        "INSERT INTO tenants (id, name, slug, default_locale) VALUES
         ('00000000-0000-0000-0000-00000000000A', 'Localized', 'localized', 'fr'),
         ('0000000000000000000000000000000b', 'Empty', 'empty', 'en');
         INSERT INTO tenant_locales
           (id, tenant_id, locale, name, native_name, is_default, is_enabled, fallback_locale, policy_revision)
         VALUES
           ('fr-child', '00000000-0000-0000-0000-00000000000A', 'fr', 'French', 'French', 1, 1, NULL, 7),
           ('en-child', '00000000-0000-0000-0000-00000000000A', 'en', 'English', 'English', 0, 1, 'fr', 7),
           ('orphan', x'0000000000000000000000000000000a', 'de', 'German', 'German', 1, 1, NULL, 9)",
    )
    .await
    .unwrap();

    let tenant_id = Uuid::from_u128(10);
    let policy = service
        .read_locale_policy(locale_port_context(tenant_id, None))
        .await
        .unwrap();
    assert_eq!(policy.tenant_id, tenant_id);
    assert_eq!(policy.revision, 7);
    assert_eq!(policy.default_locale.as_str(), "fr");
    assert_eq!(
        policy
            .locales
            .iter()
            .map(|row| row.locale.as_str())
            .collect::<Vec<_>>(),
        ["fr", "en"]
    );
    assert_eq!(
        policy.locales[1].fallback_locale.as_ref().unwrap().as_str(),
        "fr"
    );

    let empty = service
        .read_locale_policy(locale_port_context(Uuid::from_u128(11), None))
        .await
        .unwrap();
    assert!(empty.locales.is_empty());
    assert_eq!(empty.revision, 0);
    assert_eq!(empty.default_locale.as_str(), "en");
    let missing = service
        .read_locale_policy(locale_port_context(Uuid::from_u128(12), None))
        .await
        .unwrap_err();
    assert_eq!(missing.kind, PortErrorKind::NotFound);

    db.execute_unprepared(
        "INSERT INTO tenants (id, name, slug, default_locale)
         VALUES (x'0000000000000000000000000000000a', 'Ambiguous', 'ambiguous', 'de')",
    )
    .await
    .unwrap();
    let ambiguous = service
        .read_locale_policy(locale_port_context(tenant_id, None))
        .await
        .unwrap_err();
    // The port rejects the read but redacts the underlying database diagnostic.
    assert_eq!(ambiguous.kind, PortErrorKind::Unavailable);
    assert_eq!(ambiguous.code, "tenant.read_failed");
    assert!(ambiguous.retryable);
    assert!(
        !ambiguous
            .message
            .contains("ambiguous persisted tenant UUID")
    );
}

#[tokio::test]
async fn sqlite_tenant_and_locale_writes_preserve_text_keys_and_receipts() {
    use uuid::Uuid;

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let without_publisher = TenantService::new(db.clone());
    let text_key = "00000000-0000-0000-0000-00000000000A";
    let tenant_id = Uuid::from_u128(10);
    db.execute_unprepared(
        "INSERT INTO tenants (id, name, slug, default_locale) VALUES
         ('00000000-0000-0000-0000-00000000000A', 'Legacy', 'legacy', 'en');
         INSERT INTO tenant_locales
           (id, tenant_id, locale, name, native_name, is_default, is_enabled, policy_revision)
         VALUES ('legacy-en', '00000000-0000-0000-0000-00000000000A', 'en', 'English', 'English', 1, 1, 4)",
    )
    .await
    .unwrap();

    let patch = UpdateTenantInput {
        name: Some("Renamed".into()),
        domain: Some("Legacy.Example.".into()),
        is_active: None,
        settings: None,
    };
    assert!(matches!(
        without_publisher
            .update_tenant(tenant_id, patch.clone())
            .await,
        Err(TenantError::EventPublish(_))
    ));
    assert_eq!(service.get_tenant(tenant_id).await.unwrap().name, "Legacy");
    let changed = service
        .update_tenant(tenant_id, patch.clone())
        .await
        .unwrap();
    assert_eq!(changed.name, "Renamed");
    assert_eq!(changed.domain.as_deref(), Some("legacy.example"));
    let no_op = without_publisher
        .update_tenant(tenant_id, patch)
        .await
        .unwrap();
    assert_eq!(no_op.updated_at, changed.updated_at);

    let request = ReplaceTenantLocalePolicyRequest {
        expected_revision: 4,
        locales: vec![
            locale_entry("fr", true, true, None),
            locale_entry("en", false, true, Some("fr")),
        ],
    };
    let context = locale_port_context(tenant_id, Some("text-policy-change"));
    assert!(
        without_publisher
            .replace_locale_policy(context.clone(), request.clone())
            .await
            .is_err()
    );
    assert_eq!(
        service
            .read_locale_policy(locale_port_context(tenant_id, None))
            .await
            .unwrap()
            .revision,
        4
    );

    let applied = service
        .replace_locale_policy(context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(applied.revision, 5);
    assert_eq!(applied.default_locale.as_str(), "fr");
    let replay = without_publisher
        .replace_locale_policy(context, request.clone())
        .await
        .unwrap();
    assert_eq!(replay, applied);
    let stale = service
        .replace_locale_policy(
            locale_port_context(tenant_id, Some("stale-policy")),
            request,
        )
        .await
        .unwrap_err();
    assert_eq!(stale.kind, PortErrorKind::Conflict);

    for (sql, expected) in [
        ("SELECT id AS key FROM tenants WHERE slug = 'legacy'", 1),
        ("SELECT tenant_id AS key FROM tenant_locales", 2),
        (
            "SELECT tenant_id AS key FROM tenant_locale_policy_receipts",
            1,
        ),
    ] {
        let rows = db
            .query_all_raw(Statement::from_string(DatabaseBackend::Sqlite, sql))
            .await
            .unwrap();
        assert_eq!(rows.len(), expected);
        for row in rows {
            assert_eq!(row.try_get::<String>("", "key").unwrap(), text_key);
        }
    }
    assert_eq!(
        service
            .read_locale_policy(locale_port_context(tenant_id, None))
            .await
            .unwrap(),
        applied
    );
}

#[tokio::test]
async fn sqlite_module_settings_reads_resolve_text_ids_and_refuse_mixed_overrides() {
    use uuid::Uuid;

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant_id = Uuid::from_u128(10);
    db.execute_unprepared(
        r#"INSERT INTO tenants (id, name, slug, default_locale) VALUES
           ('00000000-0000-0000-0000-00000000000A', 'Legacy', 'legacy', 'en'),
           ('00000000-0000-0000-0000-00000000000B', 'Other', 'other', 'en');
           INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings) VALUES
           ('0000000000000000000000000000000c', '00000000-0000-0000-0000-00000000000A', 'pages', NULL, '{"builder": {"enabled": false}}'),
           ('0000000000000000000000000000000d', '00000000-0000-0000-0000-00000000000B', 'pages', 1, '{"builder": {"enabled": true}}');"#,
    )
    .await
    .unwrap();
    let settings = service
        .find_tenant_module(tenant_id, "pages")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settings.id, Uuid::from_u128(12));
    assert_eq!(settings.tenant_id, tenant_id);
    assert_eq!(settings.enabled, None);
    assert_eq!(settings.settings["builder"]["enabled"], false);
    assert_eq!(
        service.list_tenant_modules(tenant_id).await.unwrap().len(),
        1
    );
    assert!(
        service
            .find_tenant_module(tenant_id, "forum")
            .await
            .unwrap()
            .is_none()
    );

    let tx = db.begin().await.unwrap();
    tx.execute_unprepared(
        r#"UPDATE tenant_modules SET settings = '{"builder": {"enabled": true}}'
           WHERE tenant_id = '00000000-0000-0000-0000-00000000000A'"#,
    )
    .await
    .unwrap();
    let within = TenantService::find_tenant_module_locked_in_tx(&tx, tenant_id, "pages")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(within.settings["builder"]["enabled"], true);
    tx.rollback().await.unwrap();
    let rolled_back = service
        .find_tenant_module(tenant_id, "pages")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rolled_back.settings["builder"]["enabled"], false);

    let tx = db.begin().await.unwrap();
    tx.execute_unprepared(
        "INSERT INTO tenant_modules (id, tenant_id, module_slug, enabled, settings)
         VALUES (x'0000000000000000000000000000000e', x'0000000000000000000000000000000a', 'pages', 1, '{}')",
    )
    .await
    .unwrap();
    let error = TenantService::find_tenant_module_locked_in_tx(&tx, tenant_id, "pages")
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ambiguous persisted tenant module settings")
    );
    tx.commit().await.unwrap();
    let error = service
        .find_tenant_module(tenant_id, "pages")
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("ambiguous persisted tenant module settings")
    );
    assert!(service.list_tenant_modules(tenant_id).await.is_err());
}

#[tokio::test]
async fn sqlite_active_tenant_cursor_orders_text_and_blob_uuid_keys_together() {
    use rustok_core::MigrationSource;
    use rustok_tenant::TenantModule;
    use uuid::Uuid;

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let manager = SchemaManager::new(&db);
    let migrations = TenantModule.migrations();
    for name in [
        "m20261127_000015_preserve_tenant_uuid",
        "m20261211_000010_index_active_tenant_uuid_cursor",
    ] {
        migrations
            .iter()
            .find(|migration| migration.name() == name)
            .expect("tenant cursor migration is registered")
            .up(&manager)
            .await
            .unwrap();
    }

    db.execute_unprepared(
        "INSERT INTO tenants (id, name, slug, default_locale, is_active) VALUES
         (x'00000000000000000000000000000001', 'First', 'first', 'en', 1),
         ('00000000-0000-0000-0000-000000000002', 'Second', 'second', 'en', 1),
         ('00000000-0000-0000-0000-00000000000A', 'Third', 'third', 'en', 1),
         ('0000000000000000000000000000000b', 'Fourth', 'fourth', 'en', 1),
         (x'0000000000000000000000000000000c', 'Inactive', 'inactive', 'en', 0),
         (x'0000000000000000000000000000000d', 'Last', 'last', 'en', 1)",
    )
    .await
    .unwrap();

    let first = service.list_active_tenant_ids_after(None, 2).await.unwrap();
    assert_eq!(first, vec![Uuid::from_u128(1), Uuid::from_u128(2)]);
    db.execute_unprepared("DELETE FROM tenants WHERE slug = 'second'")
        .await
        .unwrap();
    let second = service
        .list_active_tenant_ids_after(first.last().copied(), 2)
        .await
        .unwrap();
    assert_eq!(second, vec![Uuid::from_u128(10), Uuid::from_u128(11)]);
    let last = service
        .list_active_tenant_ids_after(second.last().copied(), 2)
        .await
        .unwrap();
    assert_eq!(last, vec![Uuid::from_u128(13)]);
    assert!(
        service
            .list_active_tenant_ids_after(last.last().copied(), 2)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn duplicate_domain_is_a_named_conflict_on_create_and_update() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());

    let first = service
        .create_tenant(CreateTenantInput {
            name: "First".to_string(),
            slug: "first".to_string(),
            domain: Some("  Shared.Example.  ".to_string()),
        })
        .await
        .expect("first tenant should be created");
    assert_eq!(first.domain.as_deref(), Some("shared.example"));

    // `tenants.domain` is unique and drives host-based resolution, so a second
    // tenant must not be able to claim the same host.
    let duplicate = service
        .create_tenant(CreateTenantInput {
            name: "Second".to_string(),
            slug: "second".to_string(),
            domain: Some("shared.example".to_string()),
        })
        .await;
    assert!(
        matches!(duplicate, Err(TenantError::DomainAlreadyExists(ref domain)) if domain == "shared.example"),
        "creating a tenant on a claimed domain must fail as DomainAlreadyExists, got {duplicate:?}"
    );

    // The failed create must not have left a partially written tenant behind.
    assert!(
        service.get_tenant_by_slug("second").await.is_err(),
        "rejected tenant creation must not persist the row"
    );

    let second = service
        .create_tenant(CreateTenantInput {
            name: "Second".to_string(),
            slug: "second".to_string(),
            domain: Some("second.example".to_string()),
        })
        .await
        .expect("second tenant should be created on its own domain");

    // Re-saving a tenant with its own current domain must stay allowed.
    let updated = service
        .update_tenant(
            first.id,
            UpdateTenantInput {
                name: Some("First Renamed".to_string()),
                domain: Some("  SHARED.EXAMPLE. ".to_string()),
                is_active: None,
                settings: None,
            },
        )
        .await
        .expect("a tenant may keep its own domain");
    assert_eq!(updated.domain.as_deref(), Some("shared.example"));

    // Taking another tenant's domain must be rejected.
    let conflict = service
        .update_tenant(
            second.id,
            UpdateTenantInput {
                name: None,
                domain: Some("SHARED.Example.".to_string()),
                is_active: None,
                settings: None,
            },
        )
        .await;
    assert!(
        matches!(conflict, Err(TenantError::DomainAlreadyExists(ref domain)) if domain == "shared.example"),
        "moving a tenant onto another tenant's domain must fail as DomainAlreadyExists, got {conflict:?}"
    );

    let unchanged = service
        .get_tenant(second.id)
        .await
        .expect("second tenant should still be readable");
    assert_eq!(
        unchanged.domain.as_deref(),
        Some("second.example"),
        "a rejected domain move must not be persisted"
    );
}

#[tokio::test]
async fn reject_invalid_tenant_settings_schema() {
    let db = setup_db().await;
    let service = outbox_service(db);

    let created = service
        .create_tenant(CreateTenantInput {
            name: "Settings Test".to_string(),
            slug: "settings-test".to_string(),
            domain: None,
        })
        .await
        .expect("tenant should be created");

    let err = service
        .update_tenant(
            created.id,
            UpdateTenantInput {
                name: None,
                domain: None,
                is_active: None,
                settings: Some(serde_json::json!(["invalid-root"])),
            },
        )
        .await
        .expect_err("non-object settings root must be rejected");

    assert!(matches!(err, TenantError::InvalidSettingsSchema(_)));
}

#[tokio::test]
async fn tenant_read_ports_bound_the_wait_for_a_storage_connection() {
    let mut options = ConnectOptions::new("sqlite::memory:");
    options
        .max_connections(1)
        .acquire_timeout(Duration::from_secs(5));
    let db = Database::connect(options).await.unwrap();
    create_sqlite_test_tables(&db).await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Deadline fixture".into(),
            slug: "deadline-fixture".into(),
            domain: None,
        })
        .await
        .unwrap();
    let request = TenantReadRequest {
        selector: TenantReadSelector::Id(tenant.id),
        include_inactive: false,
    };
    let context = || {
        PortContext::new(
            tenant.id.to_string(),
            PortActor::service("tenant-test"),
            "en",
            "deadline-fixture",
        )
        .with_deadline(Duration::from_millis(20))
    };

    let holder = db.begin().await.unwrap();
    let errors = tokio::time::timeout(Duration::from_secs(2), async {
        let (tenant, default, locale) = tokio::join!(
            service.read_tenant(context(), request.clone()),
            service.read_default_active_tenant(context()),
            service.read_locale_policy(context()),
        );
        [
            tenant.unwrap_err(),
            default.unwrap_err(),
            locale.unwrap_err(),
        ]
    })
    .await
    .expect("reads must respect the port deadline rather than the pool timeout");
    for error in errors {
        assert_eq!(error.kind, PortErrorKind::Timeout);
        assert_eq!(error.code, "port.deadline_exceeded");
        assert!(error.retryable);
    }

    holder.rollback().await.unwrap();
    let observed = service
        .read_tenant(context().with_deadline(Duration::from_secs(2)), request)
        .await
        .unwrap();
    assert_eq!(observed.id, tenant.id);
}

#[tokio::test]
async fn tenant_read_port_requires_deadline_and_valid_slug() {
    let db = setup_db().await;
    let service = outbox_service(db);

    let missing_deadline = service
        .read_tenant(
            PortContext::new(
                "tenant-read-port".to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-missing-deadline".to_string(),
            ),
            TenantReadRequest {
                selector: TenantReadSelector::Slug("read-port".to_string()),
                include_inactive: false,
            },
        )
        .await
        .expect_err("read port calls without a deadline must fail before storage access");

    assert_eq!(missing_deadline.kind, PortErrorKind::Timeout);
    assert_eq!(missing_deadline.code, "port.deadline_required");
    assert!(missing_deadline.retryable);

    let empty_slug = service
        .read_tenant(
            PortContext::new(
                "tenant-read-port".to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-empty-slug".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(250)),
            TenantReadRequest {
                selector: TenantReadSelector::Slug("   ".to_string()),
                include_inactive: false,
            },
        )
        .await
        .expect_err("blank slug selectors must map to typed validation errors");

    assert_eq!(empty_slug.kind, PortErrorKind::Validation);
    assert_eq!(empty_slug.code, "tenant.slug_empty");
    assert!(!empty_slug.retryable);

    let nil_id = service
        .read_tenant(
            PortContext::new(
                "tenant-read-port".to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-nil-id".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(250)),
            TenantReadRequest {
                selector: TenantReadSelector::Id(uuid::Uuid::nil()),
                include_inactive: false,
            },
        )
        .await
        .expect_err("nil id selectors must map to typed validation errors");

    assert_eq!(nil_id.kind, PortErrorKind::Validation);
    assert_eq!(nil_id.code, "tenant.id_nil");

    let empty_context_id = service
        .read_locale_policy(
            PortContext::new(
                "   ".to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-empty-tenant".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(250)),
        )
        .await
        .expect_err("empty context tenant_id must fail validation");

    assert_eq!(empty_context_id.kind, PortErrorKind::Validation);
    assert_eq!(empty_context_id.code, "tenant.context_tenant_id_empty");
}

#[tokio::test]
async fn tenant_read_port_preserves_projection_and_inactive_degraded_mode() {
    let db = setup_db().await;
    let service = outbox_service(db);

    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Read Port Tenant".to_string(),
            slug: "read-port-tenant".to_string(),
            domain: Some("read-port.example".to_string()),
        })
        .await
        .expect("tenant should be created");

    let active_projection = service
        .read_tenant(
            PortContext::new(
                tenant.id.to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-active-read".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(500)),
            TenantReadRequest {
                selector: TenantReadSelector::Id(tenant.id),
                include_inactive: false,
            },
        )
        .await
        .expect("active tenant should resolve through read port");

    assert_eq!(active_projection.id, tenant.id);
    assert_eq!(active_projection.slug, "read-port-tenant");
    assert_eq!(
        active_projection.domain.as_deref(),
        Some("read-port.example")
    );
    assert!(active_projection.is_active);

    service
        .update_tenant(
            tenant.id,
            UpdateTenantInput {
                name: None,
                domain: None,
                is_active: Some(false),
                settings: None,
            },
        )
        .await
        .expect("tenant should be deactivated");

    let hidden_inactive = service
        .read_tenant(
            PortContext::new(
                tenant.id.to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-hidden-inactive".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(500)),
            TenantReadRequest {
                selector: TenantReadSelector::Slug("read-port-tenant".to_string()),
                include_inactive: false,
            },
        )
        .await
        .expect_err("inactive tenants must be hidden unless explicitly requested");

    assert_eq!(hidden_inactive.kind, PortErrorKind::NotFound);
    assert_eq!(hidden_inactive.code, "tenant.inactive");
    assert!(!hidden_inactive.retryable);

    let inactive_projection = service
        .read_tenant(
            PortContext::new(
                tenant.id.to_string(),
                PortActor::service("tenant-test"),
                "en",
                "corr-include-inactive".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(500)),
            TenantReadRequest {
                selector: TenantReadSelector::Slug("read-port-tenant".to_string()),
                include_inactive: true,
            },
        )
        .await
        .expect("include_inactive should expose inactive tenant projection");

    assert_eq!(inactive_projection.id, tenant.id);
    assert!(!inactive_projection.is_active);
}

#[tokio::test]
async fn tenant_projection_reads_the_callers_transaction_and_preserves_read_rules() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Snapshot Tenant".into(),
            slug: "snapshot-tenant".into(),
            domain: None,
        })
        .await
        .unwrap();
    let tx = db.begin().await.unwrap();
    tx.execute_raw(Statement::from_string(
        DatabaseBackend::Sqlite,
        "UPDATE tenants SET is_active = FALSE WHERE slug = 'snapshot-tenant'",
    ))
    .await
    .unwrap();

    let context = PortContext::new(
        tenant.id.to_string(),
        PortActor::service("snapshot-test"),
        "en",
        "snapshot-test",
    )
    .with_deadline(Duration::from_secs(5));
    let mut request = TenantReadRequest {
        selector: TenantReadSelector::Slug(" SNAPSHOT-TENANT ".into()),
        include_inactive: false,
    };
    let error = TenantService::read_tenant_on(&tx, context.clone(), request.clone())
        .await
        .unwrap_err();
    assert_eq!(error.code, "tenant.inactive");

    request.include_inactive = true;
    let observed = TenantService::read_tenant_on(&tx, context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(observed.id, tenant.id);
    assert!(!observed.is_active);

    tx.rollback().await.unwrap();
    assert!(
        service
            .read_tenant(context, request)
            .await
            .unwrap()
            .is_active
    );
}

#[tokio::test]
async fn tenant_read_port_resolves_canonical_domain_and_rejects_malformed_selectors() {
    let db = setup_db().await;
    let service = outbox_service(db);

    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Domain Read Tenant".to_string(),
            slug: "domain-read-tenant".to_string(),
            domain: Some("domain-read.example".to_string()),
        })
        .await
        .expect("tenant should be created");

    let projection = service
        .read_tenant(
            PortContext::new(
                tenant.id.to_string(),
                PortActor::service("tenant-domain-resolution-test"),
                "en",
                "corr-domain-read".to_string(),
            )
            .with_deadline(std::time::Duration::from_millis(500)),
            TenantReadRequest {
                selector: TenantReadSelector::Domain("  DOMAIN-Read.Example.  ".to_string()),
                include_inactive: false,
            },
        )
        .await
        .expect("domain selector should resolve the tenant projection");

    assert_eq!(projection.id, tenant.id);
    assert_eq!(projection.slug, "domain-read-tenant");
    assert_eq!(projection.domain.as_deref(), Some("domain-read.example"));

    for (domain, code) in [
        ("   ", "tenant.domain_empty"),
        ("domain-read.example..", "tenant.validation_failed"),
    ] {
        let error = service
            .read_tenant(
                PortContext::new(
                    tenant.id.to_string(),
                    PortActor::service("tenant-domain-resolution-test"),
                    "en",
                    "corr-invalid-domain",
                )
                .with_deadline(std::time::Duration::from_millis(500)),
                TenantReadRequest {
                    selector: TenantReadSelector::Domain(domain.to_string()),
                    include_inactive: false,
                },
            )
            .await
            .expect_err("invalid selectors must map to typed validation errors");
        assert_eq!(error.kind, PortErrorKind::Validation);
        assert_eq!(error.code, code);
        assert!(!error.retryable);
    }
}

#[tokio::test]
async fn tenant_locale_policy_port_replaces_with_cas_and_replays_idempotently() {
    let db = setup_db().await;
    let service = outbox_service(db);
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Locale Policy".to_string(),
            slug: "locale-policy".to_string(),
            domain: None,
        })
        .await
        .expect("tenant should be created");

    let initial = service
        .read_locale_policy(locale_port_context(tenant.id, None))
        .await
        .expect("initial locale policy should load");
    assert_eq!(initial.revision, 1);
    assert_eq!(initial.default_locale.as_str(), "en");
    assert_eq!(
        initial
            .locales
            .iter()
            .map(|locale| (locale.locale.as_str(), locale.is_enabled, locale.is_default))
            .collect::<Vec<_>>(),
        vec![("en", true, true), ("ru", true, false)]
    );

    let request = ReplaceTenantLocalePolicyRequest {
        expected_revision: initial.revision,
        locales: vec![
            locale_entry("en", true, true, None),
            locale_entry("pt_br", false, true, Some("en")),
            locale_entry("ru", false, true, None),
        ],
    };
    let applied = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("locale-policy-1")),
            request.clone(),
        )
        .await
        .expect("locale policy should apply");
    assert_eq!(applied.revision, 2);
    assert_eq!(
        applied
            .locales
            .iter()
            .map(|entry| entry.locale.as_str())
            .collect::<Vec<_>>(),
        vec!["en", "pt-BR", "ru"]
    );

    let replay = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("locale-policy-1")),
            request,
        )
        .await
        .expect("same idempotency request should replay");
    assert_eq!(replay, applied);

    let stale = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("locale-policy-stale")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: 1,
                locales: applied.locales.clone(),
            },
        )
        .await
        .expect_err("stale revision must conflict");
    assert_eq!(stale.kind, PortErrorKind::Conflict);
}

#[tokio::test]
async fn tenant_locale_policy_replay_rejects_mismatched_receipt_evidence() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Receipt verification".into(),
            slug: "receipt-verification".into(),
            domain: None,
        })
        .await
        .unwrap();
    let request = ReplaceTenantLocalePolicyRequest {
        expected_revision: 1,
        locales: vec![
            locale_entry("fr", true, true, None),
            locale_entry("en", false, true, Some("fr")),
        ],
    };
    let context = locale_port_context(tenant.id, Some("receipt-verification"));
    let original = service
        .replace_locale_policy(context.clone(), request.clone())
        .await
        .unwrap();
    let latest = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("later-change")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: original.revision,
                locales: vec![locale_entry("en", true, true, None)],
            },
        )
        .await
        .unwrap();
    let count_before = SysEvents::find().all(&db).await.unwrap().len();

    let mut historical_order = original.clone();
    historical_order.locales.reverse();
    let mut wrong_tenant = historical_order.clone();
    wrong_tenant.tenant_id = uuid::Uuid::new_v4();
    let mut wrong_revision = historical_order.clone();
    wrong_revision.revision += 1;
    let mut wrong_default = historical_order.clone();
    wrong_default.default_locale = TenantLocale::new("en").unwrap();
    let mut wrong_entries = historical_order.clone();
    wrong_entries.locales[0].name = "Unexpected name".into();

    for (receipt, valid) in [
        (historical_order.clone(), true),
        (wrong_tenant, false),
        (wrong_revision, false),
        (wrong_default, false),
        (wrong_entries, false),
    ] {
        db.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "UPDATE tenant_locale_policy_receipts SET response = ?1 WHERE idempotency_key = ?2",
            [
                serde_json::to_string(&receipt).unwrap().into(),
                "receipt-verification".into(),
            ],
        ))
        .await
        .unwrap();
        let result = service
            .replace_locale_policy(context.clone(), request.clone())
            .await;
        if valid {
            assert_eq!(result.unwrap(), historical_order);
        } else {
            let error = result.unwrap_err();
            assert_eq!(error.code, "tenant.locale_policy_invariant");
        }
    }
    assert_eq!(
        service
            .read_locale_policy(locale_port_context(tenant.id, None))
            .await
            .unwrap(),
        latest
    );
    assert_eq!(
        SysEvents::find().all(&db).await.unwrap().len(),
        count_before
    );
}

#[tokio::test]
async fn locale_policy_writes_and_retries_stay_with_each_tenant() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let provision = |slug: &str| {
        service.create_tenant(CreateTenantInput {
            name: slug.to_string(),
            slug: slug.to_string(),
            domain: None,
        })
    };
    let a = provision("company-a").await.unwrap().id;
    let b = provision("company-b").await.unwrap().id;
    let a_read = locale_port_context(a, None);
    let b_read = locale_port_context(b, None);
    let a_initial = service.read_locale_policy(a_read.clone()).await.unwrap();
    let b_initial = service.read_locale_policy(b_read.clone()).await.unwrap();
    let a_write = locale_port_context(a, Some("company-language-update"));
    let b_write = locale_port_context(b, Some("company-language-update"));
    let a_request = ReplaceTenantLocalePolicyRequest {
        expected_revision: a_initial.revision,
        locales: vec![locale_entry("fr", true, true, None)],
    };
    let b_request = ReplaceTenantLocalePolicyRequest {
        expected_revision: b_initial.revision,
        locales: vec![locale_entry("de", true, true, None)],
    };

    let a_saved = service
        .replace_locale_policy(a_write.clone(), a_request.clone())
        .await
        .unwrap();
    assert_eq!(a_saved.tenant_id, a);
    assert_eq!(a_saved.default_locale.as_str(), "fr");
    assert_eq!(
        service.read_locale_policy(b_read.clone()).await.unwrap(),
        b_initial
    );

    let b_saved = service
        .replace_locale_policy(b_write.clone(), b_request.clone())
        .await
        .unwrap();
    assert_eq!(b_saved.tenant_id, b);
    assert_eq!(b_saved.default_locale.as_str(), "de");
    let events = SysEvents::find().all(&db).await.unwrap();
    let enabled_events = events
        .iter()
        .filter(|event| event.event_type == "locale.enabled")
        .collect::<Vec<_>>();
    assert_eq!(enabled_events.len(), 2);
    for (tenant_id, locale) in [(a, "fr"), (b, "de")] {
        assert!(enabled_events.iter().any(|event| {
            event.payload["tenant_id"] == serde_json::json!(tenant_id)
                && event.payload["event"]["data"]["locale"] == locale
        }));
    }

    assert_eq!(
        service
            .replace_locale_policy(a_write, a_request)
            .await
            .unwrap(),
        a_saved
    );
    assert_eq!(
        service
            .replace_locale_policy(b_write, b_request)
            .await
            .unwrap(),
        b_saved
    );
    assert_eq!(service.read_locale_policy(a_read).await.unwrap(), a_saved);
    assert_eq!(service.read_locale_policy(b_read).await.unwrap(), b_saved);
    assert_eq!(
        SysEvents::find().all(&db).await.unwrap().len(),
        events.len()
    );
}

#[tokio::test]
async fn tenant_outbox_worker_keeps_each_company_event_in_its_own_scope() {
    use rustok_events::DomainEvent;
    use rustok_outbox::OutboxRelay;
    use std::{collections::BTreeSet, sync::Mutex};
    use uuid::Uuid;

    #[derive(Default)]
    struct Capture(Mutex<Vec<(Uuid, Uuid)>>);

    #[async_trait::async_trait]
    impl EventTransport for Capture {
        async fn publish(&self, event: EventEnvelope) -> rustok_core::Result<()> {
            let DomainEvent::TenantCreated { tenant_id, .. } = event.event else {
                panic!("only tenant creation is queued in this fixture");
            };
            self.0.lock().unwrap().push((event.tenant_id, tenant_id));
            Ok(())
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::InMemory
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let mut expected = BTreeSet::new();
    for slug in ["worker-company-a", "worker-company-b"] {
        let id = service
            .create_tenant(CreateTenantInput {
                name: slug.to_string(),
                slug: slug.to_string(),
                domain: None,
            })
            .await
            .unwrap()
            .id;
        expected.insert((id, id));
    }

    let target = Arc::new(Capture::default());
    let relay = OutboxRelay::new(db, target.clone());
    assert_eq!(relay.process_pending_once(Some(2)).await.unwrap(), 2);
    assert_eq!(relay.process_pending_once(Some(2)).await.unwrap(), 0);
    let delivered = target.0.lock().unwrap();
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered.iter().copied().collect::<BTreeSet<_>>(), expected);
}

#[tokio::test]
async fn sqlite_locale_policy_batches_large_replacements_without_partial_commit() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Large locale policy".into(),
            slug: "large-locale-policy".into(),
            domain: None,
        })
        .await
        .unwrap();
    let read_context = locale_port_context(tenant.id, None);
    let initial = service
        .read_locale_policy(read_context.clone())
        .await
        .unwrap();

    // With eleven parameters per row this would exceed the bundled SQLite
    // limit if the replacement were inserted as one statement.
    let mut locales = initial.locales.clone();
    locales.extend((0..3_000).map(|i| {
        // Variants remain part of the canonical tag; extensions do not.
        locale_entry(&format!("en-v{i:04}"), false, false, Some("en"))
    }));
    let request = ReplaceTenantLocalePolicyRequest {
        expected_revision: initial.revision,
        locales,
    };
    let write_context = locale_port_context(tenant.id, Some("large-locale-policy"));

    db.execute_unprepared(
        "CREATE TRIGGER reject_later_locale_batch BEFORE INSERT ON tenant_locales
         WHEN NEW.locale = 'en-v0099'
         BEGIN SELECT RAISE(ABORT, 'later locale batch failed'); END",
    )
    .await
    .unwrap();
    let before_events = SysEvents::find().all(&db).await.unwrap().len();
    assert!(
        service
            .replace_locale_policy(write_context.clone(), request.clone())
            .await
            .is_err()
    );
    assert_eq!(
        service
            .read_locale_policy(read_context.clone())
            .await
            .unwrap(),
        initial
    );
    assert_eq!(
        SysEvents::find().all(&db).await.unwrap().len(),
        before_events
    );

    db.execute_unprepared("DROP TRIGGER reject_later_locale_batch")
        .await
        .unwrap();
    let applied = service
        .replace_locale_policy(write_context.clone(), request.clone())
        .await
        .unwrap();
    assert_eq!(applied.locales.len(), 3_002);
    assert_eq!(applied.revision, initial.revision + 1);
    assert_eq!(
        service.read_locale_policy(read_context).await.unwrap(),
        applied
    );
    assert_eq!(
        service
            .replace_locale_policy(write_context, request)
            .await
            .unwrap(),
        applied
    );
    assert_eq!(
        SysEvents::find().all(&db).await.unwrap().len(),
        before_events + 1
    );
}

#[tokio::test]
async fn tenant_locale_policy_adds_french_and_switches_default_without_losing_languages() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Multilingual site".into(),
            slug: "multilingual-site".into(),
            domain: None,
        })
        .await
        .expect("create site");
    let initial = service
        .read_locale_policy(locale_port_context(tenant.id, None))
        .await
        .expect("read startup languages");

    let mut languages = initial.locales.clone();
    languages.push(locale_entry("fr", false, true, None));
    let mut module_context = locale_port_context(tenant.id, Some("module-add-fr"));
    module_context.actor = PortActor::service("product");
    assert_eq!(
        service
            .replace_locale_policy(
                module_context,
                ReplaceTenantLocalePolicyRequest {
                    expected_revision: initial.revision,
                    locales: languages.clone(),
                },
            )
            .await
            .expect_err("module actors may not install site languages")
            .kind,
        PortErrorKind::Forbidden
    );
    let mut reader_context = locale_port_context(tenant.id, Some("reader-add-fr"));
    reader_context.claims.clear();
    assert_eq!(
        service
            .replace_locale_policy(
                reader_context,
                ReplaceTenantLocalePolicyRequest {
                    expected_revision: initial.revision,
                    locales: languages.clone(),
                },
            )
            .await
            .expect_err("readers may not install site languages")
            .kind,
        PortErrorKind::Forbidden
    );
    let reader: &dyn TenantLocalePolicyPort = &service;
    assert_eq!(
        reader
            .read_locale_policy(locale_port_context(tenant.id, None))
            .await
            .unwrap(),
        initial,
    );
    let added = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("add-fr")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: initial.revision,
                locales: languages,
            },
        )
        .await
        .expect("enable French once for the site");
    assert_eq!(added.default_locale.as_str(), "en");

    let mut languages = added.locales.clone();
    for language in &mut languages {
        language.is_default = language.locale.as_str() == "fr";
        if language.locale.as_str() == "en" {
            language.is_enabled = false;
        }
    }
    let changed = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("make-fr-default")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: added.revision,
                locales: languages,
            },
        )
        .await
        .expect("change default and retire English in one revision");
    let reread = service
        .read_locale_policy(locale_port_context(tenant.id, None))
        .await
        .expect("a consumer reads the updated site policy");
    assert_eq!(reread, changed);
    assert_eq!(reread.default_locale.as_str(), "fr");
    assert_eq!(
        reread
            .locales
            .iter()
            .map(|locale| (locale.locale.as_str(), locale.is_enabled))
            .collect::<Vec<_>>(),
        vec![("fr", true), ("en", false), ("ru", true)]
    );
    let events = SysEvents::find()
        .all(&db)
        .await
        .expect("read locale events");
    for (event_type, locale) in [("locale.enabled", "fr"), ("locale.disabled", "en")] {
        let matching = events
            .iter()
            .filter(|event| event.event_type == event_type)
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].payload["event"]["data"]["locale"], locale);
        assert_eq!(
            matching[0].payload["tenant_id"],
            serde_json::json!(tenant.id)
        );
    }
}

#[tokio::test]
async fn sqlite_concurrent_locale_policy_calls_replay_one_committed_revision() {
    let path = std::env::temp_dir().join(format!("tenant-locale-{}.sqlite", uuid::Uuid::new_v4()));
    let url = format!("sqlite://{}?mode=rwc", path.display());
    let db = Database::connect(&url).await.unwrap();
    create_sqlite_test_tables(&db).await;
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let other_db = Database::connect(&url).await.unwrap();
    let first = outbox_service(db.clone());
    let second = outbox_service(other_db.clone());
    let tenant = first
        .create_tenant(CreateTenantInput {
            name: "SQLite replay".into(),
            slug: "sqlite-replay".into(),
            domain: None,
        })
        .await
        .unwrap();
    let request = ReplaceTenantLocalePolicyRequest {
        expected_revision: 1,
        locales: vec![
            locale_entry("fr", true, true, None),
            locale_entry("en", false, true, Some("fr")),
            locale_entry("ru", false, true, None),
        ],
    };
    let (applied, replayed) = tokio::join!(
        first.replace_locale_policy(
            locale_port_context(tenant.id, Some("sqlite-replay")),
            request.clone(),
        ),
        second.replace_locale_policy(
            locale_port_context(tenant.id, Some("sqlite-replay")),
            request,
        ),
    );
    let applied = applied.expect("one command writes the policy");
    assert_eq!(
        replayed.expect("the other call returns the receipt"),
        applied
    );
    assert_eq!(applied.revision, 2);
    assert_eq!(
        first
            .read_locale_policy(locale_port_context(tenant.id, None))
            .await
            .unwrap(),
        applied,
    );
    let events = SysEvents::find().all(&db).await.unwrap();
    assert_eq!(events.len(), 3, "create, update and enable fr exactly once");

    drop(first);
    drop(second);
    other_db.close().await.unwrap();
    db.close().await.unwrap();
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn tenant_locale_policy_rejects_inconsistent_stored_revisions() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Revision test".to_string(),
            slug: "revision-test".to_string(),
            domain: None,
        })
        .await
        .expect("create tenant");
    let policy = service
        .read_locale_policy(locale_port_context(tenant.id, None))
        .await
        .expect("read valid policy");

    db.execute_unprepared("UPDATE tenant_locales SET policy_revision = 2 WHERE locale = 'ru'")
        .await
        .expect("seed inconsistent storage");
    let read_error = service
        .read_locale_policy(locale_port_context(tenant.id, None))
        .await
        .expect_err("mixed revisions must not be exposed as one policy");
    assert_eq!(read_error.code, "tenant.locale_policy_invariant");

    let write_error = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("mixed-revision")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: 2,
                locales: policy.locales,
            },
        )
        .await
        .expect_err("a command cannot adopt the highest corrupt revision");
    assert_eq!(write_error.code, "tenant.locale_policy_invariant");
    assert_eq!(SysEvents::find().all(&db).await.unwrap().len(), 1);
}

async fn edit_language_policy(
    service: &TenantService,
    previous: &rustok_tenant::TenantLocalePolicyProjection,
    key: &str,
    edit: impl FnOnce(&mut Vec<TenantLocalePolicyEntry>),
) -> Result<rustok_tenant::TenantLocalePolicyProjection, rustok_tenant::PortError> {
    let mut locales = previous.locales.clone();
    edit(&mut locales);
    service
        .replace_locale_policy(
            locale_port_context(previous.tenant_id, Some(key)),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: previous.revision,
                locales,
            },
        )
        .await
}

#[tokio::test]
async fn tenant_locale_policy_rejects_removing_default_and_can_reenable_renamed_language() {
    let service = outbox_service(setup_db().await);
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Site language lifecycle".into(),
            slug: "site-language-lifecycle".into(),
            domain: None,
        })
        .await
        .unwrap();
    let initial = service
        .read_locale_policy(locale_port_context(tenant.id, None))
        .await
        .unwrap();

    let blocked = edit_language_policy(&service, &initial, "disable-default", |rows| {
        rows.iter_mut()
            .find(|row| row.is_default)
            .unwrap()
            .is_enabled = false;
    })
    .await
    .unwrap_err();
    assert_eq!(blocked.kind, PortErrorKind::Validation);
    assert_eq!(
        edit_language_policy(&service, &initial, "remove-all", Vec::clear)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Validation
    );
    assert_eq!(
        service
            .read_locale_policy(locale_port_context(tenant.id, None))
            .await
            .unwrap(),
        initial
    );

    let french_on = edit_language_policy(&service, &initial, "add-fr", |rows| {
        rows.push(locale_entry("FR", false, true, None));
    })
    .await
    .unwrap();
    assert_eq!(french_on.revision, initial.revision + 1);
    let rejected = edit_language_policy(&service, &french_on, "duplicate-fr", |rows| {
        rows.push(locale_entry("fr", false, true, None));
    })
    .await
    .unwrap_err();
    assert_eq!(rejected.kind, PortErrorKind::Validation);

    let renamed = edit_language_policy(&service, &french_on, "rename-fr", |rows| {
        let french = rows
            .iter_mut()
            .find(|row| row.locale.as_str() == "fr")
            .unwrap();
        french.name = "French (site)".into();
        french.native_name = "Français (site)".into();
    })
    .await
    .unwrap();
    assert_eq!(renamed.revision, french_on.revision + 1);

    let french_off = edit_language_policy(&service, &renamed, "disable-fr", |rows| {
        rows.iter_mut()
            .find(|row| row.locale.as_str() == "fr")
            .unwrap()
            .is_enabled = false;
    })
    .await
    .unwrap();
    let french = french_off
        .locales
        .iter()
        .find(|row| row.locale.as_str() == "fr")
        .unwrap();
    assert!(!french.is_enabled);
    assert_eq!(french.native_name, "Français (site)");

    let restored = edit_language_policy(&service, &french_off, "reenable-fr", |rows| {
        rows.iter_mut()
            .find(|row| row.locale.as_str() == "fr")
            .unwrap()
            .is_enabled = true;
    })
    .await
    .unwrap();
    assert_eq!(restored.default_locale, renamed.default_locale);
    assert_eq!(restored.locales, renamed.locales);
    assert_eq!(restored.revision, french_off.revision + 1);
}

#[tokio::test]
async fn tenant_locale_policy_rejects_und_invalid_fallback_and_key_reuse() {
    assert!(TenantLocale::new("und").is_err());

    let db = setup_db().await;
    let service = outbox_service(db);
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Locale Validation".to_string(),
            slug: "locale-validation".to_string(),
            domain: None,
        })
        .await
        .expect("tenant should be created");

    let invalid_fallback = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("invalid-fallback")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: 1,
                locales: vec![
                    locale_entry("en", true, true, None),
                    locale_entry("ru", false, false, Some("en")),
                    locale_entry("de", false, true, Some("ru")),
                ],
            },
        )
        .await
        .expect_err("fallback target must be enabled");
    assert_eq!(invalid_fallback.kind, PortErrorKind::Validation);

    let first = ReplaceTenantLocalePolicyRequest {
        expected_revision: 1,
        locales: vec![
            locale_entry("en", true, true, None),
            locale_entry("ru", false, true, Some("en")),
        ],
    };
    service
        .replace_locale_policy(locale_port_context(tenant.id, Some("key-reuse")), first)
        .await
        .expect("first request should apply");

    let conflict = service
        .replace_locale_policy(
            locale_port_context(tenant.id, Some("key-reuse")),
            ReplaceTenantLocalePolicyRequest {
                expected_revision: 2,
                locales: vec![
                    locale_entry("en", true, true, None),
                    locale_entry("de", false, true, Some("en")),
                ],
            },
        )
        .await
        .expect_err("same key with a different request must conflict");
    assert_eq!(conflict.kind, PortErrorKind::Conflict);
}

#[tokio::test]
async fn tenant_update_only_publishes_for_a_validated_state_change() {
    let db = setup_db().await;
    let writer = outbox_service(db.clone());
    let without_publisher = TenantService::new(db.clone());
    let tenant = writer
        .create_tenant(CreateTenantInput {
            name: "Store".into(),
            slug: "tenant-store".into(),
            domain: Some("old.example".into()),
        })
        .await
        .unwrap();
    let update = UpdateTenantInput {
        name: Some(" New Store ".into()),
        domain: Some("NEW.Example.".into()),
        is_active: Some(false),
        settings: Some(serde_json::json!({ "brand": "new" })),
    };

    // A real change still requires a transactional publisher and rolls back
    // the entire patch if publication is unavailable.
    assert!(matches!(
        without_publisher
            .update_tenant(tenant.id, update.clone())
            .await,
        Err(TenantError::EventPublish(_))
    ));
    let unchanged = writer.get_tenant(tenant.id).await.unwrap();
    assert_eq!(unchanged.name, tenant.name);
    assert_eq!(unchanged.domain, tenant.domain);
    assert_eq!(unchanged.is_active, tenant.is_active);
    assert_eq!(unchanged.settings, tenant.settings);
    assert_eq!(unchanged.updated_at, tenant.updated_at);

    let changed = writer.update_tenant(tenant.id, update).await.unwrap();
    for retry in [
        UpdateTenantInput {
            name: Some("New Store".into()),
            domain: Some(" new.example ".into()),
            is_active: Some(false),
            settings: Some(serde_json::json!({ "brand": "new" })),
        },
        UpdateTenantInput {
            name: None,
            domain: None,
            is_active: None,
            settings: None,
        },
    ] {
        let replay = without_publisher
            .update_tenant(tenant.id, retry)
            .await
            .unwrap();
        assert_eq!(replay.updated_at, changed.updated_at);
        assert_eq!(replay.name, "New Store");
        assert_eq!(replay.domain.as_deref(), Some("new.example"));
        assert!(!replay.is_active);
        assert_eq!(replay.settings, changed.settings);
    }
    let invalid = without_publisher
        .update_tenant(
            tenant.id,
            UpdateTenantInput {
                name: None,
                domain: Some("new.example..".into()),
                is_active: Some(false),
                settings: None,
            },
        )
        .await;
    assert!(matches!(invalid, Err(TenantError::Validation(_))));
    assert_eq!(SysEvents::find().all(&db).await.unwrap().len(), 2);

    let clear = UpdateTenantInput {
        name: None,
        domain: Some("  ".into()),
        is_active: None,
        settings: None,
    };
    let cleared = writer
        .update_tenant(tenant.id, clear.clone())
        .await
        .unwrap();
    assert_eq!(cleared.domain, None);
    let replay = without_publisher
        .update_tenant(tenant.id, clear)
        .await
        .unwrap();
    assert_eq!(replay.updated_at, cleared.updated_at);
    assert_eq!(SysEvents::find().all(&db).await.unwrap().len(), 3);
}

#[tokio::test]
async fn tenant_mutations_always_publish_outbox_events() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let input = CreateTenantInput {
        name: "Outbox Tenant".to_string(),
        slug: "outbox-tenant".to_string(),
        domain: None,
    };
    assert!(matches!(
        TenantService::new(db.clone())
            .create_tenant(input.clone())
            .await,
        Err(TenantError::EventPublish(_))
    ));
    assert!(SysEvents::find().one(&db).await.unwrap().is_none());

    let tenant = service
        .create_tenant(input)
        .await
        .expect("tenant should be created");

    service
        .update_tenant(
            tenant.id,
            UpdateTenantInput {
                name: Some("Outbox Tenant Updated".to_string()),
                domain: None,
                is_active: None,
                settings: None,
            },
        )
        .await
        .expect("tenant should be updated");

    let events = SysEvents::find()
        .order_by_asc(outbox_entity::Column::CreatedAt)
        .all(&db)
        .await
        .expect("outbox events should load");

    assert_eq!(events.len(), 2);
    assert!(
        events
            .iter()
            .any(|event| event.event_type == "tenant.created")
    );
    assert!(
        events
            .iter()
            .any(|event| event.event_type == "tenant.updated")
    );
}

#[tokio::test]
async fn tenant_locale_changes_and_receipt_roll_back_with_selected_publisher_without_outbox() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    create_sqlite_test_tables(&db).await;
    db.execute_unprepared("CREATE TABLE accepted_events (event_type TEXT NOT NULL)")
        .await
        .unwrap();
    let input = CreateTenantInput {
        name: "Tenant Events".into(),
        slug: "tenant-events".into(),
        domain: None,
    };
    let read_service = TenantService::new(db.clone());
    assert!(matches!(
        read_service.create_tenant(input.clone()).await,
        Err(TenantError::EventPublish(_))
    ));
    assert!(matches!(
        read_service.get_tenant_by_slug(&input.slug).await,
        Err(TenantError::NotFound)
    ));

    let service = TenantService::with_event_bus(
        db.clone(),
        TransactionalEventBus::new(Arc::new(RecordingPublisher)),
    );
    let (tenant, created) = service.ensure_tenant(input.clone()).await.unwrap();
    assert!(created);
    let (replay, created) = service.ensure_tenant(input).await.unwrap();
    assert_eq!(replay.id, tenant.id);
    assert!(!created);
    let context = || locale_port_context(tenant.id, Some("track-tenant-events"));
    let request = ReplaceTenantLocalePolicyRequest {
        expected_revision: 1,
        locales: vec![
            locale_entry("en", true, true, None),
            locale_entry("fr", false, true, Some("en")),
            locale_entry("ru", false, true, None),
        ],
    };

    db.execute_unprepared("CREATE TRIGGER reject_locale_event BEFORE INSERT ON accepted_events
        WHEN NEW.event_type = 'locale.enabled' BEGIN SELECT RAISE(ABORT, 'publisher unavailable'); END")
        .await.unwrap();
    assert!(
        service
            .replace_locale_policy(context(), request.clone())
            .await
            .is_err()
    );
    assert_eq!(
        service
            .read_locale_policy(context())
            .await
            .unwrap()
            .revision,
        1
    );
    assert_eq!(recorded_event_types(&db).await, ["tenant.created"]);

    db.execute_unprepared("DROP TRIGGER reject_locale_event")
        .await
        .unwrap();
    let applied = service
        .replace_locale_policy(context(), request.clone())
        .await
        .unwrap();
    assert_eq!(applied.revision, 2);
    assert_eq!(
        service
            .replace_locale_policy(context(), request)
            .await
            .unwrap(),
        applied
    );
    assert_eq!(
        recorded_event_types(&db).await,
        ["tenant.created", "tenant.updated", "locale.enabled"]
    );
}

async fn recorded_event_types(db: &DatabaseConnection) -> Vec<String> {
    db.query_all_raw(Statement::from_string(
        DatabaseBackend::Sqlite,
        "SELECT event_type FROM accepted_events ORDER BY rowid",
    ))
    .await
    .unwrap()
    .into_iter()
    .map(|row| row.try_get("", "event_type").unwrap())
    .collect()
}

struct RecordingPublisher;

#[async_trait::async_trait]
impl EventTransport for RecordingPublisher {
    async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
        panic!("expected publication inside the Tenant transaction");
    }

    fn supports_transactional_writes(&self) -> bool {
        true
    }

    async fn write_root_in_transaction(
        &self,
        txn: &DatabaseTransaction,
        event: EventEnvelope,
    ) -> rustok_core::Result<()> {
        txn.execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Sqlite,
            "INSERT INTO accepted_events (event_type) VALUES (?)",
            [event.event_type.as_str().into()],
        ))
        .await?;
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Streaming
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[tokio::test]
async fn tenant_service_input_trimming_and_validation() {
    let db = setup_db().await;
    let service = outbox_service(db);

    // Empty or whitespace slug must fail validation
    let err = service
        .create_tenant(CreateTenantInput {
            name: "Test Tenant".to_string(),
            slug: "   ".to_string(),
            domain: None,
        })
        .await
        .expect_err("whitespace slug must be rejected");
    assert!(matches!(err, TenantError::Validation(_)));

    // Empty or whitespace name must fail validation
    let err = service
        .create_tenant(CreateTenantInput {
            name: "   ".to_string(),
            slug: "valid-slug".to_string(),
            domain: None,
        })
        .await
        .expect_err("whitespace name must be rejected");
    assert!(matches!(err, TenantError::Validation(_)));

    // Valid tenant with padded strings should be trimmed on creation
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "  Trimmed Tenant  ".to_string(),
            slug: "  trimmed-slug  ".to_string(),
            domain: Some("  trimmed.example.com  ".to_string()),
        })
        .await
        .expect("tenant should be created");
    assert_eq!(tenant.name, "Trimmed Tenant");
    assert_eq!(tenant.slug, "trimmed-slug");
    assert_eq!(tenant.domain.as_deref(), Some("trimmed.example.com"));

    // Slug lookup with whitespace should resolve trimmed slug
    let fetched = service
        .get_tenant_by_slug("  trimmed-slug  ")
        .await
        .expect("tenant should be found by trimmed slug");
    assert_eq!(fetched.id, tenant.id);

    // Slug lookup with empty or whitespace only returns NotFound immediately
    let err = service
        .get_tenant_by_slug("   ")
        .await
        .expect_err("whitespace slug lookup should return NotFound");
    assert!(matches!(err, TenantError::NotFound));

    // Domain lookup with whitespace should resolve trimmed domain
    let fetched = service
        .get_tenant_by_domain("  trimmed.example.com  ")
        .await
        .expect("tenant should be found by trimmed domain");
    assert_eq!(fetched.id, tenant.id);

    // Domain lookup with empty or whitespace only returns NotFound immediately
    let err = service
        .get_tenant_by_domain("   ")
        .await
        .expect_err("whitespace domain lookup should return NotFound");
    assert!(matches!(err, TenantError::NotFound));

    // Whitespace module slug in find_tenant_module returns Ok(None)
    let module = service
        .find_tenant_module(tenant.id, "   ")
        .await
        .expect("empty module slug should return Ok(None)");
    assert!(module.is_none());

    // Update with whitespace name should fail validation
    let err = service
        .update_tenant(
            tenant.id,
            UpdateTenantInput {
                name: Some("   ".to_string()),
                domain: None,
                is_active: None,
                settings: None,
            },
        )
        .await
        .expect_err("whitespace name on update must fail");
    assert!(matches!(err, TenantError::Validation(_)));

    // list_tenants with 0 per_page safely clamps to 1 without panic
    let (items, total) = service
        .list_tenants(0, 0)
        .await
        .expect("zero pagination should clamp safely");
    assert_eq!(total, 1);
    assert_eq!(items.len(), 1);
}

#[tokio::test]
async fn tenant_list_returns_empty_for_offsets_beyond_the_last_page() {
    let service = outbox_service(setup_db().await);
    service
        .create_tenant(CreateTenantInput {
            name: "Offset test".into(),
            slug: "offset-test".into(),
            domain: None,
        })
        .await
        .expect("create tenant");

    for page in [2, u64::MAX] {
        let (tenants, total) = service.list_tenants(page, 100).await.unwrap();
        assert!(tenants.is_empty());
        assert_eq!(total, 1);
    }
}

fn outbox_service(db: DatabaseConnection) -> TenantService {
    let events = TransactionalEventBus::new(Arc::new(OutboxTransport::new(db.clone())));
    TenantService::with_event_bus(db, events)
}

#[tokio::test]
async fn selected_locale_transaction_reads_exact_policy_and_uncommitted_snapshot() {
    let db = setup_db().await;
    let service = outbox_service(db.clone());
    let tenant = service
        .create_tenant(CreateTenantInput {
            name: "Flex locale transaction".into(),
            slug: "flex-locale-tx".into(),
            domain: None,
        })
        .await
        .unwrap();
    let provider = rustok_tenant::in_process_tenant_locale_policy_transaction_port();
    let tx = db.begin().await.unwrap();
    let before = provider
        .read_on(&tx, tenant.id)
        .await
        .unwrap()
        .into_validated_policy(tenant.id)
        .unwrap();
    assert_eq!(before.default_locale.as_str(), "en");
    // A change on the borrowed transaction must be visible to the projection,
    // and must disappear when the caller rolls back.
    tx.execute_unprepared("UPDATE tenant_locales SET is_default = 0, policy_revision = 2")
        .await
        .unwrap();
    tx.execute_unprepared("UPDATE tenant_locales SET locale = 'sr-Latn-RS', is_default = 1, policy_revision = 2 WHERE locale = 'en'").await.unwrap();
    tx.execute_unprepared("UPDATE tenants SET default_locale = 'sr-Latn-RS'")
        .await
        .unwrap();
    let changed = provider.read_on(&tx, tenant.id).await.unwrap();
    assert_eq!(
        changed
            .clone()
            .authoring_fallback_for(tenant.id, "sr-Latn-RS")
            .unwrap()
            .as_str(),
        "sr-Latn-RS"
    );
    assert!(
        changed
            .clone()
            .authoring_fallback_for(tenant.id, "en")
            .is_err()
    );
    let changed = changed.into_validated_policy(tenant.id).unwrap();
    assert_eq!(changed.default_locale.as_str(), "sr-Latn-RS");
    assert_eq!(changed.revision, 2);
    assert!(provider.read_on(&tx, uuid::Uuid::new_v4()).await.is_err());
    tx.rollback().await.unwrap();
    let tx = db.begin().await.unwrap();
    assert_eq!(
        provider
            .read_on(&tx, tenant.id)
            .await
            .unwrap()
            .into_validated_policy(tenant.id)
            .unwrap(),
        before
    );
    tx.commit().await.unwrap();
}
